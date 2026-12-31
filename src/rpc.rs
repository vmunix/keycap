//! One call at a time per connection. Notifications use a separate socket.
use crate::chat::{ChatKind, Conversation, HistoryQuery, Message, Page, Request, ThreadPage};
use async_io::Async;
use futures_lite::io::{AsyncReadExt, AsyncWriteExt};
use jiff::{Timestamp, tz::TimeZone};
use serde::{
    Deserialize, Serialize,
    de::{DeserializeOwned, IgnoredAny},
};
use serde_json::json;
use std::{os::unix::net::UnixStream, path::Path};

mod actions;
pub(crate) mod members;
pub(crate) use actions::user_emojis;
pub(crate) mod media;
mod search;
pub use search::{SearchEvent, SearchHit, search_inbox};
mod send;
pub(crate) use send::is_slash_command;
pub mod service;
mod updates;
pub use updates::{SERVICE_STOPPED, listen, mark_read};

// Go slices can be null. A missing field is a different response shape.
fn nullable_list<'de, T: Deserialize<'de>, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<Vec<T>, D::Error> {
    Ok(Option::<Vec<T>>::deserialize(d)?.unwrap_or_default())
}

const TRANSPORT: &str = "Keybase RPC connection failed.";
const INVALID: &str = "Unexpected Keybase RPC response.";
pub(crate) const SIGNED_OUT: &str = "Keybase login required.";

#[derive(Deserialize)]
struct Status {
    code: i32,
}

// Keybase frames are prefixed by a MessagePack integer, not a fixed-width length.
async fn write_frame(stream: &mut Async<UnixStream>, frame: &[u8]) -> Result<(), &'static str> {
    let prefix = rmp_serde::to_vec(&frame.len()).map_err(|_| INVALID)?;
    stream.write_all(&prefix).await.map_err(|_| TRANSPORT)?;
    stream.write_all(frame).await.map_err(|_| TRANSPORT)?;
    Ok(())
}

async fn call<A: Serialize>(
    stream: &mut Async<UnixStream>,
    seq: u32,
    method: &str,
    args: A,
) -> Result<Vec<u8>, &'static str> {
    let frame = rmp_serde::to_vec_named(&(0, seq, method, [args])).map_err(|_| INVALID)?;
    write_frame(stream, &frame).await?;
    read_frame(stream).await
}

async fn read_frame(stream: &mut Async<UnixStream>) -> Result<Vec<u8>, &'static str> {
    // Read exactly one integer, even when the prefix arrives in fragments.
    let mut prefix = [0u8; 9];
    stream
        .read_exact(&mut prefix[..1])
        .await
        .map_err(|_| TRANSPORT)?;
    let width = match prefix[0] {
        0..=127 => 0,
        0xcc | 0xd0 => 1,
        0xcd | 0xd1 => 2,
        0xce | 0xd2 => 4,
        0xcf | 0xd3 => 8,
        _ => return Err(INVALID),
    };
    stream
        .read_exact(&mut prefix[1..1 + width])
        .await
        .map_err(|_| TRANSPORT)?;
    let len: u32 = rmp_serde::from_slice(&prefix[..1 + width]).map_err(|_| INVALID)?;
    if len == 0 || len > 100 * 1024 * 1024 {
        // rpc.DefaultMaxFrameLength
        return Err(INVALID);
    }
    let mut bytes = vec![0; len as usize];
    stream.read_exact(&mut bytes).await.map_err(|_| TRANSPORT)?;
    Ok(bytes)
}

fn reply<T: DeserializeOwned>(seq: u32, bytes: &[u8]) -> Result<T, &'static str> {
    let (kind, id, error, result): (u8, u32, Option<Status>, Option<T>) =
        rmp_serde::from_slice(bytes).map_err(|_| INVALID)?;
    if kind != 1 || id != seq {
        return Err(INVALID);
    }
    match error {
        Some(Status { code: 201 }) => Err(SIGNED_OUT),
        Some(_) => Err("Keybase RPC request failed."),
        None => result.ok_or(INVALID),
    }
}

async fn inbox(stream: &mut Async<UnixStream>, seq: u32) -> Result<Vec<u8>, &'static str> {
    // Chat topics, visible statuses (unfiled, favorite, muted), all team channels.
    call(
        stream,
        seq,
        "chat.1.local.getInboxAndUnboxUILocal",
        json!({
            "identifyBehavior": 1,
            "query": {"topicType": 1, "status": [0, 1, 4], "oneChatTypePerTLF": false}
        }),
    )
    .await
}

#[derive(Deserialize)]
struct UserReacjis {
    #[serde(rename = "topReacjis", deserialize_with = "nullable_list")]
    top: Vec<Reacji>,
}

