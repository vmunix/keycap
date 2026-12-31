//! Chat data has no dependency on GPUI or the Keybase wire format.

pub const PAGE_SIZE: usize = 40;

#[derive(Clone)]
pub struct HistoryQuery {
    pub next: Option<Vec<u8>>,
    pub count: usize,
    pub goal: Option<Goal>,
}

impl Default for HistoryQuery {
    fn default() -> Self {
        Self {
            next: None,
            count: PAGE_SIZE,
            goal: None,
        }
    }
}

#[derive(Clone)]
pub enum Goal {
    Through(u32),
    Find(String),
}

impl Goal {
    pub fn reached(&self, message: &Message) -> bool {
        match self {
            Self::Through(id) => message.id <= *id,
            Self::Find(q) => {
                message.body.to_lowercase().contains(q) || message.author.to_lowercase().contains(q)
            }
        }
    }
}

pub const MAX_UPLOADS: usize = 5;

/// Presentation hint shared by the individual messages in one send.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Gallery {
    pub batch: u128,
    pub index: u8,
    pub count: u8,
}

impl Gallery {
    pub fn new(count: usize) -> Option<Self> {
        (2..=MAX_UPLOADS).contains(&count).then(|| Self {
            batch: std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos(),
            index: 0,
            count: count as u8,
        })
    }
}

// Keybase carries this eight-byte identifier in the message header.
pub type OutboxId = [u8; 8];

pub enum Request {
    Inbox,
    Thread(String, HistoryQuery),
    Send {
        outbox: OutboxId,
        id: String,
        body: String,
    },
    Upload {
        id: String,
        path: std::path::PathBuf,
        title: String,
        group: Option<Gallery>,
    },
    Action {
        id: String,
        action: crate::actions::Action,
    },
}

pub enum Page {
    Inbox(Vec<Conversation>, bool),
    Thread(ThreadPage),
    Sent(u32),
}

pub struct ThreadPage {
    // Includes events that don't render as message rows.
    pub newest: u32,
    pub messages: Vec<Message>,
    pub next: Option<Vec<u8>>,
    pub offline: bool,
    pub events: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChatKind {
    Channel,
    Direct,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Participant {
    pub username: String,
    pub full_name: Option<String>,
}

pub struct Conversation {
    pub private_chat: bool,
    pub kind: ChatKind,
    pub activity: i64,
    pub read: u32,
    pub latest: u32,
    pub muted: bool,
    pub id: String,
    pub name: String,
    pub topic: String,
    pub headline: String,
    pub participants: Vec<Participant>,
    pub messages: Vec<Message>,
}

impl Conversation {
    pub fn is_dm_between(&self, me: &str, peer: &str) -> bool {
        self.private_chat
            && self.kind == ChatKind::Direct
            && !me.eq_ignore_ascii_case(peer)
            && self.name.split_once(',').is_some_and(|(a, b)| {
                a.eq_ignore_ascii_case(me) && b.eq_ignore_ascii_case(peer)
                    || b.eq_ignore_ascii_case(me) && a.eq_ignore_ascii_case(peer)
            })
    }

    pub fn display_name(&self, username: Option<&str>) -> String {
        let (ChatKind::Direct, Some(me)) = (self.kind, username) else {
            return self.name.clone();
        };
        let others: Vec<_> = self
            .name
            .split(',')
            .map(str::trim)
            .filter(|name| !name.eq_ignore_ascii_case(me))
            .collect();
        if others.is_empty() {
            "Notes to Self".into()
        } else {
            others.join(", ")
        }
    }
}

#[derive(Default)]
pub struct Message {
    pub id: u32,
    pub author: String,
    pub time: String,
    pub day: String,
    pub timestamp: i64,
    pub body: String,
    pub meta: crate::actions::Meta,
    pub attachment: Option<crate::media::Attachment>,
}

impl Message {
    pub fn can_react(&self) -> bool {
        self.id != 0 && (self.meta.text || self.meta.attachment)
    }

    pub fn grouped_with(&self, previous: &Self) -> bool {
        self.day == previous.day
            && self.author == previous.author
            && self.meta.quote.is_none()
            && (0..300_000).contains(&self.timestamp.saturating_sub(previous.timestamp))
    }
}

pub const UNCONFIRMED: &str = "Delivery unconfirmed. Check the chat before sending again.";

pub enum Change {
    Resync,
    Synced,
    Inbox,
    Read(String, u32),
    Thread(String),
    Posted(String),
    Reactions(String, Vec<String>),
}

impl Change {
    pub fn affects(&self, id: &str) -> bool {
        match self {
            Self::Resync | Self::Synced => true,
            Self::Inbox | Self::Read(..) => false,
            Self::Thread(thread) | Self::Posted(thread) | Self::Reactions(thread, _) => {
                thread == id
            }
        }
    }
}
