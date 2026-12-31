use super::*;

#[derive(Deserialize)]
pub(crate) struct Profile {
    #[serde(rename = "fullName")]
    pub full_name: String,
    pub location: String,
    pub bio: String,
    pub blocked: bool,
}

// Only literal usernames can be DM targets. TLF names can also contain
// social assertions, readers, and comma-separated lists of writers.
pub(crate) fn is_username(name: &str) -> bool {
    (2..=16).contains(&name.len())
        && !name.eq_ignore_ascii_case("keybase")
        && !name.starts_with('_')
        && !name.contains("__")
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

pub(crate) async fn profile(path: &Path, peer: &str) -> Result<Profile, &'static str> {
    if !is_username(peer) {
        return Err(INVALID);
    }
    let mut socket = Async::<UnixStream>::connect(path)
        .await
        .map_err(|_| TRANSPORT)?;
    let data = call(
        &mut socket,
        1,
        "keybase.1.user.userCard",
        json!({"sessionID": 0, "username": peer, "useSession": true}),
    )
    .await?;
    reply(1, &data)
}

pub(crate) async fn direct(
    path: &Path,
    me: &str,
    peer: &str,
) -> Result<Conversation, &'static str> {
    if !is_username(me) || !is_username(peer) || me.eq_ignore_ascii_case(peer) {
        return Err(INVALID);
    }
    // Keybase resolves an existing conversation before creating a new one.
    // For a private implicit team the service adds the signed-in user.
    let mut socket = Async::<UnixStream>::connect(path)
        .await
        .map_err(|_| TRANSPORT)?;
    let data = call(
        &mut socket,
        1,
        "chat.1.local.newConversationLocal",
        json!({"tlfName": peer, "topicType": 1, "tlfVisibility": 2,
               "membersType": 2, "identifyBehavior": 1}),
    )
    .await?;
    decode_direct(&data, me, peer)
}

fn decode_direct(data: &[u8], me: &str, peer: &str) -> Result<Conversation, &'static str> {
    #[derive(Deserialize)]
    struct Opened {
        #[serde(rename = "uiConv")]
        chat: Row,
        #[serde(rename = "identifyFailures", deserialize_with = "nullable_list")]
        failures: Vec<IgnoredAny>,
    }
    let Opened { chat, failures } = reply(1, data)?;
    if !failures.is_empty() {
        return Err("Keybase could not verify the conversation.");
    }
    let chat = chat.conversation(&TimeZone::system())?;
    if !chat.is_dm_between(me, peer) || chat.id.is_empty() || hex::decode(&chat.id).is_err() {
        return Err(INVALID);
    }
    Ok(chat)
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures_lite::future::block_on;
    use serde_json::Value;

    fn opened() -> Value {
        json!({"uiConv": {"convID":"ab12", "name":"maya,eli", "channel":"",
             "membersType":2, "visibility":2, "topicType":1, "time":1000,
             "readMsgID":1, "maxVisibleMsgID":2}, "identifyFailures":null})
    }

    #[test]
    fn profile_and_dm_are_separate_calls_without_a_post() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("chat");
        let listener = std::os::unix::net::UnixListener::bind(&path).unwrap();
        let server = std::thread::spawn(move || {
            for action in [
                "keybase.1.user.userCard",
                "chat.1.local.newConversationLocal",
            ] {
                let (mut stream, _) = listener.accept().unwrap();
                let frame = read_test_frame(&mut stream);
                let (_, seq, method, [args]): (u8, u32, String, [Value; 1]) =
                    rmp_serde::from_slice(&frame).unwrap();
                assert_eq!(method, action);
                let body = if method == "keybase.1.user.userCard" {
                    assert_eq!(args["username"], "eli");
                    json!({"fullName":"Eli", "location":"Vancouver", "bio":"Hello", "blocked":false})
                } else {
                    assert_eq!(
                        args,
                        json!({"tlfName":"eli","topicType":1,"tlfVisibility":2,
                                    "membersType":2,"identifyBehavior":1})
                    );
                    opened()
                };
                write_test_frame(
                    &mut stream,
                    &rmp_serde::to_vec(&json!([1, seq, null, body])).unwrap(),
                );
            }
        });
        let profile = block_on(profile(&path, "eli")).unwrap();
        assert_eq!(profile.bio, "Hello");
        let chat = block_on(direct(&path, "maya", "eli")).unwrap();
        assert_eq!(chat.kind, ChatKind::Direct);
        assert_eq!(chat.id, "ab12");
        assert_eq!(chat.latest, 2);
        server.join().unwrap();
    }

    #[test]
    fn only_a_private_pair_of_usernames_can_be_opened() {
        for peer in [
            "maya",
            "MAYA",
            "eli,maya",
            "eli@github",
            "Keybase",
            "eli#sam",
            "",
        ] {
            assert_eq!(
                block_on(direct(Path::new("unused"), "maya", peer)).err(),
                Some(INVALID)
            );
        }
        let decode = |body| {
            decode_direct(
                &rmp_serde::to_vec(&json!([1, 1, null, body])).unwrap(),
                "eli",
                "maya",
            )
        };
        assert!(decode(opened()).is_ok());
        for (key, value) in [
            ("visibility", json!(1)),
            ("membersType", json!(1)),
            ("topicType", json!(2)),
            ("name", json!("eli,sam")),
            ("name", json!("eli,maya,sam")),
        ] {
            let mut body = opened();
            body["uiConv"][key] = value;
            assert!(decode(body).is_err());
        }
        let mut body = opened();
        body["identifyFailures"] = json!([{"user":"eli"}]);
        assert!(decode(body).is_err());
    }
}
