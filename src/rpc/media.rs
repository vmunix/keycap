//! Download into memory over Keybase's StreamUi callbacks. The Keybase service
//! chooses, verifies and decrypts the asset. We never open an attachment path.
use super::*;
use crate::media::MAX_BYTES;
use serde_bytes::ByteBuf;

pub(crate) async fn download(
    path: &Path,
    chat: &str,
    message: u32,
    preview: bool,
) -> Result<Vec<u8>, &'static str> {
    let mut socket = Async::<UnixStream>::connect(path)
        .await
        .map_err(|_| TRANSPORT)?;
    receive(&mut socket, chat, message, preview).await
}

#[derive(Serialize)]
struct Download {
    #[serde(rename = "conversationID")]
    chat: ByteBuf,
    #[serde(rename = "messageID")]
    message: u32,
    #[serde(rename = "identifyBehavior")]
    identify: u8,
    preview: bool,
    sink: Stream,
}

#[derive(Serialize, Deserialize)]
struct Stream {
    fd: i32,
}

#[derive(Deserialize)]
struct Callback(
    u8,
    u32,
    String,
    [Chunk; 1],
    #[serde(default)] Option<IgnoredAny>,
);

#[derive(Deserialize)]
struct Chunk {
    s: Stream,
    buf: Option<ByteBuf>,
}

async fn receive(
    socket: &mut Async<UnixStream>,
    chat: &str,
    message: u32,
    preview: bool,
) -> Result<Vec<u8>, &'static str> {
    let args = Download {
        chat: hex::decode(chat).map_err(|_| INVALID)?.into(),
        message,
        identify: 1,
        preview,
        sink: Stream { fd: 1 },
    };
    let mut frame = call(socket, 1, "chat.1.local.DownloadAttachmentLocal", args).await?;
    let mut data = Vec::new();
    loop {
        let Ok(Callback(0, seq, method, [chunk], _tags)) = rmp_serde::from_slice(&frame) else {
            reply::<IgnoredAny>(1, &frame)?;
            return Ok(data);
        };
        if chunk.s.fd != 1 {
            return Err(INVALID);
        }
        let result = match method.as_str() {
            "keybase.1.streamUi.write" => {
                let bytes = chunk.buf.ok_or(INVALID)?;
                if bytes.len() > MAX_BYTES - data.len() {
                    return Err("Attachment too large for an inline preview.");
                }
                data.extend_from_slice(&bytes);
                Some(bytes.len())
            }
            "keybase.1.streamUi.close" => None,
            "keybase.1.streamUi.reset" => {
                data.clear();
                None
            }
            _ => return Err(INVALID),
        };
        let response = rmp_serde::to_vec(&(1, seq, (), result)).map_err(|_| INVALID)?;
        let prefix = rmp_serde::to_vec(&response.len()).map_err(|_| INVALID)?;
        socket.write_all(&prefix).await.map_err(|_| TRANSPORT)?;
        socket.write_all(&response).await.map_err(|_| TRANSPORT)?;
        frame = read_frame(socket).await?;
    }
}

