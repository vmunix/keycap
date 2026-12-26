//! Inline media and optional link cards.
pub(crate) mod avatar;
mod cache;
pub use cache::{CacheKey, Media};
mod image;
mod preview;
pub(crate) mod video;

use crate::{
    chat::{Gallery, MAX_UPLOADS, Message},
    content, rpc,
    settings::Settings,
};
use gpui_kit::{RenderImage, Task};
use serde::Deserialize;
use std::{path::PathBuf, sync::Arc};

pub(crate) const MAX_BYTES: usize = 24 * 1024 * 1024;

/// Only retain presentation fields, never attachment storage credentials.
#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Attachment {
    object: Asset,
    preview: Option<Asset>,
    previews: Option<Vec<Asset>>,
    #[serde(default, rename = "metadata", deserialize_with = "gallery_metadata")]
    pub group: Option<Gallery>,
}

#[derive(Clone, Debug, PartialEq, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct Asset {
    filename: String,
    title: String,
    mime_type: String,
    size: i64,
}

const GALLERY_TAG: &[u8] = b"keycap:gallery:1:";

impl Gallery {
    pub(crate) fn metadata(self) -> Vec<u8> {
        let mut bytes = GALLERY_TAG.to_vec();
        bytes.extend(self.batch.to_be_bytes());
        bytes.extend([self.index, self.count]);
        bytes
    }
}

// Other clients can send arbitrary metadata. Never depend on it to read a post.
fn gallery_metadata<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<Gallery>, D::Error> {
    let bytes = Option::<serde_bytes::ByteBuf>::deserialize(d)?;
    Ok(bytes.as_deref().and_then(|bytes| {
        let tag = bytes.strip_prefix(GALLERY_TAG)?;
        let [prefix @ .., index, count] = tag else {
            return None;
        };
        if !(2..=MAX_UPLOADS).contains(&usize::from(*count)) || index >= count {
            return None;
        }
        Some(Gallery {
            batch: u128::from_be_bytes(prefix.try_into().ok()?),
            index: *index,
            count: *count,
        })
    }))
}

pub(crate) fn validate_upload(path: &std::path::Path) -> Result<(), &'static str> {
    if !path.is_absolute() || path.to_str().is_none() {
        return Err("Choose a local file with a UTF-8 path");
    }
    let ext = path
        .extension()
        .and_then(|ext| ext.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    if !matches!(
        ext.as_str(),
        "png" | "jpg" | "jpeg" | "webp" | "gif" | "mp4" | "webm" | "mov"
    ) {
        return Err("Choose a PNG, JPEG, WebP, GIF, MP4, MOV or WebM file");
    }
    let info = path
        .metadata()
        .map_err(|_| "Cannot access the selected file")?;
    if !info.is_file() || info.len() == 0 {
        return Err("Choose a non-empty file");
    }
    if info.len() > MAX_BYTES as u64 {
        return Err("Files must be 24 MiB or smaller");
    }
    Ok(())
}

pub(crate) async fn draft_thumbnail(path: PathBuf) -> Result<Arc<RenderImage>, &'static str> {
    on_interactive_thread(move || {
        use std::io::Read;
        let mut bytes = Vec::new();
        std::fs::File::open(path)
            .and_then(|f| f.take(MAX_BYTES as u64 + 1).read_to_end(&mut bytes))
            .map_err(|_| "Cannot open image")?;
        if bytes.len() > MAX_BYTES {
            return Err("Image exceeds the size limit");
        }
        image::decode_image(bytes, false, (144, 144))
    })
    .await
}

impl Attachment {
    pub fn filename(&self) -> &str {
        &self.object.filename
    }
    pub fn title(&self) -> &str {
        self.object.title.trim()
    }

    pub fn gallery_image(&self) -> bool {
        self.is_image() && self.file().is_some()
    }

    pub fn label(&self) -> String {
        if !self.title().is_empty() {
            return self.title().to_owned();
        }
        if self.object.filename.is_empty() {
            return "[Attachment]".into();
        }
        format!("Attachment · {}", self.object.filename)
    }

    pub fn is_image(&self) -> bool {
        self.object.mime_type.starts_with("image/")
    }

    pub fn oversized(&self) -> bool {
        self.object.size > MAX_BYTES as i64
    }

