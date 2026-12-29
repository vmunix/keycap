use super::*;
use crate::actions::{Action, CustomEmoji, EmojiImage, EmojiSource, Meta, excerpt};
use std::collections::BTreeMap;

#[derive(Deserialize)]
pub(super) struct Reactions {
    reactions: Option<BTreeMap<String, BTreeMap<String, IgnoredAny>>>,
}

#[derive(Deserialize)]
pub(super) struct Harvested {
    alias: serde_bytes::ByteBuf,
    source: RemoteSource,
}

#[derive(Deserialize)]
struct RemoteSource {
    typ: i64,
    message: Option<SourceMessage>,
    stockalias: Option<StockAlias>,
}

#[derive(Deserialize)]
struct SourceMessage {
    #[serde(rename = "convID")]
    chat: Option<serde_bytes::ByteBuf>,
    #[serde(rename = "msgID")]
    id: u64,
}

#[derive(Deserialize)]
struct StockAlias {
    text: serde_bytes::ByteBuf,
}

impl Harvested {
    // The service forwards sender-provided metadata. Skip an unusable emoji
    // here so it cannot prevent the rest of the thread page from decoding.
    fn emoji(&self) -> Option<CustomEmoji> {
        let source = match self.source.typ {
            0 => {
                let m = self.source.message.as_ref()?;
                EmojiSource::Image(EmojiImage {
                    chat: hex::encode(m.chat.as_ref()?),
                    message: m.id.try_into().ok()?,
                })
            }
            1 => {
                let stock = self.source.stockalias.as_ref()?;
                EmojiSource::Stock(std::str::from_utf8(&stock.text).ok()?.into())
            }
            _ => return None,
        };
        Some(CustomEmoji {
            alias: std::str::from_utf8(&self.alias).ok()?.into(),
            source,
        })
    }
}

#[derive(Deserialize)]
struct Directory {
    emojis: Groups,
}
#[derive(Deserialize)]
struct Groups {
    #[serde(deserialize_with = "nullable_list")]
    emojis: Vec<Group>,
}
#[derive(Deserialize)]
struct Group {
    #[serde(deserialize_with = "nullable_list")]
    emojis: Vec<Entry>,
}
#[derive(Deserialize)]
struct Entry {
    alias: serde_bytes::ByteBuf,
    #[serde(rename = "remoteSource")]
    remote: RemoteSource,
}

fn catalog(data: &[u8]) -> Result<Vec<CustomEmoji>, &'static str> {
    let directory: Directory = reply(1, data)?;
    Ok(directory
        .emojis
        .emojis
        .into_iter()
        .flat_map(|g| g.emojis)
        .filter_map(|entry| {
            Harvested {
                alias: entry.alias,
                source: entry.remote,
            }
            .emoji()
        })
        .filter(|e| {
            !e.alias.is_empty()
                && !e
                    .alias
                    .contains(|c: char| c == ':' || c.is_whitespace() || c.is_control())
        })
        .collect())
}

// A full lookup overwrites Keybase's account-wide send-time alias map.
// Team-only lookups preserve the current team's names without changing that map.
pub(crate) async fn user_emojis(path: &Path, chat: &str) -> Result<Vec<CustomEmoji>, &'static str> {
    #[derive(Serialize)]
    struct Args {
        #[serde(rename = "convID")]
        id: serde_bytes::ByteBuf,
        opts: serde_json::Value,
    }
    let args = Args {
        id: hex::decode(chat).map_err(|_| INVALID)?.into(),
        opts: json!({"getAliases":true,"onlyInTeam":true,"getCreationInfo":false}),
    };
    let mut socket = Async::<UnixStream>::connect(path)
        .await
        .map_err(|_| TRANSPORT)?;
    let data = call(&mut socket, 1, "chat.1.local.userEmojis", args).await?;
    catalog(&data)
}

