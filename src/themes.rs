//! Built-in and user-supplied GPUI Kit themes.
use gpui_kit::{
    App, Global,
    component::{ThemeConfig, ThemeMode, ThemeRegistry, ThemeSet},
};
use std::{fs, path::Path, rc::Rc};

pub const DEFAULT_LIGHT: &str = "Console Light";
pub const DEFAULT_DARK: &str = "Console";

const BUILTIN_SETS: &[&str] = &[
    include_str!("themes/console.json"),
    include_str!("themes/catppuccin.json"),
    include_str!("themes/tokyo-night.json"),
    include_str!("themes/gruvbox.json"),
    include_str!("themes/rose-pine.json"),
    include_str!("themes/nord.json"),
];

pub struct ThemeCatalog {
    default_light: Rc<ThemeConfig>,
    default_dark: Rc<ThemeConfig>,
    themes: Vec<Rc<ThemeConfig>>,
    failed_files: Vec<(String, String)>,
}

impl Global for ThemeCatalog {}

impl ThemeCatalog {
    pub fn global(cx: &App) -> &Self {
        cx.global::<Self>()
    }

    fn build(
        fallback_light: Rc<ThemeConfig>,
        fallback_dark: Rc<ThemeConfig>,
        user_dir: Option<&Path>,
    ) -> Self {
        let mut themes: Vec<Rc<ThemeConfig>> = Vec::new();
        let mut insert = |rc: Rc<ThemeConfig>| {
            if let Some(slot) = themes
                .iter_mut()
                .find(|t| t.mode == rc.mode && t.name == rc.name)
            {
                *slot = rc;
            } else {
                themes.push(rc);
            }
        };
        for raw in BUILTIN_SETS {
            let set: ThemeSet = serde_json::from_str(raw).expect("valid built-in theme JSON");
            for theme in set.themes {
                insert(Rc::new(theme));
            }
        }
        // Keep GPUI Kit's Default Light/Dark selectable alongside Keycap's built-ins.
        insert(fallback_light.clone());
        insert(fallback_dark.clone());
        let mut failed_files = Vec::new();
        if let Some(dir) = user_dir
            && dir.exists()
        {
            match fs::read_dir(dir) {
                Ok(entries) => {
                    let mut paths: Vec<_> = entries
                        .filter_map(Result::ok)
                        .map(|e| e.path())
                        .filter(|p| {
                            p.extension()
                                .and_then(|s| s.to_str())
                                .is_some_and(|e| e.eq_ignore_ascii_case("json"))
                                && !p.is_dir()
                        })
                        .collect();
                    paths.sort();
                    for path in paths {
                        let label = path
                            .file_name()
                            .and_then(|n| n.to_str())
                            .unwrap_or("theme.json")
                            .to_owned();
                        let parsed = fs::read_to_string(&path)
                            .map_err(|e| e.to_string())
                            .and_then(|s| parse_user_theme_set(&s));
                        match parsed {
                            Ok(set) => {
                                for theme in set.themes {
                                    if !theme.name.trim().is_empty() {
                                        insert(Rc::new(theme));
                                    }
                                }
                            }
                            Err(err) => failed_files.push((label, err)),
                        }
                    }
                }
                Err(err) => failed_files.push((dir.display().to_string(), err.to_string())),
            }
        }
        let default_light = themes
            .iter()
            .find(|t| t.mode == ThemeMode::Light && t.name.as_ref() == DEFAULT_LIGHT)
            .cloned()
            .unwrap_or(fallback_light);
        let default_dark = themes
            .iter()
            .find(|t| t.mode == ThemeMode::Dark && t.name.as_ref() == DEFAULT_DARK)
            .cloned()
            .unwrap_or(fallback_dark);
        Self {
            default_light,
            default_dark,
            themes,
            failed_files,
        }
    }

    pub fn names_for(&self, mode: ThemeMode) -> Vec<String> {
        self.themes
            .iter()
            .filter(|t| t.mode == mode)
            .map(|t| t.name.to_string())
            .collect()
    }

    pub fn resolve(&self, mode: ThemeMode, requested: &str) -> Rc<ThemeConfig> {
        if !requested.is_empty()
            && let Some(found) = self
                .themes
                .iter()
                .find(|t| t.mode == mode && t.name.as_ref() == requested)
        {
            return found.clone();
        }
        if mode.is_dark() {
            self.default_dark.clone()
        } else {
            self.default_light.clone()
        }
    }

    pub fn default_name(&self, mode: ThemeMode) -> &str {
        if mode.is_dark() {
            self.default_dark.name.as_ref()
        } else {
            self.default_light.name.as_ref()
        }
    }

    pub fn failed_files(&self) -> &[(String, String)] {
        &self.failed_files
    }
}

