//! Personal sections belong to this installation. Keybase membership never changes.
use super::*;
use crate::settings::Section;
use gpui_kit::component::{Disableable, Selectable};

impl Settings {
    pub(super) fn personal(&self, id: &str) -> Option<usize> {
        self.sections
            .iter()
            .position(|section| section.chats.contains(id))
    }

    pub(super) fn collapsed(&self, chat: &Conversation) -> bool {
        !self.pins.contains(&chat.id)
            && self
                .personal(&chat.id)
                .is_some_and(|i| self.sections[i].collapsed)
    }

    fn toggle_member(&mut self, index: usize, id: String) {
        let old = self.personal(&id);
        if let Some(i) = old {
            self.sections[i].chats.remove(&id);
        }
        if old != Some(index) {
            self.sections[index].chats.insert(id);
        }
    }
}

impl Inbox {
    pub(super) fn section_heading(
        &self,
        index: usize,
        unread: usize,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let section = &self.settings.sections[index];
        let searching = !self.search.read(cx).value().trim().is_empty();
        let collapsed = section.collapsed && !searching;
        div()
            .id(("section", index))
            .test_support()
            .role(Role::Button)
            .aria_label(section.name.clone())
            .flex()
            .items_center()
            .gap_2()
            .w_full()
            .px_2()
            .py_2()
            .rounded_md()
            .text_sm()
            .font_weight(FontWeight::SEMIBOLD)
            .when(!searching, |row| {
                row.cursor_pointer()
                    .hover(|s| s.bg(cx.theme().sidebar_accent))
                    .on_click(cx.listener(move |s, _, _, cx| {
                        let section = &mut s.settings.sections[index];
                        section.collapsed = !section.collapsed;
                        s.save_settings(cx);
                    }))
            })
            .child(if collapsed { "▸" } else { "▾" })
            .child(div().flex_1().truncate().child(section.name.clone()))
            .when(unread > 0, |row| {
                row.child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(format!("{unread} unread")),
                )
            })
    }

    fn edit_section(&mut self, index: Option<usize>, window: &mut Window, cx: &mut Context<Self>) {
        self.editing_section = index;
        self.confirm_dissolve = false;
        let name = index
            .map(|i| self.settings.sections[i].name.clone())
            .unwrap_or_default();
        self.tool_input
            .update(cx, |input, cx| input.set_value(name, window, cx));
        self.tool_input.read(cx).focus_handle(cx).focus(window, cx);
        cx.notify();
    }

    fn section_name(&self, cx: &App) -> Option<String> {
        let name = self.tool_input.read(cx).value().trim().to_owned();
        (!name.is_empty()
            && name.chars().count() <= 40
            && !self.settings.sections.iter().enumerate().any(|(i, s)| {
                if self.editing_section == Some(i) {
                    s.name == name
                } else {
                    s.name.to_lowercase() == name.to_lowercase()
                }
            }))
        .then_some(name)
    }

    pub(super) fn save_section(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(name) = self.section_name(cx) else {
            return;
        };
        if let Some(i) = self.editing_section {
            self.confirm_dissolve = false;
            self.settings.sections[i].name = name;
        } else {
            let index = self.settings.sections.len();
            self.settings.sections.push(Section {
                name,
                ..Default::default()
            });
            self.edit_section(Some(index), window, cx);
        }
        self.save_settings(cx);
    }

    pub(super) fn section_editor(&self, cx: &Context<Self>) -> impl IntoElement {
        let editing = self.editing_section;
        let mut panel = div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .p_4()
            .gap_2()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child("Personal sections")
                    .child(self.close_button(cx)),
            )
            .child(
                div()
                    .id("section-names")
                    .overflow_y_scroll()
                    .max_h(px(96.))
                    .flex()
                    .flex_wrap()
                    .gap_1()
                    .child(
                        Button::new("new-section")
                            .small()
                            .label("+ New")
                            .selected(editing.is_none())
                            .on_click(cx.listener(|s, _, w, cx| s.edit_section(None, w, cx))),
                    )
                    .children(
                        self.settings
                            .sections
                            .iter()
                            .enumerate()
                            .map(|(i, section)| {
                                Button::new(("edit-section", i))
                                    .small()
                                    .label(section.name.clone())
                                    .selected(editing == Some(i))
                                    .on_click(cx.listener(move |s, _, w, cx| {
                                        s.edit_section(Some(i), w, cx)
                                    }))
                            }),
                    ),
            )
            .child(
                div()
                    .flex()
                    .gap_2()
                    .items_center()
                    .child(
                        div().flex_1().min_w_0().child(
                            Input::new(&self.tool_input)
                                .id("section-name")
                                .aria_label("Section name"),
                        ),
                    )
                    .child(
                        Button::new("save-section")
                            .small()
                            .primary()
                            .label(if editing.is_some() {
                                "Rename"
                            } else {
                                "Create"
                            })
                            .disabled(self.section_name(cx).is_none())
                            .on_click(cx.listener(|s, _, w, cx| s.save_section(w, cx))),
                    )
                    .when_some(editing, |row, i| {
                        row.child(
                            Button::new("remove-section")
                                .small()
                                .ghost()
                                .label(if self.confirm_dissolve {
                                    "Confirm dissolve"
                                } else {
                                    "Dissolve"
                                })
                                .tooltip("Return these chats to their default groups")
                                .on_click(cx.listener(move |s, _, w, cx| {
                                    if !s.confirm_dissolve {
                                        s.confirm_dissolve = true;
                                        cx.notify();
                                        return;
                                    }
                                    s.settings.sections.remove(i);
                                    s.edit_section(None, w, cx);
                                    s.arrange(cx);
                                })),
                        )
                    }),
            );
        let Some(i) = editing else {
            return panel.child(div().text_sm().text_color(cx.theme().muted_foreground)
                .child("Choose a unique name up to 40 characters. Sections can include both channels and DMs. Only you see them."));
        };
        let (mut chats, _) = self.visible(cx);
        chats.sort_by_cached_key(|&j| {
            self.chats[j]
                .display_name(self.username.as_deref())
                .to_lowercase()
        });
        panel = panel.child(
            div()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child("Filter chats in the sidebar. Pinned chats stay at the top until unpinned."),
        );
        if chats.is_empty() {
            return panel.child("No matching chats");
        }
        panel.child(
            uniform_list(
                "section-members",
                chats.len(),
                cx.processor(move |s, range: std::ops::Range<usize>, _, cx| {
                    chats[range]
                        .iter()
                        .map(|&j| {
                            let chat = &s.chats[j];
                            let name = chat.display_name(s.username.as_deref());
                            let id = chat.id.clone();
                            let current = s.settings.personal(&id);
                            let label = match current {
                                Some(old) if old == i => "Remove",
                                Some(_) => "Move here",
                                None => "Add",
                            };
                            div()
                                .flex()
                                .items_center()
                                .gap_2()
                                .h(px(42.))
                                .child(div().flex_1().min_w_0().truncate().child(name))
                                .when_some(current, |row, old| {
                                    row.child(
                                        div()
                                            .max_w(relative(0.3))
                                            .truncate()
                                            .text_xs()
                                            .text_color(cx.theme().muted_foreground)
                                            .child(s.settings.sections[old].name.clone()),
                                    )
                                })
                                .child(
                                    Button::new(SharedString::from(format!("member-{id}")))
                                        .small()
                                        .label(label)
                                        .on_click(cx.listener(move |s, _, _, cx| {
                                            s.settings.toggle_member(i, id.clone());
                                            s.arrange(cx);
                                        })),
                                )
                        })
                        .collect::<Vec<_>>()
                }),
            )
            .flex_1()
            .min_h_0(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::{AppContext, Inbox, Section, Settings, TestAppContext, px, size};
    use crate::{init, preview};
    use gpui_kit::{base::Root, test::TestWindowExt};

    #[test]
    fn sections_survive_restart_and_keep_pins_first() {
        let mut settings = Settings::default();
        for name in ["Team", "Release"] {
            settings.sections.push(Section {
                name: name.into(),
                ..Default::default()
            });
        }
        for id in ["api", "dm-2", "builds"] {
            settings.toggle_member(0, id.into());
        }
        settings.toggle_member(1, "api".into());
        settings.sections[0].collapsed = true;
        settings.pins.push("builds".into());
        let settings: Settings =
            serde_json::from_slice(&serde_json::to_vec(&settings).unwrap()).unwrap();
        let mut chats = preview::conversations();
        settings.arrange(&mut chats, None);
        assert_eq!(
            chats.iter().map(|c| c.id.as_str()).collect::<Vec<_>>(),
            ["builds", "dm-2", "api", "dm-1"]
        );
        assert!(!settings.collapsed(&chats[0]));
        assert!(settings.collapsed(&chats[1]));
        assert!(!settings.sections[0].chats.contains("api"));
    }

    #[gpui_kit::test]
    fn manage_collapse_search_and_dissolve(cx: &mut TestAppContext) {
        cx.update(init);
        let mut view = None;
        let window = cx.open_window(size(px(940.), px(760.)), |w, cx| {
            let inbox = cx.new(|cx| Inbox::new(preview::conversations(), w, cx));
            view = Some(inbox.clone());
            Root::new(inbox, w, cx)
        });
        let view = view.unwrap();
        cx.update_window(window.into(), |_, w, cx| {
            w.render_frame(cx);
            w.click("sections", cx);
            w.input("Release", cx);
        })
        .unwrap();
        cx.update_window(window.into(), |_, w, cx| {
            w.render_frame(cx);
            w.click("save-section", cx);
            w.press(
                if cfg!(target_os = "macos") {
                    "cmd-k"
                } else {
                    "ctrl-k"
                },
                cx,
            );
            assert!(w.try_find("section-name").is_some());
            w.click("member-api", cx);
            w.click("member-dm-1", cx);
            w.click("close-panel", cx);
            assert_eq!(w.find(("section", 0usize)).label(), Some("Release"));
            w.click(("section", 0usize), cx);
            assert!(w.try_find("dm-1").is_none());
            w.press("ctrl-tab", cx);
            assert_eq!(w.find("thread").label(), Some("forge #builds"));
            w.press("ctrl-shift-tab", cx);
            assert_eq!(w.find("thread").label(), Some("eli"));
            w.click("search", cx);
            w.input("maya", cx);
        })
        .unwrap();
        cx.update_window(window.into(), |_, w, cx| {
            w.render_frame(cx);
            w.click("dm-1", cx);
            assert!(!view.read(cx).settings.sections[0].collapsed);
            w.click("sections", cx);
            w.click(("edit-section", 0usize), cx);
            w.click("remove-section", cx);
            assert_eq!(view.read(cx).settings.sections.len(), 1);
            w.click("remove-section", cx);
            w.click("close-panel", cx);
            assert!(w.find("Channels").visible() && w.find("Direct messages").visible());
            assert!(view.read(cx).settings.sections.is_empty());
            assert_eq!(view.read(cx).chats.len(), 4);
        })
        .unwrap();
    }
}
