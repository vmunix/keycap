//! Inline media and optional link cards.
pub(crate) mod avatar;
mod cache;
pub(crate) mod emoji;
pub use cache::{CacheKey, Media};
mod image;
mod preview;
pub(crate) use preview::Preview;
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

const EXTENSIONLESS_UPLOADS: &[&str] = &[
    "dockerfile",
    "makefile",
    "justfile",
    "containerfile",
    "procfile",
    "brewfile",
    "gemfile",
    "rakefile",
    "vagrantfile",
    "license",
    "readme",
];

pub(crate) fn validate_upload(path: &std::path::Path) -> Result<(), &'static str> {
    if !path.is_absolute() || path.to_str().is_none() {
        return Err("Choose a local file with a UTF-8 path");
    }
    let ext = path
        .extension()
        .and_then(|ext| ext.to_str())
        .map(str::to_ascii_lowercase);
    let allowed = match ext.as_deref() {
        Some(ext) => matches!(
            ext,
            "png"
                | "jpg"
                | "jpeg"
                | "webp"
                | "gif"
                | "mp4"
                | "webm"
                | "mov"
                | "txt"
                | "md"
                | "log"
                | "diff"
                | "patch"
                | "json"
                | "yaml"
                | "yml"
                | "toml"
                | "csv"
                | "xml"
                | "html"
                | "css"
                | "js"
                | "ts"
                | "tsx"
                | "rs"
                | "go"
                | "py"
                | "sh"
                | "sql"
                | "pdf"
                | "docx"
                | "xlsx"
                | "pptx"
                | "zip"
                | "tar"
                | "gz"
                | "tgz"
        ),
        None => path
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|name| {
                EXTENSIONLESS_UPLOADS.contains(&name.to_ascii_lowercase().as_str())
            }),
    };
    if !allowed {
        return Err("Unsupported file type");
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
        image::decode_image(&bytes, false, (144, 144))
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
    pub fn size(&self) -> i64 {
        self.object.size
    }

    pub fn gallery_image(&self) -> bool {
        self.is_image() && self.file().is_some()
    }

    pub fn is_document(&self) -> bool {
        self.file().is_none() && !self.object.filename.is_empty()
    }

    pub fn raw_filename(&self) -> Option<&str> {
        let name = self.object.filename.trim();
        (!name.is_empty()).then_some(name)
    }

    /// Return a single-component filename safe for save prompts and temp files.
    pub fn safe_filename(&self) -> String {
        sanitize_filename(&self.object.filename, "attachment")
    }

    /// Only allow 1-click external opening for non-executable document and
    /// media formats; scripts, bundles, and archives stay Save-only.
    pub fn can_open_externally(&self) -> bool {
        let safe = self.safe_filename();
        let ext = std::path::Path::new(&safe)
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or_default()
            .to_ascii_lowercase();
        matches!(
            ext.as_str(),
            "txt"
                | "md"
                | "log"
                | "diff"
                | "patch"
                | "json"
                | "yaml"
                | "yml"
                | "toml"
                | "csv"
                | "pdf"
                | "png"
                | "jpg"
                | "jpeg"
                | "webp"
                | "gif"
        )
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

    pub fn auto(&self, chat: Option<&str>, settings: &Settings) -> bool {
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
            Target::Link(card) => auto_link(card, chat, settings),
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

fn auto_link(card: &preview::Preview, chat: Option<&str>, settings: &Settings) -> bool {
    use preview::Preview;
    match card {
        Preview::GitHub(_) => settings.github_for(chat),
        Preview::Linear { .. } => settings.linear_for(chat),
        Preview::Page(_) => {
            settings.previews || settings.hosts.iter().any(|host| host == card.host())
        }
    }
}

fn auto_link_anywhere(card: &preview::Preview, settings: &Settings) -> bool {
    use preview::Preview;
    match card {
        Preview::GitHub(_) => {
            settings.github || settings.channels.values().any(|c| c.github == Some(true))
        }
        Preview::Linear { .. } => {
            settings.linear || settings.channels.values().any(|c| c.linear == Some(true))
        }
        Preview::Page(_) => {
            settings.previews || settings.hosts.iter().any(|host| host == card.host())
        }
    }
}

pub(crate) fn sanitize_filename(raw: &str, fallback: &str) -> String {
    let base = std::path::Path::new(raw)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or_default();
    let cleaned: String = base
        .chars()
        .filter(|&c| !c.is_control() && !matches!(c, '/' | '\\' | '\0'))
        .collect();
    let trimmed = cleaned.trim_start_matches('.');
    if trimmed.is_empty() {
        fallback.to_owned()
    } else {
        trimmed.to_owned()
    }
}

pub(crate) fn format_bytes(bytes: i64) -> String {
    if bytes < 0 {
        return String::new();
    }
    let bytes = bytes as u64;
    if bytes < 1024 {
        format!("{bytes} B")
    } else if bytes < 1024 * 1024 {
        format!("{:.1} KiB", bytes as f64 / 1024.)
    } else {
        format!("{:.1} MiB", bytes as f64 / (1024. * 1024.))
    }
}

pub async fn original(
    path: PathBuf,
    chat: String,
    message: u32,
) -> Result<(Arc<RenderImage>, Arc<Vec<u8>>), &'static str> {
    let data = rpc::media::download(&path, &chat, message, false).await?;
    on_interactive_thread(move || {
        let decoded = image::original(&data)?;
        Ok((decoded, Arc::new(data)))
    })
    .await
}

pub async fn preview_image(
    path: PathBuf,
    chat: String,
    message: u32,
) -> Result<Arc<RenderImage>, &'static str> {
    let data = rpc::media::download(&path, &chat, message, true).await?;
    on_interactive_thread(move || image::decode(data, false)).await
}

#[cfg(target_os = "macos")]
pub(crate) fn encode_clipboard_png(data: &[u8]) -> Result<Vec<u8>, &'static str> {
    image::encode_png(data)
}