// A single level is enough for a quote. Don't recursively expand reply chains.
#[derive(Deserialize)]
pub(super) struct Reply {
    valid: Option<QuotedMessage>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct QuotedMessage {
    client_header: Header,
    sender_username: String,
    sender_device_revoked_at: Option<IgnoredAny>,
    message_body: Body,
}

pub(super) fn meta(valid: &Valid) -> Meta {
    if valid.sender_device_revoked_at.is_some() {
        return Meta::default();
    }
    let header = &valid.client_header;
    let outbox = header
        .outbox
        .as_deref()
        .and_then(|id| id.as_slice().try_into().ok());
    if header.ephemeral.is_some() {
        // A conversation policy can make our own send ephemeral. Match its
        // echo even when the receipt was lost, without exposing its content.
        return Meta {
            outbox,
            ..Meta::default()
        };
    }
    let text = valid.message_body.kind == 1;
    let reply_to = valid.message_body.text.as_ref().and_then(|t| t.reply_to);
    let quote = reply_to.map(|id| {
        let Some(quoted) = valid.reply_to.as_ref().and_then(|r| r.valid.as_ref()) else {
            return format!("Reply to message #{id}");
        };
        if quoted.client_header.ephemeral.is_some() {
            return "[Exploding message]".to_owned();
        }
        if quoted.sender_device_revoked_at.is_some() {
            return "[Message from a revoked device]".to_owned();
        }
        let body = match (quoted.message_body.kind, &quoted.message_body.text) {
            (1, Some(t)) => String::from_utf8_lossy(&t.body),
            (2, _) => "[Attachment]".into(),
            _ => return format!("Reply to message #{id}"),
        };
        excerpt(&quoted.sender_username, &body)
    });
    let reactions = valid
        .reactions
        .as_ref()
        .and_then(|r| r.reactions.as_ref())
        .into_iter()
        .flatten()
        .filter(|(_, users)| !users.is_empty())
        .map(|(name, users)| (name.clone(), users.keys().cloned().collect()))
        .collect();
    let reply_uid = valid
        .message_body
        .text
        .as_ref()
        .and_then(|t| t.reply_uid.as_ref())
        .or_else(|| {
            valid
                .reply_to
                .as_ref()?
                .valid
                .as_ref()?
                .client_header
                .sender
                .as_ref()
        });
    Meta {
        outbox,
        channel_mention: valid.channel_mention != 0,
        mentions: valid.at_mentions.iter().map(|uid| uid.to_vec()).collect(),
        reply_uid: reply_uid.map(|uid| uid.to_vec()),
        // A human can also address a bot. Only a matching sender is a bot.
        bot: header
            .bot
            .as_ref()
            .is_some_and(|b| !b.is_empty() && Some(b) == header.sender.as_ref()),
        text,
        attachment: valid.message_body.kind == 2,
        edited: text && valid.server_header.superseded_by != 0,
        reply_to,
        quote,
        reactions,
        emojis: valid.emojis.iter().filter_map(Harvested::emoji).collect(),
    }
}

pub(super) async fn post(
    socket: &mut Async<UnixStream>,
    id: &str,
    action: &Action,
) -> Result<Vec<u8>, &'static str> {
    use send::Payload;
    let payload = match action {
        Action::Reply(target, body, outbox) => Payload::text(body, Some(*target), *outbox)?,
        Action::Edit(target, body) => {
            Payload::supersede(*target, 3, json!({"edit":{"messageID":target,"body":body}}))
        }
        // The service expands this target to its edits and associated assets.
        Action::Delete(target) => {
            Payload::supersede(*target, 4, json!({"delete":{"messageIDs":[target]}}))
        }
        // The blocking sender toggles an existing reaction from this user.
        Action::React(target, emoji) => {
            Payload::supersede(*target, 13, json!({"reaction":{"m":target,"b":emoji}}))
        }
    };
    send::publish(socket, id, payload).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalog_uses_remote_sources_and_preserves_numbered_aliases() {
        let value = json!([1,1,null,{"emojis":{"emojis":[{"emojis":null},{"emojis":[
            {"alias":"ship#2","source":{"str":"unused"},"remoteSource":{"typ":0,"message":{"convID":[171],"msgID":42}}},
            {"alias":"hello","remoteSource":{"typ":1,"stockalias":{"text":"wave"}}}
        ]}]}}]);
        let items = catalog(&rmp_serde::to_vec(&value).unwrap()).unwrap();
        assert_eq!(items[0].alias, "ship#2");
        assert_eq!(
            items[0].source,
            EmojiSource::Image(EmojiImage {
                chat: "ab".into(),
                message: 42
            })
        );
        assert_eq!(items[1].source, EmojiSource::Stock("wave".into()));
    }

