//! Preferences, window placement, reading position and attention references.
//! Messages and drafts stay in memory.
use serde::{Deserialize, Serialize};
use std::{
    fs, io,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
};

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Default)]
pub enum Appearance {
    #[default]
    System,
    Light,
    Dark,
}

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Default)]
pub enum Grouping {
    #[default]
    ChannelsFirst,
    DmsFirst,
    Combined,
}

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Default)]
pub enum ChatOrder {
    #[default]
    Recent,
    Alphabetical,
    Unread,
}

#[derive(Serialize, Deserialize, Clone, Default, PartialEq, Eq)]
#[serde(default)]
pub struct ChannelSettings {
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub repository: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub github: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub linear: Option<bool>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub compact_bots: bool,
}

impl ChannelSettings {
    pub fn is_empty(&self) -> bool {
        self.repository.is_empty()
            && self.github.is_none()
            && self.linear.is_none()
            && !self.compact_bots
    }
}

#[derive(Serialize, Deserialize, Clone, Default)]
pub struct Section {
    pub name: String,
    pub chats: std::collections::BTreeSet<String>,
    pub collapsed: bool,
}

fn null_channel_share<'de, D: serde::Deserializer<'de>>(d: D) -> Result<f32, D::Error> {
    Ok(Option::<f32>::deserialize(d)?.unwrap_or(0.5))
}

fn null_pins_share<'de, D: serde::Deserializer<'de>>(d: D) -> Result<f32, D::Error> {
    Ok(Option::<f32>::deserialize(d)?.unwrap_or(0.25))
}

fn null_sidebar_width<'de, D: serde::Deserializer<'de>>(d: D) -> Result<f32, D::Error> {
    Ok(Option::<f32>::deserialize(d)?.unwrap_or(16.5))
}

#[derive(Serialize, Deserialize, Clone)]
#[serde(default)]
pub struct Settings {
    #[serde(skip)]
    pub read_only: bool,
    pub grouping: Grouping,
    #[serde(deserialize_with = "null_channel_share")]
    pub channel_share: f32,
    #[serde(deserialize_with = "null_pins_share")]
    pub pins_share: f32,
    #[serde(deserialize_with = "null_sidebar_width")]
    pub sidebar_width_rem: f32,
    pub order: ChatOrder,
    pub sections: Vec<Section>,
    pub bots: std::collections::BTreeSet<String>,
    pub quiet: std::collections::BTreeSet<String>,
    pub feeds_collapsed: bool,
    pub pins: Vec<String>,
    pub code_blocks: bool,
    pub syntax: bool,
    pub diffs: bool,
    pub links: bool,
    pub repository: String,
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub channels: std::collections::BTreeMap<String, ChannelSettings>,
    pub avatars: std::collections::BTreeSet<String>,
    pub images: bool,
    pub autoplay: bool,
    pub previews: bool,
    pub github: bool,
    pub github_cli: bool,
    pub linear: bool,
    pub hosts: Vec<String>,
    pub notifications: bool,
    pub notify_needs_me_only: bool,
    pub mark_read: bool,
    pub appearance: Appearance,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub light_theme: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub dark_theme: String,
    pub compact: bool,
    pub keybind_bar: bool,
    pub font_size: u8,
    pub enter_sends: bool,
    pub font_family: String,
    pub ui_scale: u16,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            read_only: false,
            grouping: Grouping::default(),
            channel_share: 0.5,
            pins_share: 0.25,
            sidebar_width_rem: 16.5,
            order: ChatOrder::default(),
            sections: Vec::new(),
            bots: Default::default(),
            quiet: Default::default(),
            feeds_collapsed: true,
            pins: Vec::new(),
            code_blocks: true,
            syntax: true,
            diffs: true,
            links: true,
            repository: String::new(),
            channels: Default::default(),
            avatars: Default::default(),
            images: true,
            autoplay: false,
            previews: false,
            github: false,
            github_cli: false,
            linear: false,
            hosts: Vec::new(),
            notifications: false,
            notify_needs_me_only: false,
            mark_read: true,
            appearance: Appearance::System,
            light_theme: String::new(),
            dark_theme: String::new(),
            compact: false,
            keybind_bar: true,
            font_size: 14,
            enter_sends: true,
            font_family: String::new(),
            ui_scale: 100,
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Copy)]
pub struct Position {
    pub message: u32,
    pub offset: f32,
}

