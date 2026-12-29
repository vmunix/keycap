//! Resolve the original conversation on the same connection as the blocking post.
use super::*;
use crate::chat::{OutboxId, UNCONFIRMED};
use serde_bytes::ByteBuf;

#[derive(Serialize)]
struct Lookup<'a> {
    query: Query<'a>,
    #[serde(rename = "identifyBehavior")]
    identify: u8,
}
#[derive(Serialize)]
struct Query<'a> {
    #[serde(rename = "convIDs")]
    ids: [&'a ByteBuf; 1],
}
#[derive(Deserialize)]
struct Resolved {
    #[serde(default)]
    offline: bool,
    #[serde(deserialize_with = "nullable_list")]
    conversations: Vec<ConversationInfo>,
}
#[derive(Deserialize)]
struct ConversationInfo {
    error: Option<IgnoredAny>,
    info: Info,
}
#[derive(Deserialize)]
pub(super) struct Info {
    id: ByteBuf,
    triple: Triple,
    #[serde(rename = "tlfName")]
    name: String,
    visibility: u8,
}
#[derive(Deserialize, Serialize)]
struct Triple {
    tlfid: ByteBuf,
    #[serde(rename = "topicType")]
    topic_type: u8,
    #[serde(rename = "topicID")]
    topic: ByteBuf,
}
#[derive(Serialize)]
struct Post {
    #[serde(rename = "conversationID")]
    id: ByteBuf,
    #[serde(rename = "identifyBehavior")]
    identify: u8,
    #[serde(rename = "skipInChatPayments")]
    skip_payments: bool,
    #[serde(rename = "replyTo", skip_serializing_if = "Option::is_none")]
    reply_to: Option<u32>,
    msg: Plaintext,
}
#[derive(Serialize)]
struct Plaintext {
    #[serde(rename = "clientHeader")]
    header: ClientHeader,
    #[serde(rename = "messageBody")]
    body: serde_json::Value,
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ClientHeader {
    #[serde(rename = "outboxID", skip_serializing_if = "Option::is_none")]
    outbox: Option<ByteBuf>,
    conv: Triple,
    tlf_name: String,
    tlf_public: bool,
    message_type: u8,
    #[serde(skip_serializing_if = "Option::is_none")]
    supersedes: Option<u32>,
}

pub(super) async fn resolve(
    socket: &mut Async<UnixStream>,
    id: &str,
) -> Result<Info, &'static str> {
    let id = ByteBuf::from(hex::decode(id).map_err(|_| INVALID)?);
    let bytes = call(
        socket,
        1,
        "chat.1.local.getInboxAndUnboxLocal",
        Lookup {
            query: Query { ids: [&id] },
            identify: 1,
        },
    )
    .await?;
    let result: Resolved = reply(1, &bytes)?;
    if result.offline {
        return Err("Keybase is offline.");
    }
    let [conv]: [ConversationInfo; 1] = result
        .conversations
        .try_into()
        .map_err(|_| "Could not resolve the selected conversation.")?;
    if conv.error.is_some()
        || conv.info.id != id
        || conv.info.triple.topic_type != 1
        || !matches!(conv.info.visibility, 1 | 2)
    {
        return Err("Could not resolve the selected conversation.");
    }
    Ok(conv.info)
}

pub(super) async fn post(
    socket: &mut Async<UnixStream>,
    id: &str,
    body: &str,
    outbox: OutboxId,
) -> Result<Vec<u8>, &'static str> {
    publish(socket, id, Payload::text(body, None, outbox)?).await
}

pub(super) struct Payload {
    outbox: Option<OutboxId>,
    kind: u8,
    reply_to: Option<u32>,
    supersedes: Option<u32>,
    body: serde_json::Value,
}

// Keybase's AttemptBuiltinCommand matches these prefixes case-sensitively on
// MessageType_TEXT posts (see chat/commands/base.go:Match).
const SLASH_COMMANDS: &[&str] = &[
    "/addemoji",
    "/collapse",
    "/dm",
    "/expand",
    "/flip",
    "/giphy",
    "/headline",
    "/hide",
    "/join",
    "/leave",
    "/me",
    "/msg",
    "/mute",
    "/shh",
    "/shrug",
    "/topic",
    "/unhide",
];

pub(crate) fn is_slash_command(body: &str) -> bool {
    SLASH_COMMANDS.iter().any(|prefix| body.starts_with(prefix))
}

impl Payload {
    pub(super) fn text(
        body: &str,
        reply_to: Option<u32>,
        outbox: OutboxId,
    ) -> Result<Self, &'static str> {
        // PostLocal can execute a builtin slash command instead of posting the text.
        if is_slash_command(body) {
            return Err("Slash commands are disabled.");
        }
        Ok(Self {
            outbox: Some(outbox),
            kind: 1,
            reply_to,
            supersedes: None,
            body: json!({"text":{"body":body}}),
        })
    }
    pub(super) fn supersede(target: u32, kind: u8, body: serde_json::Value) -> Self {
        Self {
            outbox: None,
            kind,
            reply_to: None,
            supersedes: Some(target),
            body,
        }
    }
}