#[derive(Deserialize)]
struct Reacji {
    name: String,
}

impl UserReacjis {
    fn names(self) -> Vec<String> {
        self.top.into_iter().map(|r| r.name).collect()
    }
}

pub struct Account {
    pub username: String,
    pub uid: Vec<u8>,
    pub frequent: Vec<String>,
}

fn decode_account(data: &[u8]) -> Result<Account, &'static str> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Bootstrap {
        logged_in: bool,
        username: String,
        uid: String,
        user_reacjis: UserReacjis,
    }
    let account: Bootstrap = reply(1, data)?;
    if !account.logged_in {
        return Err(SIGNED_OUT);
    }
    Ok(Account {
        username: account.username,
        uid: hex::decode(account.uid).map_err(|_| INVALID)?,
        frequent: account.user_reacjis.names(),
    })
}

pub async fn account(path: &Path) -> Result<Account, &'static str> {
    let mut socket = Async::<UnixStream>::connect(path)
        .await
        .map_err(|_| TRANSPORT)?;
    let data = call(
        &mut socket,
        1,
        "keybase.1.config.getBootstrapStatus",
        json!({"sessionID":0}),
    )
    .await?;
    decode_account(&data)
}

#[derive(Deserialize)]
struct LocalParticipant {
    #[serde(default)]
    username: String,
    #[serde(default, alias = "fullName")]
    fullname: Option<String>,
}

async fn fetch_participants(
    stream: &mut Async<UnixStream>,
    id: &str,
) -> Result<Vec<crate::chat::Participant>, &'static str> {
    #[derive(Serialize)]
    struct Args {
        #[serde(rename = "convID", with = "serde_bytes")]
        id: Vec<u8>,
    }
    let data = call(
        stream,
        1,
        "chat.1.local.getParticipants",
        Args {
            id: hex::decode(id).map_err(|_| INVALID)?,
        },
    )
    .await?;
    let raw: Option<Vec<LocalParticipant>> = reply(1, &data)?;
    let mut members: Vec<crate::chat::Participant> = raw
        .unwrap_or_default()
        .into_iter()
        .filter_map(|p| {
            let username = p.username.trim().to_owned();
            (!username.is_empty()).then(|| crate::chat::Participant {
                username,
                full_name: p
                    .fullname
                    .map(|s| s.trim().to_owned())
                    .filter(|s| !s.is_empty()),
            })
        })
        .collect();
    members.sort_by_cached_key(|p| p.username.to_ascii_lowercase());
    Ok(members)
}

pub async fn participants(
    path: &Path,
    id: &str,
) -> Result<Vec<crate::chat::Participant>, &'static str> {
    let mut socket = Async::<UnixStream>::connect(path)
        .await
        .map_err(|_| TRANSPORT)?;
    fetch_participants(&mut socket, id).await
}

async fn thread(
    stream: &mut Async<UnixStream>,
    id: &str,
    query: &HistoryQuery,
) -> Result<Vec<u8>, &'static str> {
    #[derive(Serialize)]
    struct Args {
        #[serde(rename = "conversationID", with = "serde_bytes")]
        id: Vec<u8>,
        #[serde(rename = "identifyBehavior")]
        identify: u8,
        query: serde_json::Value,
        pagination: Pagination,
    }
    #[derive(Serialize)]
    struct Pagination {
        num: usize,
        #[serde(skip_serializing_if = "Option::is_none")]
        next: Option<serde_bytes::ByteBuf>,
    }
    call(
        stream,
        1,
        "chat.1.local.getThreadLocal",
        Args {
            id: hex::decode(id).map_err(|_| INVALID)?,
            identify: 1,
            query: json!({"markAsRead": false, "enableDeletePlaceholders": true}),
            pagination: Pagination {
                num: query.count,
                next: query.next.clone().map(Into::into),
            },
        },
    )
    .await
}

pub async fn fetch(path: &Path, request: &Request) -> Result<Vec<u8>, &'static str> {
    let socket = Async::<UnixStream>::connect(path)
        .await
        .map_err(|_| TRANSPORT)?;
    exchange(socket, request).await
}

async fn exchange(
    mut socket: Async<UnixStream>,
    request: &Request,
) -> Result<Vec<u8>, &'static str> {
    match request {
        Request::Inbox => inbox(&mut socket, 1).await,
        Request::Thread(id, query) => thread(&mut socket, id, query).await,
        Request::Action { id, action } => actions::post(&mut socket, id, action).await,
        Request::Upload {
            id,
            path,
            title,
            group,
        } => send::upload(&mut socket, id, path, title, *group).await,
        Request::Send { id, body, outbox } => send::post(&mut socket, id, body, *outbox).await,
    }
}