pub fn init(cx: &mut App) {
    let registry = ThemeRegistry::global(cx);
    let default_light = registry.default_light_theme().clone();
    let default_dark = registry.default_dark_theme().clone();
    let user_dir = (!cfg!(test))
        .then(crate::settings::themes_directory)
        .flatten();
    cx.set_global(ThemeCatalog::build(
        default_light,
        default_dark,
        user_dir.as_deref(),
    ));
}

pub fn reload(cx: &mut App) {
    if cfg!(test) {
        return;
    }
    let user_dir = crate::settings::themes_directory();
    reload_from(cx, user_dir.as_deref());
}

fn reload_from(cx: &mut App, user_dir: Option<&Path>) {
    // Always start from ThemeRegistry's pristine built-in defaults so deleting a
    // user override of "Default Light"/"Default Dark" restores the original theme.
    let registry = ThemeRegistry::global(cx);
    let default_light = registry.default_light_theme().clone();
    let default_dark = registry.default_dark_theme().clone();
    cx.set_global(ThemeCatalog::build(default_light, default_dark, user_dir));
}

fn parse_user_theme_set(raw: &str) -> Result<ThemeSet, String> {
    let val: serde_json::Value = serde_json::from_str(raw).map_err(|e| e.to_string())?;
    let themes = val
        .get("themes")
        .and_then(|t| t.as_array())
        .filter(|a| !a.is_empty())
        .ok_or_else(|| "Expected a non-empty \"themes\" array".to_owned())?;
    for entry in themes {
        let Some(obj) = entry.as_object() else {
            return Err("Each entry in \"themes\" must be a JSON object".to_owned());
        };
        if !obj.contains_key("mode") && obj.contains_key("appearance") {
            return Err(
                "Zed theme format is not supported directly; expected GPUI Kit \"mode\" and \"colors\""
                    .to_owned(),
            );
        }
        if !obj.contains_key("mode") || !obj.contains_key("colors") {
            return Err("Theme entry must include \"mode\" and \"colors\"".to_owned());
        }
    }
    serde_json::from_value::<ThemeSet>(val).map_err(|e| e.to_string())
}

