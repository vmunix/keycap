//! Notifications are hints. Re-read the affected thread without displaying event payloads.
use super::*;

use crate::chat::Change;

#[derive(Deserialize)]
struct Event {
    activity: Option<Activity>,
}
#[derive(Deserialize)]
struct Activity {
    #[serde(rename = "readMessage")]
    read: Option<ReadMessage>,
    #[serde(rename = "incomingMessage")]
    incoming: Option<Incoming>,
    #[serde(rename = "reactionUpdate")]
    reactions: Option<ReactionUpdate>,
}
#[derive(Deserialize)]
struct ReadMessage {
    #[serde(rename = "convID", with = "serde_bytes")]
    id: Vec<u8>,
    #[serde(rename = "msgID")]
    through: u32,
}
#[derive(Deserialize)]
struct ReactionUpdate {
    #[serde(rename = "convID", with = "serde_bytes")]
    id: Vec<u8>,
    #[serde(rename = "userReacjis")]
    user: UserReacjis,
}
#[derive(Deserialize)]
struct Incoming {
    #[serde(rename = "convID", with = "serde_bytes")]
    id: Vec<u8>,
    message: Option<EventMessage>,
}

#[derive(Deserialize)]
struct EventMessage {
    valid: Option<EventValid>,
}
#[derive(Deserialize)]
struct EventValid {
    #[serde(rename = "messageBody")]
    body: Option<EventBody>,
}
#[derive(Deserialize)]
struct EventBody {
    #[serde(rename = "messageType")]
    kind: Option<u32>,
}

pub const SERVICE_STOPPED: &str = "Service stopped · Restart Keycap";

// Notifications can include a fourth field with tracing tags. Keep the args
// payload opaque until we match a method we actually handle.
#[derive(Deserialize)]
struct RawNotification(u8, String, IgnoredAny, #[serde(default)] Option<IgnoredAny>);

#[derive(Deserialize)]
struct ActivityNotification(u8, String, [Event; 1], #[serde(default)] Option<IgnoredAny>);

fn notification(frame: &[u8]) -> Result<Option<Change>, &'static str> {
    let RawNotification(2, method, _args, _tags) =
        rmp_serde::from_slice(frame).map_err(|_| INVALID)?
    else {
        return Err(INVALID);
    };
    Ok(match method.as_str() {
        "chat.1.NotifyChat.NewChatActivity" => {
            let ActivityNotification(_kind, _method, [event], _tags) =
                rmp_serde::from_slice(frame).map_err(|_| INVALID)?;
            Some(match event.activity {
                Some(Activity {
                    read: Some(read), ..
                }) => Change::Read(hex::encode(read.id), read.through),
                Some(Activity {
                    reactions: Some(update),
                    ..
                }) => Change::Reactions(hex::encode(update.id), update.user.names()),
                Some(Activity {
                    incoming: Some(msg),
                    ..
                }) => {
                    let id = hex::encode(msg.id);
                    // Appends and reactions do not invalidate old excerpts.
                    match msg
                        .message
                        .and_then(|m| m.valid)
                        .and_then(|v| v.body)
                        .and_then(|b| b.kind)
                    {
                        Some(1 | 2 | 13) => Change::Posted(id),
                        _ => Change::Thread(id),
                    }
                }
                _ => Change::Resync,
            })
        }
        "chat.1.NotifyChat.ChatInboxStale" | "chat.1.NotifyChat.ChatThreadsStale" => {
            Some(Change::Resync)
        }
        "chat.1.NotifyChat.ChatInboxSynced" => Some(Change::Synced),
        "chat.1.NotifyChat.ChatJoinedConversation"
        | "chat.1.NotifyChat.ChatLeftConversation"
        | "chat.1.NotifyChat.ChatConvUpdate"
        | "chat.1.NotifyChat.ChatSubteamRename" => Some(Change::Inbox),
        _ => None,
    })
}

pub async fn mark_read(
    path: &Path,
    id: &str,
    through: u32,
    force_unread: bool,
) -> Result<(), &'static str> {
    let mut socket = Async::<UnixStream>::connect(path)
        .await
        .map_err(|_| TRANSPORT)?;
    write_read_position(&mut socket, id, through, force_unread).await
}