#[derive(Deserialize)]
struct List {
    #[serde(deserialize_with = "nullable_list")]
    conversations: Vec<Row>,
    offline: bool,
}

#[derive(Deserialize)]
struct RawParticipant {
    #[serde(default)]
    assertion: String,
    #[serde(default, rename = "fullName")]
    full_name: Option<String>,
}

#[derive(Deserialize)]
struct Row {
    #[serde(rename = "convID")]
    id: String,
    name: String,
    channel: String,
    #[serde(default)]
    headline: String,
    #[serde(default, deserialize_with = "nullable_list")]
    participants: Vec<RawParticipant>,
    #[serde(rename = "membersType")]
    members_type: Option<i32>,
    visibility: Option<u8>,
    #[serde(rename = "topicType")]
    topic_type: Option<u8>,
    time: i64,
    #[serde(rename = "readMsgID")]
    read: u32,
    #[serde(rename = "maxVisibleMsgID")]
    latest: u32,
    #[serde(default)]
    status: u8,
}

#[derive(Deserialize)]
struct History {
    thread: Thread,
    offline: bool,
}

#[derive(Deserialize)]
struct Cursor {
    #[serde(default)]
    last: bool,
    next: Option<serde_bytes::ByteBuf>,
}

#[derive(Deserialize)]
struct Thread {
    pagination: Option<Cursor>,
    #[serde(deserialize_with = "nullable_list")]
    messages: Vec<Entry>,
}

#[derive(Deserialize)]
struct Placeholder {
    #[serde(rename = "messageID")]
    id: u32,
}

#[derive(Deserialize)]
struct Entry {
    state: u8,
    valid: Option<Valid>,
    error: Option<Server>,
    placeholder: Option<Placeholder>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Valid {
    #[serde(default, deserialize_with = "nullable_list")]
    at_mentions: Vec<serde_bytes::ByteBuf>,
    #[serde(default)]
    channel_mention: i32,
    reactions: Option<actions::Reactions>,
    #[serde(default, deserialize_with = "nullable_list")]
    emojis: Vec<actions::Harvested>,
    reply_to: Option<actions::Reply>,
    sender_username: String,
    sender_device_revoked_at: Option<IgnoredAny>,
    client_header: Header,
    server_header: Server,
    message_body: Body,
}

fn author_label(mut username: String, revoked_at: Option<IgnoredAny>) -> String {
    if revoked_at.is_some() {
        username.push_str(" (revoked device)");
    }
    username
}

#[derive(Deserialize)]
struct Header {
    #[serde(rename = "outboxID")]
    outbox: Option<serde_bytes::ByteBuf>,
    sender: Option<serde_bytes::ByteBuf>,
    #[serde(rename = "b")]
    bot: Option<serde_bytes::ByteBuf>,
    #[serde(rename = "em")]
    ephemeral: Option<IgnoredAny>,
}

#[derive(Deserialize)]
struct Server {
    #[serde(rename = "messageID")]
    id: u32,
    #[serde(default, rename = "supersededBy")]
    superseded_by: u32,
    ctime: i64,
}

#[derive(Deserialize)]
struct Body {
    attachment: Option<crate::media::Attachment>,
    #[serde(rename = "messageType")]
    kind: u8,
    text: Option<Text>,
}

#[derive(Deserialize)]
struct Text {
    #[serde(rename = "replyToUID")]
    reply_uid: Option<serde_bytes::ByteBuf>,
    #[serde(rename = "replyTo")]
    reply_to: Option<u32>,
    #[serde(with = "serde_bytes")]
    body: Vec<u8>,
}

impl Row {
    fn conversation(self, zone: &TimeZone) -> Result<Conversation, &'static str> {
        let row = self;
        // Only explicit teams are channels. Keybase also uses implicit
        // teams for one-to-one and group DMs.
        let kind = if row.members_type.map_or(!row.channel.is_empty(), |t| t == 1) {
            ChatKind::Channel
        } else {
            ChatKind::Direct
        };
        let mut name = row.name;
        if !row.channel.is_empty() {
            name.push_str(" #");
            name.push_str(&row.channel);
        }
        let mut participants: Vec<crate::chat::Participant> = row
            .participants
            .into_iter()
            .filter_map(|p| {
                let username = p.assertion.trim().to_owned();
                (!username.is_empty()).then(|| crate::chat::Participant {
                    username,
                    full_name: p
                        .full_name
                        .map(|s| s.trim().to_owned())
                        .filter(|s| !s.is_empty()),
                })
            })
            .collect();
        participants.sort_by_cached_key(|p| p.username.to_ascii_lowercase());
        Ok(Conversation {
            kind,
            private_chat: row.visibility == Some(2)
                && row.topic_type == Some(1)
                && matches!(row.members_type, Some(0..=3)),
            activity: row.time,
            id: row.id,
            name,
            topic: Timestamp::from_millisecond(row.time)
                .map_err(|_| INVALID)?
                .to_zoned_datetime(zone.clone())
                .strftime("%b %d · %H:%M")
                .to_string(),
            headline: row.headline.trim().to_owned(),
            participants,
            read: row.read,
            latest: row.latest,
            muted: row.status == 4,
            messages: Vec::new(),
        })
    }
}