#[derive(Serialize, Deserialize, Default)]
pub struct Session {
    pub chat: Option<String>,
    pub position: Option<Position>,
}

fn directory() -> Option<PathBuf> {
    if let Some(path) = std::env::var_os("KEYCAP_CONFIG_DIR").filter(|s| !s.is_empty()) {
        return Some(path.into());
    }
    #[cfg(target_os = "macos")]
    let dir = std::env::home_dir()?.join("Library/Application Support/Keycap");
    #[cfg(not(target_os = "macos"))]
    let dir = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| std::env::home_dir().map(|h| h.join(".config")))?
        .join("keycap");
    Some(dir)
}

pub fn themes_directory() -> Option<PathBuf> {
    directory().map(|d| d.join("themes"))
}

fn state_directory() -> Option<PathBuf> {
    if let Some(path) = std::env::var_os("KEYCAP_CONFIG_DIR").filter(|s| !s.is_empty()) {
        return Some(path.into());
    }
    #[cfg(target_os = "macos")]
    let dir = std::env::home_dir()?.join("Library/Application Support/Keycap");
    #[cfg(not(target_os = "macos"))]
    let dir = std::env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| std::env::home_dir().map(|h| h.join(".local/state")))?
        .join("keycap");
    Some(dir)
}

fn save_bytes(dir: &Path, name: &str, bytes: &[u8]) -> io::Result<()> {
    use io::Write;
    fs::create_dir_all(dir)?;
    let mut file = tempfile::Builder::new()
        .prefix(&format!(".{name}."))
        .permissions(fs::Permissions::from_mode(0o600))
        .tempfile_in(dir)?;
    file.write_all(bytes)?;
    file.persist(dir.join(name)).map_err(|e| e.error)?;
    Ok(())
}

fn load_from<T: serde::de::DeserializeOwned + Default>(dir: &Path, name: &str) -> io::Result<T> {
    match fs::read(dir.join(name)) {
        Ok(bytes) => Ok(serde_json::from_slice(&bytes)?),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(T::default()),
        Err(e) => Err(e),
    }
}