pub(super) async fn publish(
    socket: &mut Async<UnixStream>,
    id: &str,
    mut payload: Payload,
) -> Result<Vec<u8>, &'static str> {
    if payload.reply_to == Some(0) || payload.supersedes == Some(0) {
        return Err("Missing target message.");
    }
    payload.body["messageType"] = payload.kind.into();
    let info = resolve(socket, id).await?;
    let args = Post {
        id: info.id,
        identify: 1,
        skip_payments: true,
        reply_to: payload.reply_to,
        msg: Plaintext {
            header: ClientHeader {
                outbox: payload.outbox.map(|id| ByteBuf::from(id.to_vec())),
                conv: info.triple,
                tlf_name: info.name,
                tlf_public: info.visibility == 1,
                message_type: payload.kind,
                supersedes: payload.supersedes,
            },
            body: payload.body,
        },
    };
    call(socket, 2, "chat.1.local.postLocal", args)
        .await
        .map_err(|_| UNCONFIRMED)
}

pub(super) async fn upload(
    socket: &mut Async<UnixStream>,
    id: &str,
    path: &Path,
    title: &str,
    group: Option<crate::chat::Gallery>,
) -> Result<Vec<u8>, &'static str> {
    #[derive(Serialize)]
    struct Upload<'a> {
        #[serde(rename = "sessionID")]
        session: u32,
        arg: File<'a>,
    }
    #[derive(Serialize)]
    struct File<'a> {
        #[serde(rename = "conversationID")]
        conversation: ByteBuf,
        #[serde(rename = "tlfName")]
        name: String,
        visibility: u8,
        #[serde(rename = "identifyBehavior")]
        identify: u8,
        filename: &'a str,
        title: &'a str,
        metadata: ByteBuf,
    }
    let info = resolve(socket, id).await?;
    // The draft may have been open for a while. Keybase opens the path itself.
    crate::media::validate_upload(path)?;
    let arg = File {
        conversation: info.id,
        name: info.name,
        visibility: info.visibility,
        identify: 1,
        filename: path.to_str().ok_or("Unsupported file path")?,
        title,
        metadata: group.map(|g| g.metadata()).unwrap_or_default().into(),
    };
    call(
        socket,
        2,
        "chat.1.local.postFileAttachmentLocal",
        Upload { session: 0, arg },
    )
    .await
    .map_err(|_| UNCONFIRMED)
}