pub fn decode(request: &Request, bytes: &[u8]) -> Result<Page, &'static str> {
    let zone = TimeZone::system();
    match request {
        Request::Inbox => {
            let list: List = reply(1, bytes)?;
            let chats = list
                .conversations
                .into_iter()
                .map(|row| row.conversation(&zone))
                .collect::<Result<_, _>>()?;
            Ok(Page::Inbox(chats, list.offline))
        }
        Request::Thread(_, query) => {
            let history: History = reply(1, bytes)?;
            let events = history.thread.messages.len();
            // GetThreadLocal can turn a cancelled request into a zero-value
            // response. Never commit this as the end of a history walk.
            if query.next.is_some()
                && !history.offline
                && events == 0
                && history.thread.pagination.is_none()
            {
                return Err("Keybase returned no history page.");
            }
            let mut newest = 0;
            let next = history
                .thread
                .pagination
                .filter(|p| !p.last)
                .and_then(|p| p.next)
                .filter(|n| !n.is_empty())
                .map(|n| n.into_vec());
            let mut messages = Vec::new();
            for entry in history.thread.messages.into_iter().rev() {
                match entry.state {
                    1 => {
                        let msg = entry.valid.ok_or(INVALID)?;
                        newest = newest.max(msg.server_header.id);
                        let ephemeral = msg.client_header.ephemeral.is_some();
                        let meta = actions::meta(&msg);
                        let mut attachment = None;
                        let body = if ephemeral {
                            "[Exploding message]".into()
                        } else {
                            match msg.message_body.kind {
                                1 => String::from_utf8(msg.message_body.text.ok_or(INVALID)?.body)
                                    .unwrap_or_else(|bad| {
                                        String::from_utf8_lossy(bad.as_bytes()).into_owned()
                                    }),
                                2 => {
                                    attachment = msg.message_body.attachment;
                                    attachment
                                        .as_ref()
                                        .map(|a| a.label())
                                        .unwrap_or_else(|| "[Attachment]".into())
                                }
                                _ => continue,
                            }
                        };
                        let author =
                            author_label(msg.sender_username, msg.sender_device_revoked_at);
                        let timestamp = msg.server_header.ctime;
                        let local = Timestamp::from_millisecond(timestamp)
                            .map_err(|_| INVALID)?
                            .to_zoned_datetime(zone.clone());
                        messages.push(Message {
                            id: msg.server_header.id,
                            author,
                            timestamp,
                            meta,
                            attachment,
                            day: local.strftime("%a, %b %d, %Y").to_string(),
                            time: local.strftime("%H:%M").to_string(),
                            body,
                        });
                    }
                    2 => {
                        let error = entry.error.ok_or(INVALID)?;
                        newest = newest.max(error.id);
                        let local = Timestamp::from_millisecond(error.ctime)
                            .map_err(|_| INVALID)?
                            .to_zoned_datetime(zone.clone());
                        messages.push(Message {
                            id: error.id,
                            timestamp: error.ctime,
                            author: "Keybase".into(),
                            body: "Message unavailable".into(),
                            day: local.strftime("%a, %b %d, %Y").to_string(),
                            time: local.strftime("%H:%M").to_string(),
                            ..Default::default()
                        })
                    }
                    4 => {
                        if let Some(placeholder) = entry.placeholder {
                            newest = newest.max(placeholder.id);
                        }
                    }
                    _ => continue,
                }
            }
            Ok(Page::Thread(ThreadPage {
                newest,
                messages,
                next,
                events,
                offline: history.offline,
            }))
        }
        Request::Action { .. } | Request::Send { .. } | Request::Upload { .. } => {
            send::receipt(bytes)
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum Summary {
    Text {
        id: u32,
        author: String,
        excerpt: String,
    },
    Deleted(u32),
}

/// Rebuild local attention previews without reading intervening history.
pub async fn summaries(path: &Path, id: &str, ids: &[u32]) -> Result<Vec<Summary>, &'static str> {
    #[derive(Serialize)]
    struct Args<'a> {
        #[serde(rename = "conversationID", with = "serde_bytes")]
        conversation: Vec<u8>,
        #[serde(rename = "messageIDs")]
        ids: &'a [u32],
        #[serde(rename = "identifyBehavior")]
        identify: u8,
    }
    #[derive(Deserialize)]
    struct Batch {
        #[serde(deserialize_with = "nullable_list")]
        messages: Vec<Entry>,
        offline: bool,
    }
    let mut socket = Async::<UnixStream>::connect(path)
        .await
        .map_err(|_| TRANSPORT)?;
    let data = call(
        &mut socket,
        1,
        "chat.1.local.GetMessagesLocal",
        Args {
            conversation: hex::decode(id).map_err(|_| INVALID)?,
            ids,
            identify: 1,
        },
    )
    .await?;
    let batch: Batch = reply(1, &data)?;
    if batch.offline {
        return Err(TRANSPORT);
    }
    let mut present = std::collections::HashSet::new();
    let mut complete = !batch.messages.is_empty();
    let mut results = Vec::new();
    for entry in batch.messages {
        match entry.state {
            1 => {
                let msg = entry.valid.ok_or(INVALID)?;
                let id = msg.server_header.id;
                present.insert(id);
                if msg.client_header.ephemeral.is_some() || msg.sender_device_revoked_at.is_some() {
                    continue;
                }
                let body = match msg.message_body.kind {
                    1 => String::from_utf8_lossy(
                        &msg.message_body.text.as_ref().ok_or(INVALID)?.body,
                    ),
                    2 => "[Attachment]".into(),
                    _ => continue,
                };
                results.push(Summary::Text {
                    id,
                    author: msg.sender_username,
                    excerpt: crate::actions::attention_preview(&body),
                });
            }
            2 => {
                let error = entry.error.ok_or(INVALID)?;
                present.insert(error.id);
            }
            _ => complete = false,
        }
    }
    // GetMessagesLocal omits deleted/expunged messages, but aborted calls also return
    // an empty batch with offline: false. Only prune missing IDs on a complete non-empty batch.
    if complete {
        for &id in ids {
            if !present.contains(&id) {
                results.push(Summary::Deleted(id));
            }
        }
    }
    Ok(results)
}