    #[test]
    fn metadata_keeps_custom_emoji_sources_but_not_for_hidden_messages() {
        let image = |alias: &str, id: u64| {
            json!({"alias":alias,"isBig":false,"isCrossTeam":false,"source":{
                "typ":0,"message":{"convID":[0xab, 0x01],"msgID":id,"isAlias":false}}})
        };
        let mut value = json!({
            "senderUsername":"sam","clientHeader":{},"serverHeader":{"ctime":1,"messageID":5},
            "messageBody":{"messageType":1,"text":{"body":[97]}},
            "emojis":[image("party", 1 << 32), image("party", 7), image("party", 8),
                {"alias":"missing","source":{"typ":0,"message":{"convID":null,"msgID":12}}},
                {"alias":[255],"source":{"typ":1,"stockalias":{"text":":wave:"}}},
                {"alias":"yes","source":{"typ":1,"stockalias":{"text":":+1:","username":"sam","time":1}}},
                {"alias":"future","source":{"typ":9,"stockalias":{"text":":wave:"}}}]
        });
        let decode = |value: &serde_json::Value| {
            let valid: Valid = rmp_serde::from_slice(&rmp_serde::to_vec(value).unwrap()).unwrap();
            meta(&valid)
        };
        let m = decode(&value);
        assert_eq!(m.emojis.len(), 3);
        assert_eq!(
            m.emoji("party"),
            Some(&EmojiSource::Image(EmojiImage {
                chat: "ab01".into(),
                message: 7
            }))
        );
        assert_eq!(m.emoji("yes"), Some(&EmojiSource::Stock(":+1:".into())));
        assert_eq!(m.emoji("future"), None);
        value["clientHeader"] = json!({"em":{}});
        assert!(decode(&value).emojis.is_empty());
        value["clientHeader"] = json!({});
        value["emojis"] = json!(null);
        assert!(decode(&value).emojis.is_empty());
    }

    #[test]
    fn metadata_uses_resolved_quote_and_reaction_users() {
        let mut value = json!({
            "senderUsername":"sam","channelMention":2,"clientHeader":{},"serverHeader":{"ctime":1,"messageID":5,"supersededBy":7},
            "messageBody":{"messageType":1,"text":{"body":[97],"replyTo":2}},
            "reactions":{"reactions":{":+1:":{"sam":{},"eli":{}}}},
            "replyTo":{"valid":{"senderUsername":"eli","clientHeader":{},
                "messageBody":{"messageType":1,"text":{"body":[104,105]}}}}
        });
        let decode = |value: &serde_json::Value| {
            let valid: Valid = rmp_serde::from_slice(&rmp_serde::to_vec(value).unwrap()).unwrap();
            meta(&valid)
        };
        let metadata = decode(&value);
        assert_eq!(metadata.reply_to, Some(2));
        assert_eq!(metadata.quote.as_deref(), Some("eli  hi"));
        assert_eq!(
            metadata.reactions,
            vec![(
                ":+1:".to_string(),
                vec!["eli".to_string(), "sam".to_string()]
            )]
        );
        assert!(metadata.edited);
        value["clientHeader"] = json!({"sender":[2],"b":[3]});
        value["messageBody"]["text"]["replyToUID"] = json!([4]);
        value["atMentions"] = json!([[4], [5]]);
        let m = decode(&value);
        assert!(!m.bot);
        assert_eq!(m.mentions, [vec![4], vec![5]]);
        assert!(m.channel_mention);
        assert_eq!(m.reply_uid, Some(vec![4]));
        value["clientHeader"]["b"] = json!([2]);
        assert!(decode(&value).bot);
        value["atMentions"] = json!(null);
        assert!(decode(&value).mentions.is_empty());
        value["replyTo"]["valid"]["clientHeader"]["em"] = json!({});
        assert_eq!(decode(&value).quote.as_deref(), Some("[Exploding message]"));
        value["senderDeviceRevokedAt"] = json!(1);
        assert_eq!(decode(&value), Meta::default());
        value["senderDeviceRevokedAt"] = json!(null);
        value["clientHeader"]["em"] = json!({});
        assert_eq!(decode(&value), Meta::default());
    }
}
