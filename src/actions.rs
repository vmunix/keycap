//! Operations on a specific, already published message in one conversation.
#[derive(Debug)]
pub enum Action {
    Reply(u32, String, crate::chat::OutboxId),
    React(u32, String),
    Edit(u32, String),
    Delete(u32),
}

/// The attachment holding a custom emoji. It usually lives in another
/// conversation, and Keybase never changes it in place.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct EmojiImage {
    pub chat: String,
    pub message: u32,
}

#[derive(Clone, Debug, PartialEq)]
pub enum EmojiSource {
    Image(EmojiImage),
    /// A team's own name for a stock emoji, as its shortcode.
    Stock(String),
}

#[derive(Clone, Debug, PartialEq)]
pub struct CustomEmoji {
    // Without colons.
    pub alias: String,
    pub source: EmojiSource,
}

#[derive(Default, Clone, Debug, PartialEq)]
pub struct Meta {
    pub outbox: Option<crate::chat::OutboxId>,
    pub mentions: Vec<Vec<u8>>,
    pub channel_mention: bool,
    pub reply_uid: Option<Vec<u8>>,
    pub bot: bool,
    pub text: bool,
    pub attachment: bool,
    pub edited: bool,
    pub reply_to: Option<u32>,
    pub quote: Option<String>,
    pub reactions: Vec<(String, Vec<String>)>,
    /// Custom emoji used by the text and its reactions.
    pub emojis: Vec<CustomEmoji>,
}

impl Meta {
    /// Look up a name without colons. Like Keybase, prefer the first of any
    /// conflicting sources, so later reactions can't replace an emoji.
    pub fn emoji(&self, alias: &str) -> Option<&EmojiSource> {
        self.emojis
            .iter()
            .find(|e| e.alias == alias)
            .map(|e| &e.source)
    }
}

pub fn excerpt(author: &str, body: &str) -> String {
    format!("{author}  {}", excerpt_body(body))
}

fn excerpt_body(body: &str) -> String {
    let line: String = body.chars().take(100).collect();
    line.split_whitespace().collect::<Vec<_>>().join(" ")
}

// Keep a bounded, memory-only preview for the wrapped hover text.
pub fn attention_preview(body: &str) -> String {
    preview_text(body, 480)
}

pub fn preview_text(body: &str, limit: usize) -> String {
    let mut chars = body.chars();
    let line: String = chars.by_ref().take(limit).collect();
    let mut text = line.split_whitespace().collect::<Vec<_>>().join(" ");
    if chars.next().is_some() {
        text.push('…');
    }
    text
}