pub fn open_folder() -> bool {
    let Some(dir) = crate::settings::themes_directory() else {
        return false;
    };
    if fs::create_dir_all(&dir).is_err() {
        return false;
    }
    let Ok(dir) = fs::canonicalize(&dir) else {
        return false;
    };
    #[cfg(target_os = "macos")]
    {
        std::process::Command::new("open")
            .arg("--")
            .arg(&dir)
            .env_remove("KEYCAP_GITHUB_TOKEN")
            .env_remove("KEYCAP_LINEAR_API_KEY")
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .is_ok_and(|s| s.success())
    }
    #[cfg(not(target_os = "macos"))]
    {
        std::process::Command::new("xdg-open")
            .arg(&dir)
            .env_remove("KEYCAP_GITHUB_TOKEN")
            .env_remove("KEYCAP_LINEAR_API_KEY")
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .is_ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_builtin_themes_declare_only_known_color_keys() {
        for raw in BUILTIN_SETS {
            let value: serde_json::Value = serde_json::from_str(raw).unwrap();
            for theme in value["themes"].as_array().unwrap() {
                let declared = theme["colors"].as_object().unwrap();
                let config: ThemeConfig = serde_json::from_value(theme.clone()).unwrap();
                let parsed = serde_json::to_value(&config.colors).unwrap();
                let parsed = parsed.as_object().unwrap();
                let mut unknown: Vec<_> = declared
                    .keys()
                    .filter(|k| parsed.get(k.as_str()).is_none_or(|v| v.is_null()))
                    .map(String::as_str)
                    .collect();
                unknown.sort_unstable();
                assert!(
                    unknown.is_empty(),
                    "{} declares unknown color keys: {unknown:?}",
                    theme["name"]
                );
                assert!(
                    config.highlight.is_some(),
                    "{} should define highlight colors",
                    theme["name"]
                );
            }
        }
    }

    #[test]
    fn user_themes_load_override_and_report_invalid_files() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(
            dir.path().join("custom.json"),
            r##"{
                "name": "Custom",
                "themes": [
                    {"name": "Midnight Custom", "mode": "dark", "colors": {"background": "#101218"}},
                    {"name": "Catppuccin Mocha", "mode": "dark", "colors": {"background": "#111111"}},
                    {"name": "Nord", "mode": "light", "colors": {"background": "#f8f9fb"}},
                    {"name": "Console", "mode": "dark", "colors": {"background": "#141414"}}
                ]
            }"##,
        )
        .unwrap();
        fs::write(dir.path().join("broken.json"), "{ invalid").unwrap();
        std::os::unix::fs::symlink(
            dir.path().join("missing-target.json"),
            dir.path().join("dangling.json"),
        )
        .unwrap();

        let default_light = Rc::new(
            serde_json::from_str::<ThemeConfig>(
                r#"{"name": "Default Light", "mode": "light", "is_default": true}"#,
            )
            .unwrap(),
        );
        let default_dark = Rc::new(
            serde_json::from_str::<ThemeConfig>(
                r#"{"name": "Default Dark", "mode": "dark", "is_default": true}"#,
            )
            .unwrap(),
        );
        let catalog = ThemeCatalog::build(default_light, default_dark, Some(dir.path()));
        let dark_names = catalog.names_for(ThemeMode::Dark);
        assert_eq!(dark_names.first().map(String::as_str), Some(DEFAULT_DARK));
        assert_eq!(
            catalog
                .names_for(ThemeMode::Light)
                .first()
                .map(String::as_str),
            Some(DEFAULT_LIGHT)
        );
        assert!(dark_names.iter().any(|n| n == "Catppuccin Mocha"));
        assert!(dark_names.iter().any(|n| n == "Midnight Custom"));
        // Cross-mode same-name theme ("Nord" light) must not overwrite dark "Nord".
        assert!(dark_names.iter().any(|n| n == "Nord"));
        assert!(
            catalog
                .names_for(ThemeMode::Light)
                .iter()
                .any(|n| n == "Nord")
        );
        assert_eq!(
            catalog
                .resolve(ThemeMode::Light, "Nord")
                .colors
                .background
                .as_deref(),
            Some("#f8f9fb")
        );
        assert_eq!(
            catalog
                .resolve(ThemeMode::Dark, "Nord")
                .colors
                .background
                .as_deref(),
            Some("#2e3440")
        );
        assert!(
            catalog
                .names_for(ThemeMode::Light)
                .iter()
                .any(|n| n == "Catppuccin Latte")
        );
        // User theme overrides built-in by name, including the default Console theme.
        let mocha = catalog.resolve(ThemeMode::Dark, "Catppuccin Mocha");
        assert_eq!(mocha.colors.background.as_deref(), Some("#111111"));
        assert_eq!(
            catalog
                .resolve(ThemeMode::Dark, "")
                .colors
                .background
                .as_deref(),
            Some("#141414")
        );
        // Mode mismatch or unknown name falls back to mode default (Console).
        assert_eq!(
            catalog
                .resolve(ThemeMode::Light, "Catppuccin Mocha")
                .name
                .as_ref(),
            DEFAULT_LIGHT
        );
        assert_eq!(
            catalog.resolve(ThemeMode::Dark, "Missing").name.as_ref(),
            DEFAULT_DARK
        );
        // GPUI Kit's Default Light/Dark remain explicitly selectable.
        assert_eq!(
            catalog
                .resolve(ThemeMode::Dark, "Default Dark")
                .name
                .as_ref(),
            "Default Dark"
        );
        // Malformed JSON and dangling symlinks are both reported cleanly without aborting load.
        let failed: Vec<&str> = catalog
            .failed_files()
            .iter()
            .map(|(f, _)| f.as_str())
            .collect();
        assert_eq!(failed, vec!["broken.json", "dangling.json"]);
    }

    #[gpui_kit::test]
    fn reload_restores_pristine_defaults_and_rejects_zed_format(cx: &mut gpui_kit::TestAppContext) {
        cx.update(crate::init);
        let dir = tempfile::tempdir().unwrap();
        let override_path = dir.path().join("override.json");
        fs::write(
            &override_path,
            r##"{"name":"Override","themes":[{"name":"Console","mode":"dark","colors":{"background":"#141414"}}]}"##,
        )
        .unwrap();
        fs::write(
            dir.path().join("zed.json"),
            r##"{"name":"Zed","themes":[{"name":"Zed Dark","appearance":"dark","style":{"background":"#111111"}}]}"##,
        )
        .unwrap();
        cx.update(|cx| {
            reload_from(cx, Some(dir.path()));
            let catalog = ThemeCatalog::global(cx);
            assert_eq!(
                catalog
                    .resolve(ThemeMode::Dark, "")
                    .colors
                    .background
                    .as_deref(),
                Some("#141414")
            );
            assert!(
                catalog
                    .failed_files()
                    .iter()
                    .any(|(name, err)| name == "zed.json" && err.contains("Zed theme"))
            );
        });
        fs::remove_file(&override_path).unwrap();
        cx.update(|cx| {
            reload_from(cx, Some(dir.path()));
            let catalog = ThemeCatalog::global(cx);
            assert_ne!(
                catalog
                    .resolve(ThemeMode::Dark, "")
                    .colors
                    .background
                    .as_deref(),
                Some("#141414")
            );
        });
    }
}
