use super::*;
use crate::settings::Appearance;
use gpui_kit::component::{
    Disableable, Theme, ThemeMode,
    button::{Toggle, ToggleVariants},
    select::{SearchableVec, Select, SelectEvent, SelectState},
};

pub(in crate::inbox) type SelectPicker = SelectState<SearchableVec<String>>;
const SYSTEM_FONT: &str = "System default";

impl Settings {
    pub(in crate::inbox) fn message_size(&self) -> Rems {
        rems(f32::from(self.font_size) / 16.)
    }
}

impl Inbox {
    pub(crate) fn load_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.settings = Settings::load();
        if matches!(self.status, Status::Preview) {
            self.preview_attention();
        }
        // Old preference files may contain a font from a different machine.
        if !self.settings.font_family.is_empty()
            && !cx
                .text_system()
                .all_font_names()
                .contains(&self.settings.font_family)
        {
            self.settings.font_family.clear();
        }
        self.sort_chats();
        cx.observe_window_appearance(window, |s, window, cx| {
            if s.settings.appearance == Appearance::System {
                s.apply_theme(window, cx)
            }
        })
        .detach();
        self.apply_theme(window, cx);
    }

    fn apply_theme(&self, window: &mut Window, cx: &mut Context<Self>) {
        let mode = match self.settings.appearance {
            Appearance::System => ThemeMode::from(window.appearance()),
            Appearance::Dark => ThemeMode::Dark,
            Appearance::Light => ThemeMode::Light,
        };
        let (light_cfg, dark_cfg) = {
            let catalog = crate::themes::ThemeCatalog::global(cx);
            (
                catalog.resolve(ThemeMode::Light, &self.settings.light_theme),
                catalog.resolve(ThemeMode::Dark, &self.settings.dark_theme),
            )
        };
        // Reset optional fields that Theme::apply_config only overwrites when Some,
        // so switching away from a custom user theme leaves no stale overrides.
        let defaults = Theme::default();
        let theme = Theme::global_mut(cx);
        theme.font_family = defaults.font_family;
        theme.mono_font_family = defaults.mono_font_family;
        theme.mono_font_size = defaults.mono_font_size;
        theme.radius = defaults.radius;
        theme.radius_lg = defaults.radius_lg;
        theme.window_radius = defaults.window_radius;
        theme.shadow = defaults.shadow;
        theme.light_theme = light_cfg;
        theme.dark_theme = dark_cfg;
        Theme::change(mode, Some(window), cx);
        self.apply_scale(cx);
    }

    fn apply_scale(&self, cx: &mut App) {
        // GPUI Kit uses the theme font size as one rem in each window.
        let base = px(16. * f32::from(self.settings.ui_scale) / 100.);
        Theme::update(cx, |theme| theme.font_size = base);
    }

    pub(super) fn open_preferences_pickers(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        crate::themes::reload(cx);
        self.apply_theme(window, cx);
        self.open_font_picker(window, cx);
        self.open_theme_pickers(window, cx);
    }

    fn build_theme_picker(
        &mut self,
        mode: ThemeMode,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<SelectPicker> {
        let requested = if mode.is_dark() {
            self.settings.dark_theme.as_str()
        } else {
            self.settings.light_theme.as_str()
        };
        let (names, selected) = {
            let catalog = crate::themes::ThemeCatalog::global(cx);
            (
                catalog.names_for(mode),
                catalog.resolve(mode, requested).name.to_string(),
            )
        };
        let picker = cx.new(|cx| {
            let mut state =
                SelectPicker::new(SearchableVec::new(names), None, window, cx).searchable(true);
            state.set_selected_value(&selected, window, cx);
            state
        });
        cx.subscribe_in(
            &picker,
            window,
            move |s, _, selection: &SelectEvent<SearchableVec<String>>, window, cx| {
                let SelectEvent::Confirm(Some(name)) = selection else {
                    return;
                };
                let default = crate::themes::ThemeCatalog::global(cx)
                    .default_name(mode)
                    .to_owned();
                let stored = if *name == default {
                    String::new()
                } else {
                    name.clone()
                };
                if mode.is_dark() {
                    s.settings.dark_theme = stored;
                } else {
                    s.settings.light_theme = stored;
                }
                s.apply_theme(window, cx);
                s.save_settings(cx);
            },
        )
        .detach();
        picker
    }

    fn open_theme_pickers(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.light_theme_picker = Some(self.build_theme_picker(ThemeMode::Light, window, cx));
        self.dark_theme_picker = Some(self.build_theme_picker(ThemeMode::Dark, window, cx));
    }

    fn open_font_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mut names = cx.text_system().all_font_names();
        names.insert(0, SYSTEM_FONT.to_owned());
        let name = if self.settings.font_family.is_empty() {
            SYSTEM_FONT.to_owned()
        } else {
            self.settings.font_family.clone()
        };
        let picker = cx.new(|cx| {
            let mut state =
                SelectPicker::new(SearchableVec::new(names), None, window, cx).searchable(true);
            state.set_selected_value(&name, window, cx);
            state
        });
        cx.subscribe(
            &picker,
            |s, _, selection: &SelectEvent<SearchableVec<String>>, cx| {
                let SelectEvent::Confirm(Some(family)) = selection else {
                    return;
                };
                s.settings.font_family = if family == SYSTEM_FONT {
                    String::new()
                } else {
                    family.clone()
                };
                s.save_settings(cx);
            },
        )
        .detach();
        self.font_picker = Some(picker);
    }

    pub(in crate::inbox) fn persist_settings(&mut self, cx: &mut Context<Self>) {
        if !cfg!(test) {
            if matches!(self.status, Status::Preview) || self.backend.is_some() {
                self.settings_error = self.settings.save().err();
            } else {
                self.settings_error =
                    Some("Settings are not saved while Keycap's service is unavailable.");
            }
        }
        cx.notify();
    }

    pub(in crate::inbox) fn save_settings(&mut self, cx: &mut Context<Self>) {
        self.persist_settings(cx);
        self.history.remeasure();
        self.sync_media(cx);
    }

    pub(super) fn apply_repository(&mut self, cx: &mut Context<Self>) {
        let value = self.tool_input.read(cx).value().trim().to_owned();
        if !value.is_empty() && !crate::content::repository_path(&value) {
            self.settings_error = Some("Enter a GitHub repository as owner/repo.");
            cx.notify();
            return;
        }
        self.settings.repository = value;
        self.save_settings(cx);
    }

    pub(in crate::inbox) fn preferences(
        &self,
        window: &Window,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let theme = cx.theme();
        let heading = |label: &'static str| crate::inbox::panel_label(label, cx).mt_3().mb_1();
        let option = |label: &'static str,
                      checked: bool,
                      enabled: bool,
                      update: fn(&mut Settings, bool)| {
            div()
                .py_1()
                .flex()
                .items_center()
                .justify_between()
                .gap_2()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .when(!enabled, |el| el.text_color(theme.muted_foreground))
                        .child(label),
                )
                .child(
                    Toggle::new(label)
                        .outline()
                        .small()
                        .checked(checked)
                        .disabled(!enabled)
                        // Kit uses the tooltip as the accessible name when no label is set.
                        .child(if checked { "On" } else { "Off" })
                        .tooltip(label)
                        .on_click(cx.listener(move |s, value, _, cx| {
                            update(&mut s.settings, *value);
                            if matches!(label, "Desktop notifications" | "Notify only for Needs me")
                            {
                                s.clear_pending_notifications();
                                s.advance_all_notify_baselines();
                            }
                            s.save_settings(cx);
                        })),
                )
        };
        let line = |label: &'static str, checked: bool, update: fn(&mut Settings, bool)| {
            option(label, checked, true, update)
        };
        let setting = &self.settings;
        let theme_choice = |mode: Appearance, label: &'static str| {
            choice_segment(
                Button::new(label).small().label(label),
                mode == setting.appearance,
            )
            .on_click(cx.listener(move |s, _, w, cx| {
                s.settings.appearance = mode;
                s.apply_theme(w, cx);
                s.save_settings(cx);
            }))
        };
        let stepper = |label: &'static str,
                       value: String,
                       smaller,
                       larger,
                       can_dec: bool,
                       can_inc: bool,
                       change: fn(&mut Settings, i8)| {
            let step = |id, symbol: &'static str, delta, enabled: bool| {
                let action = if delta < 0 { "Decrease" } else { "Increase" };
                segment(Button::new(id).small())
                    .w_7()
                    .label(symbol)
                    .disabled(!enabled)
                    .accessibility_label(format!("{action} {label}"))
                    .on_click(cx.listener(move |s, _, _, cx| {
                        let scale = s.settings.ui_scale;
                        change(&mut s.settings, delta);
                        if scale != s.settings.ui_scale {
                            s.apply_scale(cx);
                        }
                        s.save_settings(cx);
                    }))
            };
            div()
                .py_1()
                .flex()
                .items_center()
                .gap_2()
                .child(div().flex_1().min_w_0().child(label))
                .child(control_strip(
                    cx,
                    [
                        step(smaller, "−", -1, can_dec).into_any_element(),
                        div()
                            .w_16()
                            .self_center()
                            .font_family(theme.mono_font_family.clone())
                            .text_sm()
                            .text_center()
                            .child(value)
                            .into_any_element(),
                        step(larger, "+", 1, can_inc).into_any_element(),
                    ],
                ))
        };
        let picker = self
            .font_picker
            .as_ref()
            .expect("Preferences opens the font picker");
        let light_picker = self
            .light_theme_picker
            .as_ref()
            .expect("Preferences opens the light theme picker");
        let dark_picker = self
            .dark_theme_picker
            .as_ref()
            .expect("Preferences opens the dark theme picker");
        let theme_row = |label: &'static str, id: &'static str, state: &Entity<SelectPicker>| {
            div()
                .id(id)
                .test_support()
                .flex()
                .items_center()
                .gap_2()
                .py_1()
                .child(div().flex_1().child(label))
                .child(
                    div().w(relative(0.7)).max_w(rems(20.)).min_w_0().child(
                        Select::new(state)
                            .id((id, 0usize))
                            .small()
                            .search_placeholder("Search themes")
                            .menu_max_h(px(230.)),
                    ),
                )
        };
        let themes_dir_hint = crate::settings::themes_directory()
            .map(|p| p.display().to_string())
            .unwrap_or_else(|| "themes/".to_owned());
        let failed_themes = crate::themes::ThemeCatalog::global(cx)
            .failed_files()
            .to_vec();
        let sample = div()
            .bg(theme.muted)
            .rounded_md()
            .px_3()
            .py_2()
            .my_1()
            .text_size(setting.message_size())
            .when(!setting.font_family.is_empty(), |el| {
                el.font_family(setting.font_family.clone())
            })
            .truncate()
            .child("Build passed · 42 tests in 0.8s");
        let hint = if cfg!(target_os = "macos") {
            "Shift+Enter adds a line. ⌘Enter always sends."
        } else {
            "Shift+Enter adds a line. Ctrl+Enter always sends."
        };
        let appearance = div()
            .child(
                div()
                    .mt_3()
                    .mb_1()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .flex_1()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("Appearance"),
                    )
                    .child(
                        Button::new("open-themes-folder")
                            .xsmall()
                            .ghost()
                            .label("Themes folder")
                            .tooltip(format!("Drop custom *.json themes in {themes_dir_hint}"))
                            .on_click(cx.listener(|_, _, _, cx| {
                                cx.background_spawn(async {
                                    crate::themes::open_folder();
                                })
                                .detach();
                            })),
                    )
                    .child(
                        Button::new("reload-themes")
                            .xsmall()
                            .ghost()
                            .label("Reload")
                            .tooltip("Reload custom themes from disk")
                            .on_click(cx.listener(|s, _, window, cx| {
                                crate::themes::reload(cx);
                                s.open_theme_pickers(window, cx);
                                s.apply_theme(window, cx);
                                cx.notify();
                            })),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .py_1()
                    .child(div().flex_1().child("Mode"))
                    .child(control_strip(
                        cx,
                        [
                            theme_choice(Appearance::System, "System"),
                            theme_choice(Appearance::Light, "Light"),
                            theme_choice(Appearance::Dark, "Dark"),
                        ],
                    )),
            )
            .when(setting.appearance == Appearance::Light, |el| {
                el.child(theme_row("Theme", "light-theme-select", light_picker))
            })
            .when(setting.appearance == Appearance::Dark, |el| {
                el.child(theme_row("Theme", "dark-theme-select", dark_picker))
            })
            .when(setting.appearance == Appearance::System, |el| {
                el.child(
                    div()
                        .flex()
                        .items_center()
                        .gap_3()
                        .py_1()
                        .child(
                            div()
                                .id("light-theme-select")
                                .test_support()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .items_center()
                                .gap_2()
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(theme.muted_foreground)
                                        .child("Light"),
                                )
                                .child(
                                    div().flex_1().min_w_0().child(
                                        Select::new(light_picker)
                                            .id(("light-theme-select", 0usize))
                                            .small()
                                            .search_placeholder("Search themes")
                                            .menu_max_h(px(230.)),
                                    ),
                                ),
                        )
                        .child(
                            div()
                                .id("dark-theme-select")
                                .test_support()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .items_center()
                                .gap_2()
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(theme.muted_foreground)
                                        .child("Dark"),
                                )
                                .child(
                                    div().flex_1().min_w_0().child(
                                        Select::new(dark_picker)
                                            .id(("dark-theme-select", 0usize))
                                            .small()
                                            .search_placeholder("Search themes")
                                            .menu_max_h(px(230.)),
                                    ),
                                ),
                        ),
                )
            })
            .when(!failed_themes.is_empty(), |el| {
                el.children(failed_themes.into_iter().map(|(file, err)| {
                    div()
                        .py_0p5()
                        .text_xs()
                        .text_color(theme.danger)
                        .child(format!("Could not load {file}: {err}"))
                }))
            })
            .child(stepper(
                "UI scale",
                format!("{}%", setting.ui_scale),
                "scale-down",
                "scale-up",
                setting.ui_scale > 80,
                setting.ui_scale < 120,
                |s, delta| {
                    s.ui_scale = s
                        .ui_scale
                        .saturating_add_signed(i16::from(delta) * 10)
                        .clamp(80, 120)
                },
            ))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_4()
                    .child(div().flex_1().min_w_0().child(line(
                        "Compact spacing",
                        setting.compact,
                        |s, v| s.compact = v,
                    )))
                    .child(div().flex_1().min_w_0().child(line(
                        "Shortcut bar",
                        setting.keybind_bar,
                        |s, v| s.keybind_bar = v,
                    ))),
            )
            .child(heading("Messages"))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .py_1()
                    .child(div().flex_1().child("Font"))
                    .child(
                        div().w(relative(0.7)).max_w(rems(20.)).min_w_0().child(
                            Select::new(picker)
                                .id("message-font")
                                .small()
                                .search_placeholder("Search fonts")
                                .menu_max_h(px(230.)),
                        ),
                    ),
            )
            .child(stepper(
                "Font size",
                format!("{} px", setting.font_size),
                "font-smaller",
                "font-larger",
                setting.font_size > 12,
                setting.font_size < 22,
                |s, delta| s.font_size = s.font_size.saturating_add_signed(delta).clamp(12, 22),
            ))
            .child(sample)
            .child(line("Enter sends messages", setting.enter_sends, |s, v| {
                s.enter_sends = v
            }))
            .child(
                div()
                    .pb_2()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(hint),
            )
            .child(line(
                "Mark read after 1s at bottom",
                setting.mark_read,
                |s, v| s.mark_read = v,
            ))
            .child(line(
                "Desktop notifications",
                setting.notifications,
                |s, v| s.notifications = v,
            ))
            .child(option(
                "Notify only for Needs me",
                setting.notify_needs_me_only,
                setting.notifications,
                |s, v| s.notify_needs_me_only = v,
            ));
        let developer = div()
            .child(heading("Developer tools"))
            .child(line("Code blocks", setting.code_blocks, |s, v| {
                s.code_blocks = v
            }))
            .child(option(
                "Syntax highlighting",
                setting.syntax,
                setting.code_blocks,
                |s, v| s.syntax = v,
            ))
            .child(option(
                "Color inline diffs",
                setting.diffs,
                setting.code_blocks,
                |s, v| s.diffs = v,
            ))
            .child(line(
                "Clickable links and references",
                setting.links,
                |s, v| s.links = v,
            ))
            .child(
                div()
                    .mt_2()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child("GitHub repository for #42, !42 and commit references (owner/repo)"),
            )
            .child(
                div()
                    .mt_1()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div().flex_1().min_w_0().child(
                            Input::new(&self.tool_input)
                                .id("repository")
                                .aria_label("GitHub repository"),
                        ),
                    )
                    .child(
                        Button::new("save-repo")
                            .small()
                            .label("Apply")
                            .on_click(cx.listener(|s, _, _, cx| s.apply_repository(cx))),
                    ),
            );
        let media = div()
                .child(heading("Media and previews"))
                .child(line("Inline Keybase images",setting.images,|s,v|s.images=v))
                .child(option("Autoplay GIFs and video clips",setting.autoplay,setting.images,|s,v|s.autoplay=v))
                .child(div().my_2().text_xs().text_color(theme.muted_foreground).child("Automatic previews contact the linked site or API when a message is visible. You can also load individual previews in chat."))
                .child(line("Website titles over HTTPS",setting.previews,|s,v|s.previews=v))
                .child(line("GitHub issues and pull requests",setting.github,|s,v|s.github=v))
                .child(line("Use GitHub CLI login",setting.github_cli,|s,v|s.github_cli=v))
                .child(div().text_xs().text_color(theme.muted_foreground).child("Use gh for GitHub previews across chats, including private repositories. Sign in with gh auth login."))
                .child(line("Linear issues",setting.linear,|s,v|s.linear=v))
                .when(!setting.hosts.is_empty(),|v|v.child(div().my_2().text_xs().child(format!("Always allow {}",setting.hosts.join(", "))))
                    .child(Button::new("clear-hosts").small().label("Clear allowed hosts").on_click(cx.listener(|s,_,_,cx|{s.settings.hosts.clear();s.save_settings(cx);}))));
        div()
            .flex_1()
            .flex()
            .flex_col()
            .min_w_0()
            .child(self.panel_rail("preferences-header", "Preferences", window, cx))
            .when_some(self.settings_error, |v, e| {
                v.child(div().px_5().text_color(theme.danger).child(e))
            })
            .child(
                div()
                    .id("preferences")
                    .overflow_y_scroll()
                    .flex_1()
                    .min_h_0()
                    .px_5()
                    .pb_5()
                    .child(appearance)
                    .child(developer)
                    .child(media),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::{Inbox, SYSTEM_FONT, SearchableVec, SelectEvent, Settings};
    use gpui_kit::{AppContext, TestAppContext, base::Root, px, size, test::TestWindowExt};

    #[gpui_kit::test]
    fn steppers_keep_their_limits_in_a_narrow_window(cx: &mut TestAppContext) {
        cx.update(crate::init);
        let handle = cx.open_window(size(px(720.), px(720.)), |window, cx| {
            let inbox = cx.new(|cx| Inbox::new(crate::preview::conversations(), window, cx));
            Root::new(inbox, window, cx)
        });
        cx.update_window(handle.into(), |_, w, cx| {
            w.render_frame(cx);
            w.click("kb-settings", cx);
            for _ in 0..2 {
                w.click("font-smaller", cx);
                w.click("scale-up", cx);
            }
            assert_eq!(w.find("font-smaller").disabled(), Some(true));
            assert_eq!(w.find("scale-up").disabled(), Some(true));
            assert!(w.find("Dark").bounds().right() <= px(720.));
            w.click("scale-down", cx);
            w.click("font-larger", cx);
            assert_ne!(w.find("font-smaller").disabled(), Some(true));
            assert_ne!(w.find("scale-up").disabled(), Some(true));
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn scale_survives_theme_changes_and_text_preferences_round_trip(cx: &mut TestAppContext) {
        cx.update(crate::init);
        let mut entity = None;
        let handle = cx.open_window(size(px(940.), px(680.)), |window, cx| {
            let inbox = cx.new(|cx| Inbox::new(crate::preview::conversations(), window, cx));
            entity = Some(inbox.clone());
            Root::new(inbox, window, cx)
        });
        let entity = entity.unwrap();
        cx.update_window(handle.into(), |_, window, cx| {
            window.render_frame(cx);
            window.click("kb-settings", cx);
            window.render_frame(cx);
            // System mode shows both Light and Dark theme pickers.
            assert!(window.try_find("light-theme-select").is_some());
            assert!(window.try_find("dark-theme-select").is_some());
            window.click("Enter sends messages", cx);
            let larger = window.find("font-larger").bounds();
            assert_eq!(larger.left(), window.find("scale-up").bounds().left());
            window.click("font-larger", cx);
            assert_eq!(larger, window.find("font-larger").bounds());
            window.click("scale-up", cx);
            assert_eq!(window.find("System").checked(), Some(true));
            window.click("Dark", cx);
            window.render_frame(cx);
            assert_eq!(window.find("System").checked(), Some(false));
            assert_eq!(window.find("Dark").checked(), Some(true));
            assert!(window.try_find("light-theme-select").is_none());
            assert!(window.try_find("dark-theme-select").is_some());
            assert_eq!(window.rem_size(), px(17.6));
            // Selecting a named dark theme applies it and keeps UI scale intact.
            let dark_picker = entity.read(cx).dark_theme_picker.as_ref().unwrap().clone();
            dark_picker.update(cx, |_, cx| {
                cx.emit(SelectEvent::<SearchableVec<String>>::Confirm(Some(
                    "Catppuccin Mocha".into(),
                )))
            });
        })
        .unwrap();
        cx.update_window(handle.into(), |_, window, cx| {
            window.render_frame(cx);
            assert_eq!(window.rem_size(), px(17.6));
            assert_eq!(
                gpui_kit::component::Theme::global(cx).theme_name().as_ref(),
                "Catppuccin Mocha"
            );
            window.click("Light", cx);
            window.render_frame(cx);
            assert!(window.try_find("light-theme-select").is_some());
            assert!(window.try_find("dark-theme-select").is_none());
            assert_eq!(window.rem_size(), px(17.6));
            let light_picker = entity.read(cx).light_theme_picker.as_ref().unwrap().clone();
            light_picker.update(cx, |_, cx| {
                cx.emit(SelectEvent::<SearchableVec<String>>::Confirm(Some(
                    "Catppuccin Latte".into(),
                )))
            });
            let picker = entity.read(cx).font_picker.as_ref().unwrap().clone();
            picker.update(cx, |_, cx| {
                cx.emit(SelectEvent::<SearchableVec<String>>::Confirm(Some(
                    "Example Sans".into(),
                )))
            });
        })
        .unwrap();
        cx.update_window(handle.into(), |_, window, cx| {
            window.render_frame(cx);
            assert_eq!(window.rem_size(), px(17.6));
            assert_eq!(
                gpui_kit::component::Theme::global(cx).theme_name().as_ref(),
                "Catppuccin Latte"
            );
            let settings = &entity.read(cx).settings;
            let json = serde_json::to_string(settings).unwrap();
            let saved: Settings = serde_json::from_str(&json).unwrap();
            assert_eq!((saved.ui_scale, saved.font_size), (110, 15));
            assert!(!saved.enter_sends);
            assert_eq!(saved.font_family, "Example Sans");
            assert_eq!(saved.dark_theme, "Catppuccin Mocha");
            assert_eq!(saved.light_theme, "Catppuccin Latte");
            let light_picker = entity.read(cx).light_theme_picker.as_ref().unwrap().clone();
            light_picker.update(cx, |_, cx| {
                cx.emit(SelectEvent::<SearchableVec<String>>::Confirm(Some(
                    crate::themes::DEFAULT_LIGHT.into(),
                )))
            });
            let picker = entity.read(cx).font_picker.as_ref().unwrap().clone();
            picker.update(cx, |_, cx| {
                cx.emit(SelectEvent::<SearchableVec<String>>::Confirm(Some(
                    SYSTEM_FONT.into(),
                )))
            });
            window.click("close-panel", cx);
        })
        .unwrap();
        cx.read(|cx| {
            assert!(entity.read(cx).settings.font_family.is_empty());
            assert!(entity.read(cx).settings.light_theme.is_empty());
        });
    }
}
