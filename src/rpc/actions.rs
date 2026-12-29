use super::*;
use crate::actions::{Action, Meta, excerpt};
use std::collections::BTreeMap;

#[derive(Deserialize)]
pub(super) struct Reactions {
    reactions: Option<BTreeMap<String, BTreeMap<String, IgnoredAny>>>,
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
    fn metadata_uses_resolved_quote_and_reaction_users() {
        let mut value = json!({
            "senderUsername":"sam","clientHeader":{},"serverHeader":{"ctime":1,"messageID":5,"supersededBy":7},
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