    fn file(&self) -> Option<File> {
        let kind = match self.object.mime_type.as_str() {
            "image/jpeg" | "image/png" | "image/webp" => Kind::Image,
            "image/gif" => Kind::Gif,
            "video/mp4" | "video/quicktime" | "video/webm" => Kind::Video,
            _ => return None,
        };
        // Match AssetFromMessage. Keybase selects the first plural preview
        // before the legacy field and cannot select a later alternative.
        let preview = self
            .previews
            .as_ref()
            .and_then(|items| items.first())
            .or(self.preview.as_ref())
            .is_some_and(|a| {
                a.size <= MAX_BYTES as i64
                    && matches!(
                        a.mime_type.as_str(),
                        "image/jpeg" | "image/png" | "image/webp" | "image/gif"
                    )
            });
        if self.oversized() {
            // A poster can still be displayed, but don't offer playback.
            return preview.then_some(File {
                kind: Kind::Image,
                preview,
            });
        }
        Some(File { kind, preview })
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Kind {
    Image,
    Gif,
    Video,
}
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct File {
    kind: Kind,
    preview: bool,
}

impl File {
    fn use_preview(&self, motion: bool) -> bool {
        self.preview && !motion
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Target {
    File(File),
    Link(preview::Preview),
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Item {
    pub message: u32,
    pub target: Target,
}

impl Item {
    pub fn for_message(msg: &Message, repository: &str) -> Vec<Self> {
        let message = msg.id;
        if let Some(attachment) = &msg.attachment {
            return attachment
                .file()
                .map(|file| Self {
                    message,
                    target: Target::File(file),
                })
                .into_iter()
                .collect();
        }
        let mut items = Vec::new();
        for url in content::prose(&msg.body).flat_map(|text| content::links(text, repository)) {
            if let Some(card) = preview::Preview::from_url(url.url) {
                let item = Self {
                    message,
                    target: Target::Link(card),
                };
                if !items.contains(&item) {
                    items.push(item);
                }
                if items.len() == 3 {
                    break;
                }
            }
        }
        items
    }

    pub fn auto(&self, settings: &Settings) -> bool {
        match &self.target {
            Target::File(file) => {
                settings.images
                    && (file.preview
                        || match file.kind {
                            Kind::Image => false,
                            Kind::Gif => true,
                            Kind::Video => settings.autoplay,
                        })
            }
            Target::Link(card) => auto_link(card, settings),
        }
    }

    pub fn video(&self) -> bool {
        matches!(&self.target, Target::File(f) if f.kind == Kind::Video)
    }

    pub fn motion(&self) -> bool {
        matches!(&self.target, Target::File(f) if f.kind != Kind::Image)
    }

    pub async fn load(
        &self,
        path: PathBuf,
        chat: String,
        motion: bool,
        github_cli: bool,
    ) -> Result<Card, &'static str> {
        match &self.target {
            Target::Link(card) => {
                let card = card.clone();
                on_media_thread(move || card.fetch(github_cli).map(Card::Title)).await
            }
            Target::File(file) => {
                let data =
                    rpc::media::download(&path, &chat, self.message, file.use_preview(motion))
                        .await?;
                let video = motion && file.kind == Kind::Video;
                on_media_thread(move || {
                    if video {
                        image::video_preview(data)
                    } else {
                        image::decode(data, motion).map(Card::Picture)
                    }
                })
                .await
            }
        }
    }
}

fn auto_link(card: &preview::Preview, settings: &Settings) -> bool {
    use preview::Preview;
    match card {
        Preview::GitHub(_) => settings.github,
        Preview::Linear { .. } => settings.linear,
        Preview::Page(_) => {
            settings.previews || settings.hosts.iter().any(|host| host == card.host())
        }
    }
}

pub async fn original(
    path: PathBuf,
    chat: String,
    message: u32,
) -> Result<Arc<RenderImage>, &'static str> {
    let data = rpc::media::download(&path, &chat, message, false).await?;
    on_interactive_thread(move || image::original(data)).await
}

type Job = Box<dyn FnOnce() + Send>;

fn spawn_pool(threads: usize) -> async_channel::Sender<Job> {
    let (tx, rx) = async_channel::bounded::<Job>(threads);
    for _ in 0..threads {
        let rx = rx.clone();
        std::thread::spawn(move || {
            while let Ok(job) = rx.recv_blocking() {
                job();
            }
        });
    }
    tx
}

async fn run_on_pool<T: Send + 'static>(
    pool: &async_channel::Sender<Job>,
    work: impl FnOnce() -> Result<T, &'static str> + Send + 'static,
) -> Result<T, &'static str> {
    let (reply, result) = async_channel::bounded(1);
    pool.send(Box::new(move || {
        if !reply.is_closed() {
            let _ = reply.try_send(work());
        }
    }))
    .await
    .map_err(|_| "Preview unavailable")?;
    result.recv().await.map_err(|_| "Preview unavailable")?
}

// DNS, HTTP and video decoding can block even after the user has switched chats.
// Keep those jobs off the executor shared with the chat socket.
async fn on_media_thread<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, &'static str> + Send + 'static,
) -> Result<T, &'static str> {
    static JOBS: std::sync::LazyLock<async_channel::Sender<Job>> =
        std::sync::LazyLock::new(|| spawn_pool(3));
    run_on_pool(&JOBS, work).await
}