pub async fn download_file(
    path: PathBuf,
    chat: String,
    message: u32,
) -> Result<Vec<u8>, &'static str> {
    rpc::media::download(&path, &chat, message, false).await
}

#[cfg(target_os = "macos")]
fn quarantine_file(path: &std::path::Path) -> std::io::Result<()> {
    use std::ffi::{CString, c_char, c_int, c_void};
    use std::os::unix::ffi::OsStrExt;

    unsafe extern "C" {
        fn setxattr(
            path: *const c_char,
            name: *const c_char,
            value: *const c_void,
            size: usize,
            position: u32,
            options: c_int,
        ) -> c_int;
    }

    let c_path = CString::new(path.as_os_str().as_bytes())
        .map_err(|_| std::io::Error::new(std::io::ErrorKind::InvalidInput, "invalid path"))?;
    let name = c"com.apple.quarantine";
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let value = format!("0081;{secs:08x};Keycap;");
    // SAFETY: c_path and name are NUL-terminated; value points to value.len() readable bytes.
    let rc = unsafe {
        setxattr(
            c_path.as_ptr(),
            name.as_ptr(),
            value.as_ptr().cast(),
            value.len(),
            0,
            0,
        )
    };
    if rc == 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error())
    }
}

/// Atomically write untrusted attachment bytes to a user-chosen destination,
/// applying macOS Gatekeeper quarantine before persisting so saved files
/// cannot bypass first-open checks or leave partial files on failure.
pub(crate) fn write_quarantined_atomic(
    dest: &std::path::Path,
    bytes: &[u8],
) -> std::io::Result<()> {
    use std::io::Write;
    let parent = dest.parent().ok_or_else(|| {
        std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "destination has no parent",
        )
    })?;
    let mut tmp = tempfile::NamedTempFile::new_in(parent)?;
    tmp.write_all(bytes)?;
    tmp.flush()?;
    #[cfg(target_os = "macos")]
    if let Err(err) = quarantine_file(tmp.path()) {
        // Only tolerate filesystems that do not support extended attributes (ENOTSUP = 45).
        if err.raw_os_error() != Some(45) {
            return Err(err);
        }
    }
    tmp.persist(dest).map_err(|e| e.error)?;
    Ok(())
}

