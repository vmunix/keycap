//! Operations on a specific, already published message in one conversation.
#[derive(Debug)]
pub enum Action {
    Reply(u32, String, crate::chat::OutboxId),
    React(u32, String),
    Edit(u32, String),
    Delete(u32),
}

#[derive(Default, Clone, Debug, PartialEq)]
pub struct Meta {
    pub outbox: Option<crate::chat::OutboxId>,
    pub mentions: Vec<Vec<u8>>,
    pub reply_uid: Option<Vec<u8>>,
    pub bot: bool,
    pub text: bool,
    pub attachment: bool,
    pub edited: bool,
    pub reply_to: Option<u32>,
    pub quote: Option<String>,
    pub reactions: Vec<(String, Vec<String>)>,
}

pub fn excerpt(author: &str, body: &str) -> String {
    format!("{author}  {}", excerpt_body(body))
}

pub fn excerpt_body(body: &str) -> String {
    let line: String = body.chars().take(100).collect();
    line.split_whitespace().collect::<Vec<_>>().join(" ")
}
