//! Preferences, reading position and attention references only. Messages and drafts stay in memory.
use serde::{Deserialize, Serialize};
use std::{fs, io, os::unix::fs::OpenOptionsExt, path::PathBuf};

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

#[derive(Serialize, Deserialize, Clone, Default)]
pub struct Section {
    pub name: String,
    pub chats: std::collections::BTreeSet<String>,
    pub collapsed: bool,
}

#[derive(Serialize, Deserialize, Clone)]
#[serde(default)]
pub struct Settings {
    #[serde(skip)]
    pub read_only: bool,
    pub grouping: Grouping,
    pub channel_share: f32,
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
    pub avatars: std::collections::BTreeSet<String>,
    pub images: bool,
    pub autoplay: bool,
    pub previews: bool,
    pub github: bool,
    pub github_cli: bool,
    pub linear: bool,
    pub hosts: Vec<String>,
    pub notifications: bool,
    pub mark_read: bool,
    pub appearance: Appearance,
    pub compact: bool,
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
            avatars: Default::default(),
            images: true,
            autoplay: false,
            previews: false,
            github: false,
            github_cli: false,
            linear: false,
            hosts: Vec::new(),
            notifications: false,
            mark_read: true,
            appearance: Appearance::System,
            compact: false,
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
        .unwrap_or(std::env::home_dir()?.join(".config"))
        .join("keycap");
    Some(dir)
}

pub(crate) fn load<T: serde::de::DeserializeOwned + Default>(name: &str) -> io::Result<T> {
    let dir = directory().ok_or_else(|| io::Error::other("Missing configuration directory"))?;
    match fs::read(dir.join(name)) {
        Ok(bytes) => Ok(serde_json::from_slice(&bytes)?),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(T::default()),
        Err(e) => Err(e),
    }
}

pub(crate) fn save<T: Serialize>(name: &str, data: &T) -> io::Result<()> {
    use io::Write;
    let dir = directory().ok_or_else(|| io::Error::other("Missing configuration directory"))?;
    fs::create_dir_all(&dir)?;
    let tmp = dir.join(format!(".{name}.{}", std::process::id()));
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&tmp)?;
    let result = (|| {
        file.write_all(&serde_json::to_vec_pretty(data)?)?;
        fs::rename(&tmp, dir.join(name))
    })();
    if result.is_err() {
        let _ = fs::remove_file(tmp);
    }
    result
}

pub const SAVE_ERROR: &str = "Could not save settings";

impl Settings {
    pub fn load() -> Self {
        // Don't overwrite unreadable preferences on the next star click.
        let mut settings = load("settings.json").unwrap_or_else(|_| Self {
            read_only: true,
            ..Self::default()
        });
        settings.font_size = settings.font_size.clamp(12, 22);
        settings.ui_scale = settings.ui_scale.clamp(80, 120);
        settings
    }
    pub fn save(&self) -> Result<(), &'static str> {
        if self.read_only {
            return Err(SAVE_ERROR);
        }
        save("settings.json", self).map_err(|_| SAVE_ERROR)
    }
}

impl Session {
    pub fn load() -> Self {
        load("session.json").unwrap_or_default()
    }
    pub fn save(&self) {
        if save("session.json", self).is_err() {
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
}