/// Write untrusted attachment bytes to a private (0600) new temp file for
/// 1-click Open, requiring macOS Gatekeeper quarantine before returning.
pub(crate) fn write_quarantined_private(
    dest: &std::path::Path,
    bytes: &[u8],
) -> std::io::Result<()> {
    use std::{io::Write, os::unix::fs::OpenOptionsExt};
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(dest)?;
    if let Err(err) = file.write_all(bytes) {
        let _ = std::fs::remove_file(dest);
        return Err(err);
    }
    drop(file);
    #[cfg(target_os = "macos")]
    if let Err(err) = quarantine_file(dest) {
        let _ = std::fs::remove_file(dest);
        return Err(err);
    }
    Ok(())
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
        assert!(cards.iter().all(|item| !item.auto(None, &settings)));
        settings.github_cli = true;
        assert!(cards.iter().all(|item| !item.auto(None, &settings)));
        settings.previews = true;
        assert!(cards[0].auto(None, &settings));
        assert!(!cards[1].auto(None, &settings));
        assert!(!cards[2].auto(None, &settings));
        settings.previews = false;
        settings.hosts.push("example.org".into());
        assert!(cards[0].auto(None, &settings));
        assert!(!cards[1].auto(None, &settings));
        settings
            .hosts
            .extend(["api.github.com".into(), "api.linear.app".into()]);
        assert!(!cards[1].auto(None, &settings));
        assert!(!cards[2].auto(None, &settings));
        settings.github = true;
        assert!(cards[1].auto(None, &settings));
        assert!(!cards[2].auto(None, &settings));
        settings.linear = true;
        assert!(cards[2].auto(None, &settings));
        // Per-channel overrides take precedence over global defaults.
        settings.update_channel("api", |c| {
            c.github = Some(false);
            c.linear = Some(false);
        });
        assert!(!cards[1].auto(Some("api"), &settings));
        assert!(!cards[2].auto(Some("api"), &settings));
        assert!(cards[1].auto(Some("other"), &settings));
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
            assert!(item.auto(None, &settings));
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
        assert!(!png.auto(None, &settings) && !png.motion());
        assert!(gif.auto(None, &settings) && gif.motion());
        assert!(!video.auto(None, &settings));
        settings.autoplay = true;
        assert!(video.auto(None, &settings));
        settings.images = false;
        assert!(
            !png.auto(None, &settings)
                && !gif.auto(None, &settings)
                && !video.auto(None, &settings)
        );
    }

    #[test]
    fn document_attachments_validate_sanitize_and_gate_external_open() {
        let dir = tempfile::tempdir().unwrap();
        for name in [
            "trace.log",
            "fix.diff",
            "change.patch",
            "data.json",
            "spec.pdf",
            "logs.zip",
            "Dockerfile",
            "Makefile",
            "design.docx",
            "metrics.xlsx",
            "slides.pptx",
        ] {
            let path = dir.path().join(name);
            std::fs::write(&path, b"payload").unwrap();
            assert!(validate_upload(&path).is_ok(), "{name}");
        }
        let bad = dir.path().join("installer.dmg");
        std::fs::write(&bad, b"payload").unwrap();
        assert!(validate_upload(&bad).is_err());
        let bad_extless = dir.path().join("binary_blob");
        std::fs::write(&bad_extless, b"payload").unwrap();
        assert!(validate_upload(&bad_extless).is_err());

        assert_eq!(
            sanitize_filename("../../.secret.log", "attachment"),
            "secret.log"
        );
        assert_eq!(sanitize_filename("..", "attachment"), "attachment");
        assert_eq!(sanitize_filename("..pdf", "attachment"), "pdf");
        assert_eq!(sanitize_filename("-flag.log", "attachment"), "-flag.log");
        assert_eq!(sanitize_filename("a\\b\x07c.txt", "attachment"), "abc.txt");
        assert_eq!(format_bytes(512), "512 B");
        assert_eq!(format_bytes(2048), "2.0 KiB");
        assert_eq!(format_bytes(2 * 1024 * 1024), "2.0 MiB");

        let make = |filename: &str, mime: &str| -> Attachment {
            serde_json::from_value(serde_json::json!({
                "object":{"filename":filename,"mimeType":mime,"size":100}
            }))
            .unwrap()
        };
        assert!(make("trace.log", "text/plain").is_document());
        assert!(make("trace.log", "text/plain").can_open_externally());
        assert!(make("archive.zip", "application/zip").is_document());
        assert!(!make("archive.zip", "application/zip").can_open_externally());
        assert!(!make("run.sh", "text/x-shellscript").can_open_externally());
        assert!(!make("Dockerfile", "text/plain").can_open_externally());
        assert!(
            !make(
                "design.docx",
                "application/vnd.openxmlformats-officedocument.wordprocessingml.document"
            )
            .can_open_externally()
        );
        // Leading-dot filenames become extensionless after sanitization and stay Save-only.
        assert!(!make("..pdf", "application/pdf").can_open_externally());
        assert!(!make("...txt", "text/plain").can_open_externally());
        assert!(!make("photo.png", "image/png").is_document());

        // Atomic save and private open helpers write full bytes (and quarantine on macOS).
        let saved = dir.path().join("saved.txt");
        write_quarantined_atomic(&saved, b"hello").unwrap();
        assert_eq!(std::fs::read(&saved).unwrap(), b"hello");
        let opened = dir.path().join("opened.txt");
        write_quarantined_private(&opened, b"world").unwrap();
        assert_eq!(std::fs::read(&opened).unwrap(), b"world");
        #[cfg(target_os = "macos")]
        {
            for p in [&saved, &opened] {
                let out = std::process::Command::new("/usr/bin/xattr")
                    .args(["-p", "com.apple.quarantine"])
                    .arg(p)
                    .output()
                    .unwrap();
                assert!(out.status.success(), "missing quarantine xattr on {p:?}");
                assert!(
                    String::from_utf8_lossy(&out.stdout).contains(";Keycap;"),
                    "unexpected quarantine value"
                );
            }
        }
    }
}