// Keep user-initiated viewer, avatar, and composer staging work separate from
// slow background link previews and ffmpeg transcodes.
pub(crate) async fn on_interactive_thread<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, &'static str> + Send + 'static,
) -> Result<T, &'static str> {
    static INTERACTIVE: std::sync::LazyLock<async_channel::Sender<Job>> =
        std::sync::LazyLock::new(|| spawn_pool(2));
    run_on_pool(&INTERACTIVE, work).await
}

pub enum Card {
    Title(String),
    Picture(Arc<RenderImage>),
    Video(Arc<RenderImage>, Arc<Vec<u8>>),
}

pub enum State {
    Loading { _task: Task<()> },
    Ready(Card),
    Failed(&'static str),
    Stopped,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preview_does_not_block_the_calling_executor() {
        let caller = std::thread::current().id();
        let result = futures_lite::future::block_on(on_media_thread(move || {
            assert_ne!(caller, std::thread::current().id());
            Ok(Card::Title("done".into()))
        }));
        assert!(matches!(result, Ok(Card::Title(t)) if t == "done"));
    }

    #[test]
    fn no_unapproved_fetch_for_web_or_integration_links() {
        let msg=Message{
            body:"```rs\nhttps://in.code.example/\n```\nhttps://example.org/news https://example.org/news https://github.com/a/b/issues/42 https://linear.app/acme/issue/T-7".into(),
            ..Default::default()
        };
        let cards = Item::for_message(&msg, "");
        assert_eq!(cards.len(), 3);
        let mut settings = Settings::default();
        assert!(cards.iter().all(|item| !item.auto(&settings)));
        settings.github_cli = true;
        assert!(cards.iter().all(|item| !item.auto(&settings)));
        settings.previews = true;
        assert!(cards[0].auto(&settings));
        assert!(!cards[1].auto(&settings));
        assert!(!cards[2].auto(&settings));
        settings.previews = false;
        settings.hosts.push("example.org".into());
        assert!(cards[0].auto(&settings));
        assert!(!cards[1].auto(&settings));
        settings
            .hosts
            .extend(["api.github.com".into(), "api.linear.app".into()]);
        assert!(!cards[1].auto(&settings));
        assert!(!cards[2].auto(&settings));
        settings.github = true;
        assert!(cards[1].auto(&settings));
        assert!(!cards[2].auto(&settings));
        settings.linear = true;
        assert!(cards[2].auto(&settings));
    }

    #[test]
    fn oversize_attachments_use_the_same_poster_as_keybase() {
        let image = serde_json::json!({"mimeType":"image/jpeg","size":500});
        let video = serde_json::json!({"mimeType":"video/mp4","size":MAX_BYTES+1});
        let attachment = |previews: serde_json::Value, preview: serde_json::Value| {
            serde_json::from_value::<Attachment>(serde_json::json!({
                "object":video,"previews":previews,"preview":preview
            }))
            .unwrap()
            .file()
        };
        let poster = Some(File {
            kind: Kind::Image,
            preview: true,
        });
        assert_eq!(
            attachment(serde_json::json!([image]), serde_json::Value::Null),
            poster
        );
        assert_eq!(attachment(serde_json::Value::Null, image.clone()), poster);
        assert_eq!(attachment(serde_json::json!([video]), image), None);
    }

    #[test]
    fn prefer_keybase_thumbnails_until_playback() {
        for mime in ["image/png", "image/gif", "video/mp4"] {
            let attachment = serde_json::from_value(serde_json::json!({
                "object":{"mimeType":mime,"size":5000},
                "previews":[{"mimeType":"image/jpeg","size":400}]
            }))
            .unwrap();
            let msg = Message {
                attachment: Some(attachment),
                ..Default::default()
            };
            let item = Item::for_message(&msg, "").remove(0);
            let Target::File(file) = &item.target else {
                unreachable!()
            };
            let mut settings = Settings::default();
            assert!(item.auto(&settings));
            assert!(file.use_preview(item.motion() && settings.autoplay));
            settings.autoplay = true;
            assert_eq!(
                file.use_preview(item.motion() && settings.autoplay),
                mime == "image/png"
            );
        }
    }

    #[test]
    fn automatic_images_and_motion_are_separate_choices() {
        let file = |mime: &str| {
            let attachment = serde_json::from_value(serde_json::json!({
                "object":{"filename":"example","mimeType":mime,"size":42}
            }))
            .unwrap();
            let msg = Message {
                attachment: Some(attachment),
                ..Default::default()
            };
            Item::for_message(&msg, "").remove(0)
        };
        let mut settings = Settings::default();
        let png = file("image/png");
        let gif = file("image/gif");
        let video = file("video/mp4");
        assert!(!png.auto(&settings) && !png.motion());
        assert!(gif.auto(&settings) && gif.motion());
        assert!(!video.auto(&settings));
        settings.autoplay = true;
        assert!(video.auto(&settings));
        settings.images = false;
        assert!(!png.auto(&settings) && !gif.auto(&settings) && !video.auto(&settings));
    }
}