fn load_state_from<T: serde::de::DeserializeOwned + Default>(
    state_dir: &Path,
    legacy_dir: Option<&Path>,
    name: &str,
) -> io::Result<T> {
    match fs::read(state_dir.join(name)) {
        Ok(bytes) => return Ok(serde_json::from_slice(&bytes)?),
        Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
        Err(_) => {}
    }
    if let Some(legacy) = legacy_dir
        && legacy != state_dir
    {
        match fs::read(legacy.join(name)) {
            Ok(bytes) => {
                let value: T = serde_json::from_slice(&bytes)?;
                if save_bytes(state_dir, name, &bytes).is_ok() {
                    let _ = fs::remove_file(legacy.join(name));
                }
                return Ok(value);
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
    }
    Ok(T::default())
}

pub(crate) fn load_state<T: serde::de::DeserializeOwned + Default>(name: &str) -> io::Result<T> {
    let dir = state_directory().ok_or_else(|| io::Error::other("Missing state directory"))?;
    let legacy = directory();
    load_state_from(&dir, legacy.as_deref(), name)
}

fn save_to<T: Serialize>(dir: &Path, name: &str, data: &T) -> io::Result<()> {
    save_bytes(dir, name, &serde_json::to_vec_pretty(data)?)
}

pub(crate) fn save_state<T: Serialize>(name: &str, data: &T) -> io::Result<()> {
    let dir = state_directory().ok_or_else(|| io::Error::other("Missing state directory"))?;
    save_to(&dir, name, data)
}

pub const SAVE_ERROR: &str = "Could not save settings";

impl Settings {
    pub fn repository_for(&self, chat_id: &str) -> &str {
        self.channels
            .get(chat_id)
            .map(|c| c.repository.as_str())
            .filter(|r| !r.is_empty())
            .unwrap_or(&self.repository)
    }

    pub fn github_for(&self, chat_id: Option<&str>) -> bool {
        chat_id
            .and_then(|id| self.channels.get(id))
            .and_then(|c| c.github)
            .unwrap_or(self.github)
    }

    pub fn linear_for(&self, chat_id: Option<&str>) -> bool {
        chat_id
            .and_then(|id| self.channels.get(id))
            .and_then(|c| c.linear)
            .unwrap_or(self.linear)
    }

    pub fn update_channel(&mut self, chat_id: &str, update: impl FnOnce(&mut ChannelSettings)) {
        let mut entry = self.channels.remove(chat_id).unwrap_or_default();
        update(&mut entry);
        if !entry.is_empty() {
            self.channels.insert(chat_id.to_owned(), entry);
        }
    }

    fn load_from_dir(dir: &Path) -> Self {
        // Don't overwrite unreadable preferences on the next star click.
        let mut settings = load_from(dir, "settings.json").unwrap_or_else(|_| Self {
            read_only: true,
            ..Self::default()
        });
        settings.font_size = settings.font_size.clamp(12, 22);
        settings.ui_scale = settings.ui_scale.clamp(80, 120);
        if !settings.channel_share.is_finite() {
            settings.channel_share = Self::default().channel_share;
        }
        if !settings.pins_share.is_finite() {
            settings.pins_share = Self::default().pins_share;
        }
        if !settings.sidebar_width_rem.is_finite() {
            settings.sidebar_width_rem = Self::default().sidebar_width_rem;
        }
        settings
    }

    pub fn load() -> Self {
        match directory() {
            Some(dir) => Self::load_from_dir(&dir),
            None => Self {
                read_only: true,
                ..Self::default()
            },
        }
    }

    fn save_to_dir(&self, dir: &Path) -> Result<(), &'static str> {
        if self.read_only {
            return Err(SAVE_ERROR);
        }
        save_to(dir, "settings.json", self).map_err(|_| SAVE_ERROR)
    }

    pub fn save(&self) -> Result<(), &'static str> {
        let dir = directory().ok_or(SAVE_ERROR)?;
        self.save_to_dir(&dir)
    }
}

impl Session {
    fn sanitize(mut self) -> Self {
        if let Some(pos) = &mut self.position
            && !pos.offset.is_finite()
        {
            pos.offset = 0.;
        }
        self
    }

    #[cfg(test)]
    fn load_from_dir(dir: &Path) -> Self {
        load_from::<Self>(dir, "session.json")
            .unwrap_or_default()
            .sanitize()
    }