/// The service owns avatar lookup and the on-disk cache. A miss can return
/// a remote URL before the service has finished warming its cache.
pub(crate) async fn avatar_url(path: &Path, name: &str) -> Result<Option<String>, &'static str> {
    use std::collections::HashMap;
    #[derive(serde::Deserialize)]
    struct Avatars {
        picmap: HashMap<String, HashMap<String, String>>,
    }
    let mut socket = Async::<UnixStream>::connect(path)
        .await
        .map_err(|_| TRANSPORT)?;
    let frame = call(
        &mut socket,
        1,
        "keybase.1.avatars.loadUserAvatars",
        serde_json::json!({"names":[name],"formats":["square_192"]}),
    )
    .await?;
    Ok(reply::<Avatars>(1, &frame)?
        .picmap
        .remove(name)
        .and_then(|mut formats| formats.remove("square_192"))
        .filter(|url| !url.is_empty()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};

    #[test]
    fn streams_verified_attachment_and_acknowledges_resets() {
        let (client, mut peer) = UnixStream::pair().unwrap();
        let server = std::thread::spawn(move || {
            let recv = |peer: &mut UnixStream| {
                let size: usize = rmp_serde::from_read(&mut *peer).unwrap();
                let mut frame = vec![0; size];
                peer.read_exact(&mut frame).unwrap();
                frame
            };
            let send = |peer: &mut UnixStream, bytes: Vec<u8>| {
                peer.write_all(&rmp_serde::to_vec(&bytes.len()).unwrap())
                    .unwrap();
                peer.write_all(&bytes).unwrap();
            };
            #[derive(Deserialize)]
            struct RequestArgs {
                #[serde(rename = "conversationID")]
                chat: ByteBuf,
                #[serde(rename = "messageID")]
                message: u32,
                preview: bool,
                sink: Stream,
            }
            let (_, _, method, [args]): (u8, u32, String, [RequestArgs; 1]) =
                rmp_serde::from_slice(&recv(&mut peer)).unwrap();
            assert_eq!(method, "chat.1.local.DownloadAttachmentLocal");
            assert_eq!(args.chat.as_ref(), [0xaa]);
            assert!(args.preview);
            assert_eq!((args.message, args.sink.fd), (5, 1));
            for (op, buf) in [
                ("write", "discard"),
                ("reset", ""),
                ("write", "one"),
                ("write", "two"),
                ("close", ""),
            ] {
                let chunk = json!({"s":{"fd":1},"buf":buf.as_bytes()});
                send(
                    &mut peer,
                    rmp_serde::to_vec(&json!([
                        0,
                        7,
                        format!("keybase.1.streamUi.{op}"),
                        [chunk],
                        {}
                    ]))
                    .unwrap(),
                );
                let reply: serde_json::Value = rmp_serde::from_slice(&recv(&mut peer)).unwrap();
                assert_eq!(
                    reply,
                    json!([1, 7, null, (op == "write").then_some(buf.len())])
                );
            }
            send(
                &mut peer,
                rmp_serde::to_vec(&json!([1, 1, null, {}])).unwrap(),
            );
        });
        let mut socket = Async::new(client).unwrap();
        assert_eq!(
            futures_lite::future::block_on(receive(&mut socket, "aa", 5, true)).unwrap(),
            b"onetwo"
        );
        server.join().unwrap();
    }

    #[test]
    fn rejects_wrong_fd_unknown_callback_and_oversized_stream() {
        let run = |frame_bytes: Vec<u8>| {
            let (client, mut peer) = UnixStream::pair().unwrap();
            let server = std::thread::spawn(move || {
                let size: usize = rmp_serde::from_read(&mut peer).unwrap();
                let mut frame = vec![0; size];
                peer.read_exact(&mut frame).unwrap();
                peer.write_all(&rmp_serde::to_vec(&frame_bytes.len()).unwrap())
                    .unwrap();
                peer.write_all(&frame_bytes).unwrap();
            });
            let mut socket = Async::new(client).unwrap();
            let result = futures_lite::future::block_on(receive(&mut socket, "aa", 5, true));
            server.join().unwrap();
            result
        };
        #[derive(Serialize)]
        struct WriteChunk {
            s: Stream,
            buf: ByteBuf,
        }
        let encode = |method: &str, fd: i32, buf: Vec<u8>| {
            rmp_serde::to_vec_named(&(
                0u8,
                7u32,
                method,
                [WriteChunk {
                    s: Stream { fd },
                    buf: ByteBuf::from(buf),
                }],
            ))
            .unwrap()
        };
        assert_eq!(
            run(encode("keybase.1.streamUi.write", 2, vec![1])),
            Err(INVALID)
        );
        assert_eq!(
            run(encode("keybase.1.streamUi.bogus", 1, vec![1])),
            Err(INVALID)
        );
        // Oversized chunk triggers the MAX_BYTES guard before appending.
        assert_eq!(
            run(encode(
                "keybase.1.streamUi.write",
                1,
                vec![0u8; MAX_BYTES + 1]
            )),
            Err("Attachment too large for an inline preview.")
        );
    }
}
