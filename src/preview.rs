//! Fictional conversations for the offline preview.

use crate::chat::{ChatKind, Conversation, Message, Participant};

fn message(author: &str, time: &str, body: &str) -> Message {
    Message {
        author: author.into(),
        time: time.into(),
        body: body.into(),
        day: "Today".into(),
        ..Default::default()
    }
}

// Start the interactive preview with a reply and a mention to catch up on.
pub fn sample_inbox() -> Vec<Conversation> {
    let mut chats = conversations();
    for chat in &mut chats {
        chat.latest = chat.messages.last().unwrap().id;
        chat.read = match chat.id.as_str() {
            "api" => 1,
            "dm-1" => 0,
            _ => chat.latest,
        };
    }
    chats
}

pub fn conversations() -> Vec<Conversation> {
    let mut chats = vec![
        Conversation {
            private_chat: true,
            read: 100,
            latest: 5,
            muted: false,
            kind: ChatKind::Channel,
            activity: 0,
            id: "api".into(),
            name: "forge #api".into(),
            topic: "Gateway and client libraries".into(),
            headline: "Gateway and client libraries".into(),
            participants: vec![
                Participant {
                    username: "eli".into(),
                    full_name: Some("Eli Vance".into()),
                },
                Participant {
                    username: "maya".into(),
                    full_name: Some("Maya Lin".into()),
                },
                Participant {
                    username: "you".into(),
                    full_name: None,
                },
            ],
            messages: vec![
                message(
                    "maya",
                    "09:12",
                    "Found the missing row in gateway#418. The cursor already points at the first unseen record.",
                ),
                message("eli", "09:15", "So the next page skips it?"),
                message(
                    "maya",
                    "09:16",
                    "```diff\n  fn page(start: usize) -> Range<usize> {\n-     start + 1..start + 101\n+     start..start + 100\n  }\n```",
                ),
                message(
                    "you",
                    "09:18",
                    "Yep. Can we test with 101 records and check the last page has exactly one?",
                ),
                message("maya", "09:24", "Added that to PR #421. It fails on main."),
            ],
        },
        Conversation {
            private_chat: true,
            read: 100,
            latest: 5,
            muted: false,
            kind: ChatKind::Direct,
            activity: 0,
            id: "dm-1".into(),
            name: "maya".into(),
            topic: "Direct message".into(),
            headline: String::new(),
            participants: vec![
                Participant {
                    username: "maya".into(),
                    full_name: Some("Maya Lin".into()),
                },
                Participant {
                    username: "you".into(),
                    full_name: None,
                },
            ],
            messages: vec![
                message("maya", "09:03", "Have a minute to look at the trace?"),
                message("you", "09:05", "Sure. What should I look for?"),
                message(
                    "maya",
                    "09:06",
                    "Compare the two cursors at the page boundary.",
                ),
            ],
        },
        Conversation {
            private_chat: true,
            read: 100,
            latest: 5,
            muted: false,
            kind: ChatKind::Channel,
            activity: 0,
            id: "builds".into(),
            name: "forge #builds".into(),
            topic: "CI and release builds".into(),
            headline: "CI and release builds".into(),
            participants: vec![
                Participant {
                    username: "eli".into(),
                    full_name: Some("Eli Vance".into()),
                },
                Participant {
                    username: "you".into(),
                    full_name: None,
                },
            ],
            messages: vec![
                message("eli", "08:41", "How do I run just the pagination tests?"),
                message(
                    "you",
                    "08:48",
                    "```sh\ncargo test -p gateway pagination\n```",
                ),
                message("eli", "08:52", "Thanks. Linux and macOS both pass."),
            ],
        },
        Conversation {
            private_chat: true,
            read: 100,
            latest: 5,
            muted: false,
            kind: ChatKind::Direct,
            activity: 0,
            id: "dm-2".into(),
            name: "eli".into(),
            topic: "Direct message".into(),
            headline: String::new(),
            participants: vec![
                Participant {
                    username: "eli".into(),
                    full_name: Some("Eli Vance".into()),
                },
                Participant {
                    username: "you".into(),
                    full_name: None,
                },
            ],
            messages: vec![
                message("you", "08:10", "Still up for the ferry ride on Sunday?"),
                message("eli", "08:14", "Yep. Meet at the bike racks at nine?"),
            ],
        },
    ];
    for chat in &mut chats {
        for (i, msg) in chat.messages.iter_mut().enumerate() {
            msg.id = i as u32 + 1;
            msg.meta.text = true;
            if chat.id == "api" && i == 4 {
                msg.meta.reply_uid = Some(vec![1]);
            }
            if chat.id == "dm-1" && i == 0 {
                msg.meta.mentions.push(vec![1]);
            }
            let (h, m) = msg.time.split_once(':').unwrap();
            msg.timestamp = (h.parse::<i64>().unwrap() * 60 + m.parse::<i64>().unwrap()) * 60_000;
        }
        chat.activity = chat.messages.last().unwrap().timestamp;
    }
    chats
}