    pub fn load() -> Self {
        load_state::<Self>("session.json")
            .unwrap_or_default()
            .sanitize()
    }
    pub fn save(&self) {
        if save_state("session.json", self).is_err() {
            eprintln!("Could not save reading position");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn upgrades_keep_network_previews_opt_in() {
        let s: Settings = serde_json::from_str(r#"{"compact":true}"#).unwrap();
        assert!(s.images && s.compact && s.syntax);
        assert!(s.enter_sends && s.font_family.is_empty());
        assert_eq!((s.ui_scale, s.font_size), (100, 14));
        assert!(!s.github_cli);
        assert!(!s.autoplay && !s.github && !s.previews && !s.linear && !s.notifications);
        assert!(s.hosts.is_empty() && s.avatars.is_empty());
    }

    #[test]
    fn saves_atomically_with_private_permissions_and_protects_corrupt_files() {
        let dir = tempfile::tempdir().unwrap();
        let mut settings = Settings {
            compact: true,
            font_size: 20,
            ui_scale: 110,
            ..Settings::default()
        };
        settings.save_to_dir(dir.path()).unwrap();
        settings.font_size = 16;
        settings.save_to_dir(dir.path()).unwrap();

        let path = dir.path().join("settings.json");
        let mode = fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        let entries: Vec<_> = fs::read_dir(dir.path()).unwrap().collect();
        assert_eq!(entries.len(), 1);

        let restored = Settings::load_from_dir(dir.path());
        assert!(!restored.read_only);
        assert!(restored.compact);
        assert_eq!((restored.font_size, restored.ui_scale), (16, 110));

        // Null (from legacy NaN serialization) or overflowing floats reset to defaults.
        for bad in [
            &br#"{"channel_share":null,"sidebar_width_rem":null}"#[..],
            &br#"{"channel_share":1e40,"sidebar_width_rem":1e40}"#[..],
        ] {
            fs::write(&path, bad).unwrap();
            let sanitized = Settings::load_from_dir(dir.path());
            assert!(!sanitized.read_only);
            assert_eq!(sanitized.channel_share, Settings::default().channel_share);
            assert_eq!(
                sanitized.sidebar_width_rem,
                Settings::default().sidebar_width_rem
            );
        }

        // Corrupt JSON switches to read-only and refuses to overwrite the file.
        fs::write(&path, b"{not valid json").unwrap();
        let damaged = Settings::load_from_dir(dir.path());
        assert!(damaged.read_only);
        assert_eq!(damaged.save_to_dir(dir.path()), Err(SAVE_ERROR));
        assert_eq!(fs::read(&path).unwrap(), b"{not valid json");
    }

    #[test]
    fn session_round_trips_and_defaults_when_missing() {
        let dir = tempfile::tempdir().unwrap();
        let empty = Session::load_from_dir(dir.path());
        assert!(empty.chat.is_none() && empty.position.is_none());

        let saved = Session {
            chat: Some("dead".into()),
            position: Some(Position {
                message: 42,
                offset: -12.5,
            }),
        };
        save_to(dir.path(), "session.json", &saved).unwrap();
        let loaded = Session::load_from_dir(dir.path());
        assert_eq!(loaded.chat.as_deref(), Some("dead"));
        let pos = loaded.position.unwrap();
        assert_eq!((pos.message, pos.offset), (42, -12.5));

        fs::write(
            dir.path().join("session.json"),
            br#"{"chat":"dead","position":{"message":42,"offset":1e40}}"#,
        )
        .unwrap();
        let sanitized = Session::load_from_dir(dir.path());
        assert_eq!(sanitized.position.unwrap().offset, 0.);
    }

    #[test]
    fn state_load_migrates_from_legacy_config_dir_without_losing_corrupt_files() {
        let legacy = tempfile::tempdir().unwrap();
        let state_parent = tempfile::tempdir().unwrap();
        let state = state_parent.path().join("nested/keycap");
        let saved = Session {
            chat: Some("abc".into()),
            position: Some(Position {
                message: 7,
                offset: 1.5,
            }),
        };
        save_to(legacy.path(), "session.json", &saved).unwrap();
        let loaded: Session = load_state_from(&state, Some(legacy.path()), "session.json").unwrap();
        assert_eq!(loaded.chat.as_deref(), Some("abc"));
        assert!(state.join("session.json").exists());
        assert!(!legacy.path().join("session.json").exists());

        // State dir takes precedence when both exist.
        let newer = Session {
            chat: Some("newer".into()),
            position: None,
        };
        save_to(&state, "session.json", &newer).unwrap();
        save_to(legacy.path(), "session.json", &saved).unwrap();
        let loaded: Session = load_state_from(&state, Some(legacy.path()), "session.json").unwrap();
        assert_eq!(loaded.chat.as_deref(), Some("newer"));

        // Corrupt legacy file returns Err and stays untouched.
        fs::write(legacy.path().join("attention-1.json"), b"{bad").unwrap();
        assert!(
            load_state_from::<Session>(&state, Some(legacy.path()), "attention-1.json").is_err()
        );
        assert_eq!(
            fs::read(legacy.path().join("attention-1.json")).unwrap(),
            b"{bad"
        );
    }
}
