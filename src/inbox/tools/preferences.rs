use super::*;
use crate::settings::Appearance;
use gpui_kit::component::{
    Disableable, Theme, ThemeMode,
    button::{Toggle, ToggleVariants},
    select::{SearchableVec, Select, SelectEvent, SelectState},
};

pub(in crate::inbox) type FontPicker = SelectState<SearchableVec<String>>;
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
        Theme::change(mode, Some(window), cx);
        self.apply_scale(cx);
    }

    fn apply_scale(&self, cx: &mut App) {
        // GPUI Kit uses the theme font size as one rem in each window.
        let base = px(16. * f32::from(self.settings.ui_scale) / 100.);
        Theme::update(cx, |theme| theme.font_size = base);
    }

    pub(super) fn open_font_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mut names = cx.text_system().all_font_names();
        names.insert(0, SYSTEM_FONT.to_owned());
        let name = if self.settings.font_family.is_empty() {
            SYSTEM_FONT.to_owned()
        } else {
            self.settings.font_family.clone()
        };
        let picker = cx.new(|cx| {
            let mut state =
                FontPicker::new(SearchableVec::new(names), None, window, cx).searchable(true);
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

    pub(in crate::inbox) fn preferences(&self, cx: &Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let heading = |label: &'static str| {
            div()
                .mt_4()
                .mb_2()
                .font_weight(FontWeight::SEMIBOLD)
                .child(label)
        };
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
            Toggle::new(label)
                .small()
                .outline()
                .label(label)
                .checked(mode == setting.appearance)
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
                Button::new(id)
                    .small()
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
                .child(step(smaller, "−", -1, can_dec))
                .child(div().w_16().text_center().child(value))
                .child(step(larger, "+", 1, can_inc))
        };
        let picker = self
            .font_picker
            .as_ref()
            .expect("Preferences opens the font picker");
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
            .child(heading("Appearance"))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .py_1()
                    .child(div().flex_1().child("Theme"))
                    .child(theme_choice(Appearance::System, "System"))
                    .child(theme_choice(Appearance::Light, "Light"))
                    .child(theme_choice(Appearance::Dark, "Dark")),
            )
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
            .child(line("Compact spacing", setting.compact, |s, v| {
                s.compact = v
            }))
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
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .p_4()
                    .border_b_1()
                    .border_color(theme.border)
                    .child(
                        div()
                            .text_lg()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("Preferences"),
                    )
                    .child(self.close_button(cx)),
            )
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
            window.click("settings", cx);
            window.click("Enter sends messages", cx);
            window.click("font-larger", cx);
            window.click("scale-up", cx);
            window.click("Dark", cx);
            window.render_frame(cx);
            assert_eq!(window.rem_size(), px(17.6));
            window.click("Light", cx);
            window.render_frame(cx);
            assert_eq!(window.rem_size(), px(17.6));
            let picker = entity.read(cx).font_picker.as_ref().unwrap().clone();
            picker.update(cx, |_, cx| {
                cx.emit(SelectEvent::<SearchableVec<String>>::Confirm(Some(
                    "Example Sans".into(),
                )))
            });
        })
        .unwrap();
        cx.update_window(handle.into(), |_, window, cx| {
            let settings = &entity.read(cx).settings;
            let json = serde_json::to_string(settings).unwrap();
            let saved: Settings = serde_json::from_str(&json).unwrap();
            assert_eq!((saved.ui_scale, saved.font_size), (110, 15));
            assert!(!saved.enter_sends);
            assert_eq!(saved.font_family, "Example Sans");
            let picker = entity.read(cx).font_picker.as_ref().unwrap().clone();
            picker.update(cx, |_, cx| {
                cx.emit(SelectEvent::<SearchableVec<String>>::Confirm(Some(
                    SYSTEM_FONT.into(),
                )))
            });
            window.click("close-panel", cx);
        })
        .unwrap();
        cx.read(|cx| assert!(entity.read(cx).settings.font_family.is_empty()));
    }
}