pub(super) fn receipt(bytes: &[u8]) -> Result<Page, &'static str> {
    #[derive(Deserialize)]
    struct Receipt {
        #[serde(rename = "messageID")]
        id: std::num::NonZeroU32,
    }
    reply::<Receipt>(2, bytes)
        .map(|r| Page::Sent(r.id.get()))
        .map_err(|_| UNCONFIRMED)
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures_lite::future::block_on;
    use std::io::{Read, Write};

    fn receive(socket: &mut UnixStream) -> Vec<u8> {
        read_test_frame(socket)
    }

    fn respond(socket: &mut UnixStream, value: serde_json::Value) {
        write_test_frame(socket, &rmp_serde::to_vec(&value).unwrap());
    }

    #[test]
    fn upload_targets_resolved_conversation_and_sends_caption_and_gallery_tag() {
        let mut file = tempfile::Builder::new().suffix(".PNG").tempfile().unwrap();
        file.write_all(b"test fixture").unwrap();
        let path = file.path().to_path_buf();
        let group = crate::chat::Gallery::new(5).unwrap();
        let (client, mut peer) = UnixStream::pair().unwrap();
        let server = std::thread::spawn(move || {
            let _lookup = receive(&mut peer);
            respond(
                &mut peer,
                json!([1,1,null,{"conversations":[{"info":{
                    "id":[222,173],"tlfName":"forge","visibility":2,
                    "triple":{"tlfid":[123],"topicType":1,"topicID":[71]}
                }}]}]),
            );
            #[derive(Deserialize)]
            struct Args {
                arg: File,
            }
            #[derive(Deserialize)]
            struct File {
                #[serde(rename = "conversationID")]
                id: ByteBuf,
                #[serde(rename = "tlfName")]
                team: String,
                filename: String,
                title: String,
                metadata: ByteBuf,
            }
            let (0, 2, method, [args]) =
                rmp_serde::from_slice::<(u8, u32, String, [Args; 1])>(&receive(&mut peer)).unwrap()
            else {
                panic!()
            };
            assert_eq!(method, "chat.1.local.postFileAttachmentLocal");
            assert_eq!(args.arg.id.as_slice(), [222, 173]);
            assert_eq!(args.arg.team, "forge");
            assert_eq!(args.arg.filename, path.to_str().unwrap());
            assert_eq!(args.arg.title, "Five shots");
            assert_eq!(args.arg.metadata.as_slice(), group.metadata());
            respond(&mut peer, json!([1,2,null,{"messageID":30}]));
        });
        let request = Request::Upload {
            id: "dead".into(),
            path: file.path().into(),
            title: "Five shots".into(),
            group: Some(group),
        };
        let bytes = block_on(exchange(Async::new(client).unwrap(), &request)).unwrap();
        assert!(matches!(decode(&request, &bytes), Ok(Page::Sent(30))));
        server.join().unwrap();
    }

    #[test]
    fn text_uses_the_selected_id_and_waits_for_a_receipt() {
        const BODY: &str = "  before\n  after \"quoted\"  ";
        let (client, mut peer) = UnixStream::pair().unwrap();
        let server = std::thread::spawn(move || {
            #[derive(Deserialize)]
            struct Args {
                query: Ids,
            }
            #[derive(Deserialize)]
            struct Ids {
                #[serde(rename = "convIDs")]
                ids: Vec<ByteBuf>,
            }
            let (0, 1, name, [args]) =
                rmp_serde::from_slice::<(u8, u32, String, [Args; 1])>(&receive(&mut peer)).unwrap()
            else {
                panic!()
            };
            assert_eq!(name, "chat.1.local.getInboxAndUnboxLocal");
            assert_eq!(args.query.ids, [ByteBuf::from(vec![0xde, 0xad])]);
            respond(
                &mut peer,
                json!([1,1,null,{"conversations":[{"info":{
                    "id":[222,173],"tlfName":"forge","visibility":2,
                    "triple":{"tlfid":[123],"topicType":1,"topicID":[71]}
                }}]}]),
            );
            #[derive(Deserialize)]
            struct Sent {
                #[serde(rename = "conversationID")]
                id: ByteBuf,
                #[serde(rename = "skipInChatPayments")]
                skip: bool,
                msg: Msg,
            }
            #[derive(Deserialize)]
            struct Msg {
                #[serde(rename = "clientHeader")]
                header: Header,
                #[serde(rename = "messageBody")]
                body: serde_json::Value,
            }
            #[derive(Deserialize)]
            struct Header {
                #[serde(rename = "outboxID")]
                outbox: ByteBuf,
                conv: Triple,
                #[serde(rename = "tlfName")]
                name: String,
                #[serde(rename = "tlfPublic")]
                public: bool,
                #[serde(rename = "messageType")]
                kind: u8,
            }
            let (0, 2, name, [sent]) =
                rmp_serde::from_slice::<(u8, u32, String, [Sent; 1])>(&receive(&mut peer)).unwrap()
            else {
                panic!()
            };
            assert_eq!(name, "chat.1.local.postLocal");
            assert_eq!(sent.id, args.query.ids[0]);
            assert!(sent.skip);
            let header = sent.msg.header;
            assert_eq!(header.outbox.as_slice(), [42; 8]);
            assert!(!header.public);
            assert_eq!(header.kind, 1);
            assert_eq!(header.name, "forge");
            assert_eq!(header.conv.topic.as_ref(), [71]);
            assert_eq!(sent.msg.body, json!({"messageType":1,"text":{"body":BODY}}));
            respond(&mut peer, json!([1,2,null,{"messageID":37}]));
        });
        let mut stream = Async::new(client).unwrap();
        let bytes = block_on(post(&mut stream, "dead", BODY, [42; 8])).unwrap();
        server.join().unwrap();
        assert!(matches!(receipt(&bytes), Ok(Page::Sent(37))));
    }

    #[test]
    fn actions_address_the_original_message_on_the_selected_connection() {
        use crate::{actions::Action, rpc::actions::post};
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Sent {
            reply_to: Option<u32>,
            skip_in_chat_payments: bool,
            msg: Message,
        }
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Message {
            client_header: Header,
            message_body: serde_json::Value,
        }
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Header {
            #[serde(rename = "outboxID")]
            outbox: Option<ByteBuf>,
            supersedes: Option<u32>,
            message_type: u8,
        }
        for (action, expected) in [
            (
                Action::Reply(7, "yes".into(), [7; 8]),
                json!({"messageType":1,"text":{"body":"yes"}}),
            ),
            (
                Action::React(7, ":+1:".into()),
                json!({"messageType":13,"reaction":{"m":7,"b":":+1:"}}),
            ),
            (
                Action::Edit(7, "updated".into()),
                json!({"messageType":3,"edit":{"messageID":7,"body":"updated"}}),
            ),
            (
                Action::Delete(7),
                json!({"messageType":4,"delete":{"messageIDs":[7]}}),
            ),
        ] {
            let (client, mut peer) = UnixStream::pair().unwrap();
            let mut stream = Async::new(client).unwrap();
            respond(
                &mut peer,
                json!([1,1,null,{"conversations":[{"info":{
                    "id":[222,173],"tlfName":"forge","visibility":2,
                    "triple":{"tlfid":[123],"topicType":1,"topicID":[71]}
                }}]}]),
            );
            respond(&mut peer, json!([1,2,null,{"messageID":21}]));
            let bytes = block_on(post(&mut stream, "dead", &action)).unwrap();
            assert!(matches!(receipt(&bytes), Ok(Page::Sent(21))));
            receive(&mut peer);
            let (kind, seq, method, [sent]): (u8, u8, String, [Sent; 1]) =
                rmp_serde::from_slice(&receive(&mut peer)).unwrap();
            assert_eq!(
                (kind, seq, method.as_str()),
                (0, 2, "chat.1.local.postLocal")
            );
            assert!(sent.skip_in_chat_payments);
            assert_eq!(sent.msg.message_body, expected);
            assert_eq!(expected["messageType"], sent.msg.client_header.message_type);
            let reply = matches!(action, Action::Reply(..));
            assert_eq!(
                sent.msg.client_header.outbox,
                reply.then(|| ByteBuf::from(vec![7; 8]))
            );
            assert_eq!(sent.reply_to, reply.then_some(7));
            assert_eq!(sent.msg.client_header.supersedes, (!reply).then_some(7));
        }
    }

    #[test]
    fn unconfirmed_replies_never_clear_the_draft() {
        for frame in [
            json!([1,2,null,{"messageID":0}]),
            json!([1,2,null,{"outboxID":"queued"}]),
            json!([1,2,{"code":201},{"messageID":23}]),
            json!([1,1,null,{"messageID":23}]),
        ] {
            assert!(matches!(
                receipt(&rmp_serde::to_vec(&frame).unwrap()),
                Err(UNCONFIRMED)
            ));
        }
    }

    #[test]
    fn resolve_rejects_offline_and_null_conversations_without_posting() {
        for (reply_body, expected) in [
            (
                json!({"offline":true,"conversations":[{"info":{
                    "id":[222,173],"tlfName":"forge","visibility":2,
                    "triple":{"tlfid":[123],"topicType":1,"topicID":[71]}
                }}]}),
                "Keybase is offline.",
            ),
            (
                json!({"offline":false,"conversations":null}),
                "Could not resolve the selected conversation.",
            ),
        ] {
            let (client, mut peer) = UnixStream::pair().unwrap();
            let mut client = Async::new(client).unwrap();
            respond(&mut peer, json!([1, 1, null, reply_body]));
            assert_eq!(
                block_on(post(&mut client, "dead", "hello", [42; 8])),
                Err(expected)
            );
            drop(client);
            receive(&mut peer);
            assert_eq!(peer.read(&mut [0; 1]).unwrap(), 0);
        }
    }

    #[test]
    fn no_post_for_a_different_conversation_or_slash_command() {
        let (client, mut peer) = UnixStream::pair().unwrap();
        let mut client = Async::new(client).unwrap();
        // Exact builtin commands and prefix matches like /metrics (-> /me) are blocked.
        for blocked in [
            "/me hi",
            "/metrics",
            "/shrug",
            "/shh",
            "/dm alice hi",
            "/topic new",
            "/topics/events",
            "/giphy cats",
        ] {
            assert!(is_slash_command(blocked), "{blocked}");
            assert!(block_on(post(&mut client, "dead", blocked, [42; 8])).is_err());
        }
        // Ordinary paths and non-builtin leading slashes stay allowed.
        for allowed in [
            "/var/log/app.log",
            "/api/v2/users",
            "/command",
            "// comment",
        ] {
            assert!(!is_slash_command(allowed), "{allowed}");
        }
        for action in [
            crate::actions::Action::Reply(4, "/me hi".into(), [4; 8]),
            crate::actions::Action::Delete(0),
        ] {
            assert!(block_on(crate::rpc::actions::post(&mut client, "dead", &action)).is_err());
        }
        respond(
            &mut peer,
            json!([1,1,null,{"conversations":[{"info":{
                "id":[1],"tlfName":"other","visibility":2,
                "triple":{"tlfid":[1],"topicType":1,"topicID":[2]}
            }}]}]),
        );
        assert!(block_on(post(&mut client, "dead", "text", [42; 8])).is_err());
        drop(client);
        receive(&mut peer);
        assert_eq!(peer.read(&mut [0; 1]).unwrap(), 0);
    }
}