async fn write_read_position(
    socket: &mut Async<UnixStream>,
    id: &str,
    through: u32,
    force_unread: bool,
) -> Result<(), &'static str> {
    #[derive(Serialize)]
    struct Mark {
        #[serde(rename = "conversationID", with = "serde_bytes")]
        conversation: Vec<u8>,
        #[serde(rename = "msgID")]
        message: u32,
        #[serde(rename = "forceUnread")]
        force_unread: bool,
    }
    // An omitted msgID lets the service pick a newer, potentially unseen message.
    let frame = call(
        socket,
        1,
        "chat.1.local.markAsReadLocal",
        Mark {
            conversation: hex::decode(id).map_err(|_| INVALID)?,
            message: through,
            force_unread,
        },
    )
    .await?;
    reply::<IgnoredAny>(1, &frame)?;
    Ok(())
}

async fn connect(path: &Path) -> Result<Async<UnixStream>, &'static str> {
    Async::<UnixStream>::connect(path).await.map_err(|err| {
        if matches!(
            err.kind(),
            std::io::ErrorKind::ConnectionRefused | std::io::ErrorKind::NotFound
        ) {
            SERVICE_STOPPED
        } else {
            TRANSPORT
        }
    })
}

pub async fn listen(
    path: &Path,
    events: async_channel::Sender<Change>,
) -> Result<(), &'static str> {
    let mut socket = match connect(path).await {
        Ok(socket) => socket,
        Err(err) => {
            eprintln!("Keycap updates stopped: {err}");
            return Err(err);
        }
    };
    let result = subscribe(&mut socket, events).await;
    if let Err(mut err) = result {
        // Distinguish a dead helper from a dropped listener connection.
        if err == TRANSPORT && connect(path).await.err() == Some(SERVICE_STOPPED) {
            err = SERVICE_STOPPED;
        }
        eprintln!("Keycap updates stopped: {err}");
        return Err(err);
    }
    Ok(())
}

async fn subscribe(
    socket: &mut Async<UnixStream>,
    events: async_channel::Sender<Change>,
) -> Result<(), &'static str> {
    register(socket).await?;
    events.send(Change::Synced).await.map_err(|_| TRANSPORT)?;
    loop {
        let frame = read_frame(socket).await?;
        if let Some(change) = notification(&frame)? {
            events.send(change).await.map_err(|_| TRANSPORT)?;
        }
    }
}

