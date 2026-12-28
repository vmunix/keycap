//! Personal sections belong to this installation. Keybase membership never changes.
use super::sidebar::Group;
use super::*;
use crate::settings::Section;
use gpui_kit::component::{Disableable, Selectable};

impl Settings {
    pub(super) fn personal(&self, id: &str) -> Option<usize> {
        self.sections
            .iter()
            .position(|section| section.chats.contains(id))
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
        group: Group,
        unread: usize,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let (id, name, hidden) = match group {
            Group::Personal(i) => (
                ElementId::from(("section", i)),
                self.settings.sections[i].name.clone(),
                self.settings.sections[i].collapsed,
            ),
            Group::Feeds => (
                ElementId::from("feeds-heading"),
                "Quiet feeds".into(),
                self.settings.feeds_collapsed,
            ),
            _ => unreachable!(),
        };
        let searching = !self.search.read(cx).value().trim().is_empty();
        let collapsed = hidden && !searching;
        div()
            .id(id)
            .test_support()
            .role(Role::Button)
            .aria_label(name.clone())
            .flex()
            .items_center()
            .gap_2()
            .w_full()
            .px_3()
            .py_2()
            .font_family(cx.theme().mono_font_family.clone())
            .text_xs()
            .font_weight(FontWeight::SEMIBOLD)
            .when(!searching, |row| {
                row.cursor_pointer()
                    .hover(|s| s.bg(cx.theme().sidebar_accent))
                    .on_click(cx.listener(move |s, _, _, cx| {
                        match group {
                            Group::Personal(i) => s.settings.sections[i].collapsed = !hidden,
                            Group::Feeds => s.settings.feeds_collapsed = !hidden,
                            _ => unreachable!(),
                        }
                        s.persist_settings(cx);
                    }))
            })
            .child(if collapsed { "▸" } else { "▾" })
            .child(div().flex_1().truncate().child(name.to_uppercase()))
            .when(unread > 0, |row| {
                row.child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(format!("{unread} unread")),
                )
            })
    }

    fn section_state(&self) -> (Option<usize>, bool) {
        match self.panel {
            Some(Panel::Sections {
                editing,
                confirm_dissolve,
            }) => (editing, confirm_dissolve),
            _ => (None, false),
        }
    }

    fn edit_section(&mut self, index: Option<usize>, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(Panel::Sections {
            editing,
            confirm_dissolve,
        }) = &mut self.panel
        {
            *editing = index;
            *confirm_dissolve = false;
        }
        let name = index
            .map(|i| self.settings.sections[i].name.clone())
            .unwrap_or_default();
        self.tool_input
            .update(cx, |input, cx| input.set_value(name, window, cx));
        self.tool_input.read(cx).focus_handle(cx).focus(window, cx);
        cx.notify();
    }

    fn section_name(&self, cx: &App) -> Option<String> {
        let (editing, _) = self.section_state();
        let name = self.tool_input.read(cx).value().trim().to_owned();
        (!name.is_empty()
            && name.chars().count() <= 40
            && !self.settings.sections.iter().enumerate().any(|(i, s)| {
                if editing == Some(i) {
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
        if let Some(Panel::Sections {
            editing: Some(i),
            confirm_dissolve,
        }) = &mut self.panel
        {
            *confirm_dissolve = false;
            self.settings.sections[*i].name = name;
        } else {
            let index = self.settings.sections.len();
            self.settings.sections.push(Section {
                name,
                ..Default::default()
            });
            self.edit_section(Some(index), window, cx);
        }
        self.persist_settings(cx);
    }

    pub(super) fn section_editor(&self, cx: &Context<Self>) -> impl IntoElement {
        let (editing, confirm_dissolve) = self.section_state();
        let mut body = div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .p_4()
            .gap_2()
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
                                .label(if confirm_dissolve {
                                    "Confirm dissolve"
                                } else {
                                    "Dissolve"
                                })
                                .tooltip("Return these chats to their default groups")
                                .on_click(cx.listener(move |s, _, w, cx| {
                                    if let Some(Panel::Sections {
                                        confirm_dissolve, ..
                                    }) = &mut s.panel
                                        && !*confirm_dissolve
                                    {
                                        *confirm_dissolve = true;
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
        let shell = div().flex_1().min_w_0().flex().flex_col().child(
            super::top_rail(cx)
                .child(
                    self.titlebar_drag(
                        div()
                            .id("sections-header")
                            .h_full()
                            .flex()
                            .items_center()
                            .flex_1()
                            .min_w_0(),
                        cx,
                    )
                    .child(super::panel_label("Personal sections", cx)),
                )
                .child(self.close_button(cx)),
        );
        let Some(i) = editing else {
            return shell.child(body.child(div().text_sm().text_color(cx.theme().muted_foreground)
                .child("Choose a unique name up to 40 characters. Sections can include both channels and DMs. Only you see them.")));
        };
        body = body.child(
            div()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child("Filter chats in the sidebar. Pinned chats stay at the top until unpinned."),
        );
        shell.child(self.members(body, Some(i), cx))
    }

    pub(super) fn feed_editor(&self, cx: &Context<Self>) -> impl IntoElement {
        let body = div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .p_4()
            .gap_2()
            .child(div().text_sm().text_color(cx.theme().muted_foreground)
                .child("Quiet chats stay out of recent activity, unread counts and desktop alerts in Keycap. Pins and personal sections still apply. Filter chats in the sidebar."))
            .child(div().text_xs().child("Extra bot accounts · Needs me ignores their routine posts"))
            .child(div().flex().items_center().gap_2()
                .child(div().flex_1().min_w_0().child(Input::new(&self.tool_input).id("bots").aria_label("Automated usernames")))
                .child(Button::new("save-bots").small().label("Save").on_click(cx.listener(|s,_,_,cx|s.save_bots(cx)))));
        div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .child(
                super::top_rail(cx)
                    .child(
                        self.titlebar_drag(
                            div()
                                .id("feeds-header")
                                .h_full()
                                .flex()
                                .items_center()
                                .flex_1()
                                .min_w_0(),
                            cx,
                        )
                        .child(super::panel_label("Quiet feeds", cx)),
                    )
                    .child(self.close_button(cx)),
            )
            .child(self.members(body, None, cx))
    }

    pub(super) fn toggle_quiet(&mut self, id: &str, cx: &mut Context<Self>) {
        if !self.settings.quiet.remove(id) {
            self.settings.quiet.insert(id.to_owned());
            self.advance_notify_baseline(id);
        }
        self.arrange(cx);
        self.scan_attention(cx);
    }

    fn members(&self, panel: Div, section: Option<usize>, cx: &Context<Self>) -> Div {
        let (mut chats, _) = self.visible(cx);
        chats.sort_by_cached_key(|&j| {
            self.chats[j]
                .display_name(self.username.as_deref())
                .to_lowercase()
        });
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
                            let quiet = s.settings.quiet.contains(&id);
                            let label = match section {
                                None if quiet => "Restore activity",
                                None => "Make quiet",
                                Some(i) if current == Some(i) => "Remove",
                                Some(_) if current.is_some() => "Move here",
                                Some(_) => "Add",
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
                                        .on_click(cx.listener(move |s, _, _, cx| match section {
                                            Some(i) => {
                                                s.settings.toggle_member(i, id.clone());
                                                s.arrange(cx);
                                            }
                                            None => s.toggle_quiet(&id, cx),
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
            w.click("organize", cx);
            w.within("popup-menu").click(0usize, cx);
        })
        .unwrap();
        cx.update_window(window.into(), |_, w, cx| {
            w.render_frame(cx);
            assert!(w.try_find("popup-menu").is_none());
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
            w.click("organize", cx);
            w.within("popup-menu").click(0usize, cx);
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

    #[test]
    fn quiet_activity_keeps_read_state_and_sort_position() {
        let mut settings = Settings::default();
        settings.quiet.insert("builds".into());
        settings.sections.push(Section {
            name: "Project".into(),
            chats: ["api".into(), "builds".into()].into(),
            ..Default::default()
        });
        let mut chats = preview::conversations();
        chats[2].read = 0;
        chats[2].activity = i64::MAX;
        for order in [
            crate::settings::ChatOrder::Recent,
            crate::settings::ChatOrder::Unread,
        ] {
            settings.order = order;
            settings.arrange(&mut chats, None);
            assert_eq!(chats[0].id, "api");
            assert_eq!(chats[1].id, "builds");
            assert!(!settings.signals_unread(&chats[1]));
            assert_eq!(chats[1].read, 0);
        }
        settings.quiet.clear();
        assert!(settings.signals_unread(&chats[1]));
    }

    #[gpui_kit::test]
    fn quiet_feed_can_be_found_and_restored(cx: &mut TestAppContext) {
        cx.update(init);
        let mut view = None;
        let window = cx.open_window(size(px(940.), px(700.)), |w, cx| {
            let inbox = cx.new(|cx| Inbox::new(preview::conversations(), w, cx));
            view = Some(inbox.clone());
            Root::new(inbox, w, cx)
        });
        let view = view.unwrap();
        cx.update_window(window.into(), |_, w, cx| {
            w.render_frame(cx);
            w.click("organize", cx);
            w.within("popup-menu").click(1usize, cx);
            w.click("member-builds", cx);
            assert!(w.find("feeds-heading").visible());
            assert!(w.find("member-builds").visible());
            assert!(w.try_find("builds").is_none());
            w.click("close-panel", cx);
            w.click("search", cx);
            w.input("builds", cx);
        })
        .unwrap();
        cx.update_window(window.into(), |_, w, cx| {
            w.render_frame(cx);
            w.click("builds", cx);
            assert!(w.find("builds").visible());
            assert_eq!(w.find("thread").label(), Some("forge #builds"));
            w.click("organize", cx);
            w.within("popup-menu").click(1usize, cx);
            w.click("member-builds", cx);
            assert!(view.read(cx).settings.quiet.is_empty());
            assert!(w.try_find("feeds-heading").is_none());
            assert!(w.find("builds").visible());
        })
        .unwrap();
    }
}