#[cfg(test)]
pub(crate) fn read_test_frame(stream: &mut impl std::io::Read) -> Vec<u8> {
    let len: usize = rmp_serde::from_read(&mut *stream).unwrap();
    let mut frame = vec![0; len];
    stream.read_exact(&mut frame).unwrap();
    frame
}

#[cfg(test)]
pub(crate) fn write_test_frame(stream: &mut impl std::io::Write, payload: &[u8]) {
    stream
        .write_all(&rmp_serde::to_vec(&payload.len()).unwrap())
        .unwrap();
    stream.write_all(payload).unwrap();
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures_lite::future::block_on;
    use std::io::Write;

    #[test]
    fn pending_previews_fetch_only_requested_ids_and_hide_restricted_content() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("chat");
        let listener = std::os::unix::net::UnixListener::bind(&path).unwrap();
        let server = std::thread::spawn(move || {
            let (mut peer, _) = listener.accept().unwrap();
            let bytes = read_test_frame(&mut peer);
            #[derive(Deserialize)]
            struct Args {
                #[serde(rename = "conversationID")]
                id: serde_bytes::ByteBuf,
                #[serde(rename = "messageIDs")]
                ids: Vec<u32>,
            }
            let (_, seq, method, [args]): (u8, u32, String, [Args; 1]) =
                rmp_serde::from_slice(&bytes).unwrap();
            assert_eq!(method, "chat.1.local.GetMessagesLocal");
            assert_eq!(args.id.as_ref(), [0xde, 0xad]);
            assert_eq!(args.ids, [5, 101, 102, 103, 105]);
            let msg = |id: u32, header: serde_json::Value, revoked: serde_json::Value| {
                json!({"state":1,"valid":{
                "senderUsername":"sam","clientHeader":header,"senderDeviceRevokedAt":revoked,
                "serverHeader":{"messageID":id,"ctime":500},
                "messageBody":{"messageType":1,"text":{"body":"hello"}}}})
            };
            // 105 is omitted by Keybase when deleted/expunged; 101/102/103 remain present but hidden.
            let rows = [
                msg(5, json!({}), json!(null)),
                msg(101, json!({"em":{}}), json!(null)),
                json!({"state":2,"error":{"messageID":102,"ctime":500}}),
                msg(103, json!({}), json!(1)),
            ];
            let data =
                rmp_serde::to_vec(&json!([1,seq,null,{"offline":false,"messages":rows}])).unwrap();
            write_test_frame(&mut peer, &data);
        });
        let result = block_on(summaries(&path, "dead", &[5, 101, 102, 103, 105]));
        server.join().unwrap();
        assert_eq!(
            result.unwrap(),
            [
                Summary::Text {
                    id: 5,
                    author: "sam".into(),
                    excerpt: "hello".into()
                },
                Summary::Deleted(105),
            ]
        );
    }

    #[test]
    fn cancelling_a_read_closes_the_socket() {
        let (client, peer) = UnixStream::pair().unwrap();
        let mut peer = Async::new(peer).unwrap();
        let call = exchange(Async::new(client).unwrap(), &Request::Inbox);
        assert!(block_on(futures_lite::future::poll_once(call)).is_none());
        let mut sent = Vec::new();
        // Allow EOF to propagate if another test is concurrently spawning the service.
        block_on(futures_lite::future::or(
            async {
                peer.read_to_end(&mut sent).await.unwrap();
            },
            async {
                async_io::Timer::after(std::time::Duration::from_secs(2)).await;
                panic!("the cancelled call kept its socket open");
            },
        ));
        assert!(!sent.is_empty());
    }

    #[test]
    fn inbox_uses_membership_and_raw_activity() {
        let row = |name, channel, members| {
            json!({
                "name":name, "channel":channel, "membersType":members, "time":123456789,
                "convID":name, "readMsgID":2, "maxVisibleMsgID":4
            })
        };
        let response = rmp_serde::to_vec(&json!([1,1,null,{"offline":false,"conversations":[
            row("team","",1), row("eli,maya","project",2),
            row("maya","",3), row("eli","",0)
        ]}]))
        .unwrap();
        let Page::Inbox(chats, _) = decode(&Request::Inbox, &response).unwrap() else {
            unreachable!()
        };
        assert_eq!(chats[0].kind, ChatKind::Channel);
        assert_eq!(chats[0].activity, 123456789);
        assert!(chats[1..].iter().all(|c| c.kind == ChatKind::Direct));
    }

    #[test]
    fn bootstrap_supplies_account_and_ranked_reactions() {
        let packet = |logged_in: bool, top: serde_json::Value| {
            rmp_serde::to_vec(&json!([1,1,null,{
                "loggedIn": logged_in, "username":"sam","uid":"abcd",
                "userReacjis":{"topReacjis":top}
            }]))
            .unwrap()
        };
        let user =
            decode_account(&packet(true, json!([{"name":":wave:"},{"name":":heart:"}]))).unwrap();
        assert_eq!(user.username, "sam");
        assert_eq!(user.uid, [0xab, 0xcd]);
        assert_eq!(user.frequent, [":wave:", ":heart:"]);
        assert!(
            decode_account(&packet(true, json!(null)))
                .unwrap()
                .frequent
                .is_empty()
        );
        assert!(matches!(
            decode_account(&packet(false, json!(null))),
            Err(SIGNED_OUT)
        ));
    }

    #[test]
    fn missing_inbox_is_not_an_empty_inbox() {
        let packet = |body| rmp_serde::to_vec(&json!([1, 1, null, body])).unwrap();
        let missing = packet(json!({"offline":false}));
        assert!(decode(&Request::Inbox, &missing).is_err());
        let empty = packet(json!({"offline":false, "conversations":null}));
        assert!(
            matches!(decode(&Request::Inbox,&empty), Ok(Page::Inbox(chats,false)) if chats.is_empty())
        );
    }

    #[test]
    fn isolated_service_requires_login() {
        service::check().unwrap();
    }

    #[test]
    fn read_frame_handles_fragmented_prefixes_and_rejects_bad_lengths() {
        // Multi-byte length prefixes (1-byte 0xcc and 2-byte 0xcd) arriving in 1-byte fragments.
        for payload in [vec![b'a'; 130], vec![b'b'; 300]] {
            let (client, mut peer) = UnixStream::pair().unwrap();
            let prefix = rmp_serde::to_vec(&payload.len()).unwrap();
            assert!(prefix.len() >= 2);
            let expected = payload.clone();
            let writer = std::thread::spawn(move || {
                for byte in prefix {
                    peer.write_all(&[byte]).unwrap();
                }
                peer.write_all(&payload).unwrap();
            });
            let mut stream = Async::new(client).unwrap();
            assert_eq!(block_on(read_frame(&mut stream)).unwrap(), expected);
            writer.join().unwrap();
        }
        // Reject len == 0, len > 100 MiB, u64 overflow, negative int, non-int, and truncated data.
        let over_limit = rmp_serde::to_vec(&(100u32 * 1024 * 1024 + 1)).unwrap();
        let u64_overflow = rmp_serde::to_vec(&(1u64 << 32)).unwrap();
        for (raw, expected) in [
            (vec![0x00], INVALID),
            (over_limit, INVALID),
            (u64_overflow, INVALID),
            (vec![0xd0, 0xff], INVALID),
            (vec![0xc0], INVALID),
            (vec![0xcd, 0x01], TRANSPORT),
            (vec![0x04, b'a', b'b'], TRANSPORT),
        ] {
            let (client, mut peer) = UnixStream::pair().unwrap();
            peer.write_all(&raw).unwrap();
            drop(peer);
            let mut stream = Async::new(client).unwrap();
            assert_eq!(block_on(read_frame(&mut stream)), Err(expected));
        }
    }

    #[test]
    fn rejects_unrelated_replies_and_errors() {
        let bytes = rmp_serde::to_vec(&json!([1, 2, null, true])).unwrap();
        assert_eq!(reply::<bool>(1, &bytes), Err(INVALID));
        let bytes = rmp_serde::to_vec(&json!([1, 1, {"code":201}, null])).unwrap();
        assert_eq!(reply::<bool>(1, &bytes), Err(SIGNED_OUT));
    }

    #[test]
    fn thread_peeks_and_hides_ephemeral_text() {
        let (client, mut service) = UnixStream::pair().unwrap();
        let mut client = Async::new(client).unwrap();
        let server = std::thread::spawn(move || {
            #[derive(Deserialize)]
            struct Args {
                #[serde(rename = "conversationID", with = "serde_bytes")]
                id: Vec<u8>,
                query: serde_json::Value,
                pagination: serde_json::Value,
            }
            let frame = read_test_frame(&mut service);
            let (kind, seq, method, [args]): (u8, u32, String, [Args; 1]) =
                rmp_serde::from_slice(&frame).unwrap();
            assert_eq!((kind, seq), (0, 1));
            assert_eq!(method, "chat.1.local.getThreadLocal");
            assert_eq!(args.id, [0xde, 0xad]);
            assert_eq!(args.query["markAsRead"], false);
            assert_eq!(args.query["enableDeletePlaceholders"], true);
            assert_eq!(args.pagination["num"], 40);
            let msg = |header, body| {
                json!({"state":1,"valid":{
                    "senderUsername":"maya","clientHeader":header,"serverHeader":{"ctime":1000,"messageID":1},
                    "messageBody":{"messageType":1,"text":{"body":body}}
                }})
            };
            let response = rmp_serde::to_vec(&json!([1,1,null,{
                "offline":false,"thread":{"messages":[
                    {"state":4,"placeholder":{"messageID":4,"hidden":true}},
                    msg(json!({"em":{},"outboxID":[1,2,3,4,5,6,7,8]}),"private"),
                    {"state":2,"error":{"messageID":2,"ctime":1000}},
                    msg(json!({"outboxID":[9,8,7,6,5,4,3,2]}),"earlier")
                ]}
            }]))
            .unwrap();
            write_test_frame(&mut service, &response);
        });
        let mut bytes = block_on(thread(&mut client, "dead", &HistoryQuery::default())).unwrap();
        server.join().unwrap();
        let Page::Thread(ThreadPage {
            newest,
            messages,
            offline: false,
            ..
        }) = decode(
            &Request::Thread("dead".into(), HistoryQuery::default()),
            &bytes,
        )
        .unwrap()
        else {
            panic!()
        };
        assert_eq!(newest, 4);
        assert_eq!(messages[0].body, "earlier");
        assert_eq!(messages[0].meta.outbox, Some([9, 8, 7, 6, 5, 4, 3, 2]));
        assert_eq!(messages[1].body, "Message unavailable");
        assert_eq!(messages[1].day, messages[0].day);
        assert_eq!(messages[1].time, messages[0].time);
        assert_eq!(messages[2].body, "[Exploding message]");
        assert_eq!(messages[2].meta.outbox, Some([1, 2, 3, 4, 5, 6, 7, 8]));
        assert!(!messages[2].meta.text);

        // Go strings can contain arbitrary bytes. One bad byte must not hide the page.
        let offset = bytes.windows(7).position(|w| w == b"earlier").unwrap();
        bytes[offset] = 0xff;
        let Page::Thread(ThreadPage { messages, .. }) = decode(
            &Request::Thread("dead".into(), HistoryQuery::default()),
            &bytes,
        )
        .unwrap() else {
            panic!()
        };
        assert_eq!(messages[0].body, "�arlier");
    }

    #[test]
    fn inbox_decode_reads_headline_and_sorted_participants() {
        let packet = |body| rmp_serde::to_vec(&json!([1, 1, null, body])).unwrap();
        let data = packet(json!({
            "offline": false,
            "conversations": [{
                "convID": "c1",
                "name": "ops",
                "channel": "deploy",
                "headline": "  Release coordination  ",
                "participants": [
                    {"assertion": "zoe", "fullName": "Zoe K"},
                    {"assertion": "Alice", "fullName": "  "},
                    {"assertion": ""}
                ],
                "membersType": 1,
                "time": 1000,
                "readMsgID": 1,
                "maxVisibleMsgID": 2,
                "status": 0
            }]
        }));
        let Page::Inbox(chats, false) = decode(&Request::Inbox, &data).unwrap() else {
            panic!()
        };
        assert_eq!(chats[0].headline, "Release coordination");
        assert_eq!(chats[0].participants.len(), 2);
        assert_eq!(chats[0].participants[0].username, "Alice");
        assert_eq!(chats[0].participants[0].full_name, None);
        assert_eq!(chats[0].participants[1].username, "zoe");
        assert_eq!(chats[0].participants[1].full_name.as_deref(), Some("Zoe K"));
    }

    #[test]
    fn fetch_participants_encodes_conv_id_and_sorts_members() {
        let (client, mut service) = UnixStream::pair().unwrap();
        let mut client = Async::new(client).unwrap();
        let server = std::thread::spawn(move || {
            #[derive(Deserialize)]
            struct Args {
                #[serde(rename = "convID", with = "serde_bytes")]
                id: Vec<u8>,
            }
            let frame = read_test_frame(&mut service);
            let (kind, seq, method, [args]): (u8, u32, String, [Args; 1]) =
                rmp_serde::from_slice(&frame).unwrap();
            assert_eq!((kind, seq), (0, 1));
            assert_eq!(method, "chat.1.local.getParticipants");
            assert_eq!(args.id, [0xde, 0xad]);
            let response = rmp_serde::to_vec(&json!([1, 1, null, [
                {"username": "maya", "fullname": "Maya Lin"},
                {"username": "eli", "fullname": ""},
                {"username": ""}
            ]]))
            .unwrap();
            write_test_frame(&mut service, &response);
        });
        let members = block_on(fetch_participants(&mut client, "dead")).unwrap();
        server.join().unwrap();
        assert_eq!(members.len(), 2);
        assert_eq!(members[0].username, "eli");
        assert_eq!(members[0].full_name, None);
        assert_eq!(members[1].username, "maya");
        assert_eq!(members[1].full_name.as_deref(), Some("Maya Lin"));
    }

    #[test]
    #[ignore = "requires a provisioned Keycap profile with the app closed"]
    fn signed_in_reads() {
        assert_eq!(
            std::env::var("KEYCAP_TEST_SIGNED_IN").as_deref(),
            Ok("1"),
            "Set KEYCAP_TEST_SIGNED_IN=1 to use your provisioned profile"
        );
        let service = service::Service::start().unwrap();
        let path = service.path();
        let read = |request| {
            let start = std::time::Instant::now();
            let bytes = block_on(fetch(Path::new(&path), &request)).unwrap();
            let elapsed = start.elapsed();
            let page = decode(&request, &bytes).unwrap();
            println!(
                "RPC {:.2} ms, decode {:.2} ms",
                elapsed.as_secs_f64() * 1000.,
                (start.elapsed() - elapsed).as_secs_f64() * 1000.
            );
            page
        };
        let Page::Inbox(chats, _) = read(Request::Inbox) else {
            unreachable!()
        };
        let chat = if let Ok(channel) = std::env::var("KEYCAP_TEST_CHANNEL") {
            let mut matches = chats
                .iter()
                .filter(|c| c.name.ends_with(&format!(" #{channel}")));
            let selected = matches.next().expect("no matching chat");
            assert!(matches.next().is_none(), "ambiguous channel name");
            selected
        } else {
            chats.first().expect("need a chat")
        };
        let id = chat.id.clone();
        assert!(
            !block_on(account(Path::new(&path)))
                .unwrap()
                .username
                .is_empty()
        );
        let mut verify = block_on(Async::<UnixStream>::connect(&path)).unwrap();
        block_on(send::resolve(&mut verify, &id)).unwrap();
        let mut listener = block_on(Async::<UnixStream>::connect(&path)).unwrap();
        block_on(updates::register(&mut listener)).unwrap();
        let Page::Thread(page) = read(Request::Thread(id.clone(), HistoryQuery::default())) else {
            unreachable!()
        };
        println!("Latest page: {} messages", page.messages.len());
        assert!(page.messages.windows(2).all(|m| m[0].id < m[1].id));
        if std::env::var_os("KEYCAP_TEST_CHANNEL").is_some() && page.next.is_some() {
            let Page::Thread(older) = read(Request::Thread(
                id,
                HistoryQuery {
                    next: page.next,
                    ..Default::default()
                },
            )) else {
                unreachable!()
            };
            println!("Older page: {} messages", older.messages.len());
            if let (Some(first), Some(last)) = (page.messages.first(), older.messages.last()) {
                assert!(last.id < first.id);
            }
        }
    }
}