pub(super) async fn register(socket: &mut Async<UnixStream>) -> Result<(), &'static str> {
    let mut frame = call(
        socket,
        1,
        "keybase.1.notifyCtl.setNotifications",
        json!({"channels":{"chat":true}}),
    )
    .await?;
    // The service enables notifications before writing its acknowledgement.
    // A refresh on acknowledgement covers any intervening activity.
    loop {
        if let Ok((1, 1, error, _)) =
            rmp_serde::from_slice::<(u8, u32, Option<Status>, IgnoredAny)>(&frame)
        {
            if error.is_some() {
                return Err("Could not subscribe to chat updates.");
            }
            break;
        }
        notification(&frame)?;
        frame = read_frame(socket).await?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures_lite::future::block_on;

    #[test]
    fn mark_read_targets_only_the_displayed_conversation_and_message() {
        for (through, force_unread) in [(42, false), (0, true)] {
            let (client, mut peer) = UnixStream::pair().unwrap();
            let server = std::thread::spawn(move || {
                let frame = read_test_frame(&mut peer);
                #[derive(Deserialize)]
                struct Args {
                    #[serde(rename = "conversationID")]
                    id: serde_bytes::ByteBuf,
                    #[serde(rename = "msgID")]
                    through: u32,
                    #[serde(rename = "forceUnread")]
                    force: bool,
                }
                let (kind, seq, method, [arg]): (u8, u32, String, [Args; 1]) =
                    rmp_serde::from_slice(&frame).unwrap();
                assert_eq!(kind, 0);
                assert_eq!(method, "chat.1.local.markAsReadLocal");
                assert_eq!(arg.id.as_ref(), [0xde, 0xad]);
                assert_eq!(arg.through, through);
                assert_eq!(arg.force, force_unread);
                let data = rmp_serde::to_vec(&json!([1,seq,null,{"offline":false}])).unwrap();
                write_test_frame(&mut peer, &data);
            });
            block_on(write_read_position(
                &mut Async::new(client).unwrap(),
                "dead",
                through,
                force_unread,
            ))
            .unwrap();
            server.join().unwrap();
        }
    }

    #[test]
    fn read_activity_keeps_the_cursor_without_reloading_the_thread() {
        let frame = json!([2,"chat.1.NotifyChat.NewChatActivity",[{"activity":{"readMessage":{
            "convID":[171,205],"msgID":42
        }}}]]);
        let change = notification(&rmp_serde::to_vec(&frame).unwrap())
            .unwrap()
            .unwrap();
        assert!(!change.affects("abcd"));
        assert!(matches!(change, Change::Read(id, 42) if id == "abcd"));
    }

    #[test]
    fn reaction_update_carries_account_ranking_for_the_affected_chat() {
        let frame = json!([2,"chat.1.NotifyChat.NewChatActivity",[{"activity":{"reactionUpdate":{
            "convID":[171,205],"userReacjis":{"topReacjis":[{"name":":joy:"}]}
        }}}]]);
        let change = notification(&rmp_serde::to_vec(&frame).unwrap())
            .unwrap()
            .unwrap();
        assert!(change.affects("abcd"));
        assert!(!change.affects("other"));
        assert!(matches!(change, Change::Reactions(_, codes) if codes == [":joy:"]));
    }

    #[test]
    fn appends_keep_excerpts_but_edits_and_deletes_invalidate_them() {
        let event = |kind: u32| {
            let frame = json!([2,"chat.1.NotifyChat.NewChatActivity",[{"activity":{"incomingMessage":{
                "convID":[5],"message":{"valid":{"messageBody":{"messageType":kind}}}
            }}}]]);
            notification(&rmp_serde::to_vec(&frame).unwrap())
                .unwrap()
                .unwrap()
        };
        assert!(matches!(event(1), Change::Posted(_)));
        assert!(event(1).affects("05"));
        assert!(matches!(event(3), Change::Thread(_)));
        assert!(matches!(event(4), Change::Thread(_)));
    }

    #[test]
    fn registration_covers_early_events_and_routes_later_messages() {
        let (client, mut peer) = UnixStream::pair().unwrap();
        let server = std::thread::spawn(move || {
            let frame = read_test_frame(&mut peer);
            let request: serde_json::Value = rmp_serde::from_slice(&frame).unwrap();
            assert_eq!(
                request,
                json!([0,1,"keybase.1.notifyCtl.setNotifications",[{"channels":{"chat":true}}]])
            );
            for event in [
                json!([2, "chat.1.NotifyChat.ChatInboxStale", [{}]]),
                json!([1, 1, null, null]),
                json!([2, "chat.1.NotifyChat.ChatTypingUpdate", []]),
                json!([2, "chat.1.NotifyChat.ChatInboxSynced", [{}]]),
                json!([2, "chat.1.NotifyChat.ChatConvUpdate", [{"conv": null}]]),
                json!([2,"chat.1.NotifyChat.NewChatActivity",[{"activity":{"incomingMessage":{"convID":[171,205],"message":{"text":"ignored"}}}}],{}]),
                json!([2, "chat.1.NotifyChat.ChatJoinedConversation", [{}]]),
            ] {
                write_test_frame(&mut peer, &rmp_serde::to_vec(&event).unwrap());
            }
        });
        let (tx, rx) = async_channel::unbounded();
        let mut stream = Async::new(client).unwrap();
        assert_eq!(block_on(subscribe(&mut stream, tx)), Err(TRANSPORT));
        server.join().unwrap();
        assert!(matches!(rx.try_recv(), Ok(Change::Synced)));
        assert!(matches!(rx.try_recv(), Ok(Change::Synced)));
        assert!(matches!(rx.try_recv(), Ok(Change::Inbox)));
        let changed = rx.try_recv().unwrap();
        assert!(changed.affects("abcd"));
        assert!(!changed.affects("other"));
        assert!(matches!(rx.try_recv(), Ok(Change::Inbox)));
        assert!(rx.is_empty());

        let (tx, _rx) = async_channel::unbounded();
        let missing = Path::new("/nonexistent-keycap-service-socket");
        assert_eq!(block_on(listen(missing, tx)), Err(SERVICE_STOPPED));
    }
}
