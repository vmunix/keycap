use super::*;
use crate::chat::Goal;
use crate::settings::{ChatOrder, Grouping};
use gpui_kit::component::Disableable;
mod preferences;
pub(super) use preferences::FontPicker;

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Panel {
    Commands,
    Settings,
    Sections,
    Feeds,
    Attention,
    Find,
}

#[derive(Clone, Copy)]
enum Command {
    Switch,
    Search,
    Preferences,
    Sections,
    Feeds,
    Attention,
    Latest,
    Unread,
    Older,
    Refresh,
    Next,
    Previous,
    Pin,
    Group(Grouping),
    Sort(ChatOrder),
}

const COMMANDS: &[(Command, &str)] = &[
    (Command::Switch, "Switch conversation"),
    (Command::Search, "Find a message"),
    (Command::Latest, "Jump to latest message"),
    (Command::Unread, "Jump to first unread"),
    (Command::Older, "Load older messages"),
    (Command::Next, "Next conversation"),
    (Command::Previous, "Previous conversation"),
    (Command::Preferences, "Preferences and capabilities"),
    (Command::Attention, "Needs me · mentions and replies"),
    (Command::Feeds, "Manage quiet feeds"),
    (Command::Sections, "Organize personal sections"),
    (Command::Refresh, "Refresh inbox and thread"),
    (Command::Pin, "Pin or unpin conversation"),
    (Command::Sort(ChatOrder::Recent), "Sort by recent activity"),
    (Command::Sort(ChatOrder::Unread), "Sort unread first"),
    (
        Command::Sort(ChatOrder::Alphabetical),
        "Sort alphabetically",
    ),
    (
        Command::Group(Grouping::ChannelsFirst),
        "Group channels first",
    ),
    (Command::Group(Grouping::DmsFirst), "Group DMs first"),
    (
        Command::Group(Grouping::Combined),
        "Combine channels and DMs",
    ),
];

impl Inbox {
    pub(super) fn tool_input(
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> (Entity<InputState>, Subscription) {
        let input = cx.new(|cx| InputState::new(window, cx));
        let events = cx.subscribe_in(&input, window, |inbox, _, event, window, cx| match event {
            InputEvent::Change => {
                if inbox.panel == Some(Panel::Commands) {
                    inbox.command_index = 0;
                    inbox.commands_scroll.scroll_to_item(0);
                }
                if inbox.panel == Some(Panel::Find) {
                    inbox.cancel_seek(cx);
                    inbox.find_hit = None;
                    inbox.update_hits(cx);
                    inbox.find_next(false, cx);
                }
                cx.notify();
            }
            InputEvent::PressEnter { shift, .. } => match inbox.panel {
                Some(Panel::Find) => inbox.find_next(*shift, cx),
                Some(Panel::Commands) => {
                    if let Some((cmd, _)) = inbox.commands(cx).nth(inbox.command_index) {
                        inbox.execute(cmd, window, cx)
                    }
                }
                Some(Panel::Feeds) => inbox.save_bots(cx),
                Some(Panel::Attention) => {}
                Some(Panel::Sections) => inbox.save_section(window, cx),
                Some(Panel::Settings) => inbox.apply_repository(cx),
                None => {}
            },
            _ => {}
        });
        (input, events)
    }

    pub(super) fn show_panel(&mut self, panel: Panel, window: &mut Window, cx: &mut Context<Self>) {
        self.picker = None;
        if self.panel == Some(panel) {
            if panel == Panel::Find {
                self.tool_input.read(cx).focus_handle(cx).focus(window, cx);
                return;
            }
            self.close_panel(window, cx);
            return;
        }
        if panel == Panel::Find {
            let Some(chat) = self.active_chat(cx) else {
                return;
            };
            if self.selected.as_ref() != Some(&chat.id) {
                self.open(chat.id.clone(), cx);
            }
        }
        self.cancel_seek(cx);
        if panel != Panel::Find
            && let Some(video) = &self.video
        {
            video.pause(cx);
        }
        self.panel = Some(panel);
        self.editing_section = None;
        self.find_hits.clear();
        self.command_index = 0;
        self.commands_scroll.scroll_to_item(0);
        self.find_hit = None;
        let value = if panel == Panel::Settings {
            self.settings.repository.clone()
        } else if panel == Panel::Feeds {
            self.settings
                .bots
                .iter()
                .cloned()
                .collect::<Vec<_>>()
                .join(", ")
        } else {
            String::new()
        };
        let placeholder = match panel {
            Panel::Find => "Find in loaded messages",
            Panel::Commands => "Filter commands",
            Panel::Settings => "owner/repo",
            Panel::Sections => "Section name",
            Panel::Feeds => "Automated usernames, separated by commas",
            Panel::Attention => "",
        };
        self.tool_input.update(cx, |input, cx| {
            input.set_placeholder(placeholder, window, cx);
            input.set_value(value, window, cx);
        });
        if panel == Panel::Settings {
            if self.settings_error != Some(crate::settings::SAVE_ERROR) {
                self.settings_error = self
                    .settings
                    .read_only
                    .then_some(crate::settings::SAVE_ERROR);
            }
            self.open_font_picker(window, cx);
            self.focus.focus(window, cx)
        } else if panel == Panel::Attention {
            self.focus.focus(window, cx);
            self.load_summaries(cx);
        } else if panel == Panel::Feeds {
            self.search.read(cx).focus_handle(cx).focus(window, cx)
        } else {
            self.tool_input.read(cx).focus_handle(cx).focus(window, cx)
        }
        cx.notify();
    }

    pub(super) fn close_panel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.cancel_seek(cx);
        self.panel = None;
        if self.settings_error != Some(crate::settings::SAVE_ERROR) {
            self.settings_error = self
                .settings
                .read_only
                .then_some(crate::settings::SAVE_ERROR);
        }
        self.find_hit = None;
        self.focus.focus(window, cx);
        cx.notify();
    }

    pub(super) fn close_button(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        Button::new("close-panel")
            .small()
            .ghost()
            .label("Close")
            .on_click(cx.listener(|s, _, w, cx| s.close_panel(w, cx)))
    }

    fn commands(&self, cx: &App) -> impl Iterator<Item = (Command, &'static str)> + use<> {
        let q = self.tool_input.read(cx).value().trim().to_lowercase();
        let active = self.showing_thread(cx);
        COMMANDS.iter().copied().filter(move |(cmd, name)| {
            (active
                || !matches!(
                    cmd,
                    Command::Latest
                        | Command::Unread
                        | Command::Older
                        | Command::Pin
                        | Command::Search
                ))
                && name.to_lowercase().contains(&q)
        })
    }

    pub(super) fn move_command(&mut self, up: bool, cx: &mut Context<Self>) {
        let n = self.commands(cx).count();
        if n > 0 {
            self.command_index = (self.command_index + if up { n - 1 } else { 1 }) % n;
            self.commands_scroll.scroll_to_item(self.command_index);
            cx.notify();
        }
    }

    fn execute(&mut self, cmd: Command, window: &mut Window, cx: &mut Context<Self>) {
        self.close_panel(window, cx);
        match cmd {
            Command::Pin => {
                if let Some(chat) = self.active_chat(cx) {
                    self.toggle_pin(&chat.id.clone(), cx);
                }
            }
            Command::Group(grouping) => {
                self.settings.grouping = grouping;
                self.arrange(cx);
            }
            Command::Sort(order) => {
                self.settings.order = order;
                self.arrange(cx);
            }
            Command::Attention => self.show_panel(Panel::Attention, window, cx),
            Command::Feeds => self.show_panel(Panel::Feeds, window, cx),
            Command::Sections => self.show_panel(Panel::Sections, window, cx),
            Command::Preferences => self.show_panel(Panel::Settings, window, cx),
            Command::Search => self.show_panel(Panel::Find, window, cx),
            Command::Latest => self.jump_latest(cx),
            Command::Unread => {
                if let Some(chat) = self.active_chat(cx) {
                    if chat.messages.is_empty() {
                        return;
                    }
                    let read = self.timeline.read_boundary(chat);
                    let index = chat.messages.partition_point(|m| m.id <= read);
                    if index == 0
                        && self.timeline.next.is_some()
                        && chat
                            .messages
                            .first()
                            .is_some_and(|m| m.id > read.saturating_add(1))
                    {
                        self.load_older(Some(Goal::Through(read)), cx);
                        return;
                    }
                    if index >= chat.messages.len() {
                        self.jump_latest(cx);
                        return;
                    }
                    self.preview_scroll.scroll_to_item(index);
                    self.history.scroll_to(ListOffset {
                        item_ix: self.timeline.galleries.row(index),
                        offset_in_item: px(0.),
                    });
                }
            }
            Command::Older => self.older(cx),
            Command::Refresh => self.refresh(&Refresh, window, cx),
            Command::Next | Command::Previous => {
                self.step(matches!(cmd, Command::Previous), window, cx)
            }
            Command::Switch => self.search.read(cx).focus_handle(cx).focus(window, cx),
        }
    }

    pub(super) fn showing_thread(&self, cx: &App) -> bool {
        self.active_chat(cx).is_some_and(|chat| {
            self.selected.as_ref() == Some(&chat.id) || matches!(self.status, Status::Preview)
        })
    }

    pub(super) fn jump_latest(&mut self, cx: &mut Context<Self>) {
        if !self.showing_thread(cx) {
            return;
        }
        self.cancel_seek(cx);
        if let Some(id) = &self.selected {
            self.timeline.positions.remove(id);
        }
        self.history.set_follow_mode(FollowMode::Tail);
        self.preview_scroll.scroll_to_bottom();
        self.find_hit = None;
        cx.notify();
    }

    pub(super) fn command_palette(&self, cx: &Context<Self>) -> impl IntoElement {
        div()
            .id("palette")
            .flex_1()
            .p_5()
            .flex()
            .flex_col()
            .child(
                div()
                    .mb_3()
                    .flex()
                    .justify_between()
                    .child("Commands")
                    .child(self.close_button(cx)),
            )
            .child(
                Input::new(&self.tool_input)
                    .id("command-query")
                    .aria_label("Filter commands"),
            )
            .child(
                div()
                    .id("command-results")
                    .flex_1()
                    .track_scroll(&self.commands_scroll)
                    .overflow_y_scroll()
                    .children(self.commands(cx).enumerate().map(|(i, (cmd, label))| {
                        div()
                            .id(("command", i))
                            .role(Role::Button)
                            .aria_selected(i == self.command_index)
                            .test_support()
                            .aria_label(label)
                            .mt_1()
                            .p_2()
                            .rounded_md()
                            .when(i == self.command_index, |row| row.bg(cx.theme().accent))
                            .hover(|s| s.bg(cx.theme().muted))
                            .cursor_pointer()
                            .child(label)
                            .on_click(cx.listener(move |s, _, w, cx| s.execute(cmd, w, cx)))
                    })),
            )
            .when(self.commands(cx).next().is_none(), |v| {
                v.child("No matching commands")
            })
    }

    // Rebuild when the query or messages change, never during paint.
    pub(super) fn update_hits(&mut self, cx: &App) {
        self.find_hits.clear();
        let selected = self.find_hit.take();
        if self.panel != Some(Panel::Find) {
            return;
        }
        let text = self.tool_input.read(cx).value().trim().to_lowercase();
        if text.is_empty() {
            return;
        }
        if let Some(chat) = self.active_chat(cx) {
            let goal = Goal::Find(text);
            let hits: Vec<_> = chat
                .messages
                .iter()
                .enumerate()
                .filter_map(|(i, m)| goal.reached(m).then_some(i))
                .collect();
            self.find_hit = selected.filter(|id| hits.iter().any(|&i| chat.messages[i].id == *id));
            self.find_hits = hits;
        }
    }

    fn hit_index(&self, chat: &Conversation) -> Option<usize> {
        let id = self.find_hit?;
        // Hits follow the thread's ascending message IDs.
        self.find_hits
            .binary_search_by_key(&id, |&i| chat.messages[i].id)
            .ok()
    }

    fn find_next(&mut self, backwards: bool, cx: &mut Context<Self>) {
        let Some(chat) = self.active_chat(cx) else {
            return;
        };
        let hits = &self.find_hits;
        if hits.is_empty() {
            self.find_hit = None;
            cx.notify();
            return;
        }
        let index = match self.hit_index(chat) {
            None => hits.len() - 1,
            Some(i) if backwards => (i + 1) % hits.len(),
            Some(i) => (i + hits.len() - 1) % hits.len(),
        };
        let i = hits[index];
        let row = self.timeline.galleries.row(i);
        self.find_hit = Some(chat.messages[i].id);
        if matches!(self.status, Status::Preview) {
            self.preview_scroll.scroll_to_item(i);
        }
        self.history.scroll_to(ListOffset {
            item_ix: row,
            offset_in_item: px(0.),
        });
        cx.notify();
    }

    pub(super) fn find_bar(&self, chat: &Conversation, cx: &Context<Self>) -> impl IntoElement {
        let count = self.find_hits.len();
        let searching = !self.tool_input.read(cx).value().trim().is_empty();
        div()
            .flex()
            .items_center()
            .gap_2()
            .px_4()
            .py_2()
            .bg(cx.theme().muted)
            .child(
                div().flex_1().min_w_0().child(
                    Input::new(&self.tool_input)
                        .id("find-query")
                        .aria_label("Find in loaded messages"),
                ),
            )
            .when(searching, |bar| {
                let status = match self.hit_index(chat) {
                    Some(i) => format!("{} of {count}", i + 1),
                    None if count == 0 => "No matches".to_owned(),
                    None if count == 1 => "1 match".to_owned(),
                    None => format!("{count} matches"),
                };
                bar.child(
                    div()
                        .id("find-status")
                        .role(Role::Status)
                        .test_support()
                        .aria_label(status.clone())
                        .text_xs()
                        .child(status),
                )
            })
            .when(self.timeline.next.is_some() && searching, |v| {
                v.child(
                    Button::new("search-older")
                        .small()
                        .label(if self.timeline.seek.is_some() {
                            "Stop"
                        } else {
                            "Search older"
                        })
                        .on_click(cx.listener(|s, _, _, cx| {
                            if s.timeline.seek.is_some() {
                                s.cancel_seek(cx);
                            } else {
                                let q = s.tool_input.read(cx).value().trim().to_lowercase();
                                s.load_older(Some(Goal::Find(q)), cx);
                            }
                        })),
                )
            })
            .child(
                Button::new("prev-hit")
                    .small()
                    .disabled(count == 0)
                    .accessibility_label("Older match")
                    .label("↑")
                    .tooltip("Older match")
                    .on_click(cx.listener(|s, _, _, cx| s.find_next(false, cx))),
            )
            .child(
                Button::new("next-hit")
                    .small()
                    .disabled(count == 0)
                    .accessibility_label("Newer match")
                    .label("↓")
                    .tooltip("Newer match")
                    .on_click(cx.listener(|s, _, _, cx| s.find_next(true, cx))),
            )
            .child(self.close_button(cx))
    }
}

#[cfg(test)]
mod tests {
    use super::{Inbox, Panel};
    use crate::{init, preview};
    use gpui_kit::{AppContext, TestAppContext, base::Root, px, size, test::TestWindowExt};

    #[gpui_kit::test]
    fn command_keys_search_and_settings(cx: &mut TestAppContext) {
        cx.update(init);
        let mut entity = None;
        let window = cx.open_window(size(px(940.), px(620.)), |window, cx| {
            let view = cx.new(|cx| Inbox::new(preview::conversations(), window, cx));
            entity = Some(view.clone());
            Root::new(view, window, cx)
        });
        let entity = entity.unwrap();
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            window.press(
                if cfg!(target_os = "macos") {
                    "cmd-shift-p"
                } else {
                    "ctrl-shift-p"
                },
                cx,
            );
            assert!(window.try_find("command-query").is_some());
            assert_eq!(window.find(("command", 0usize)).selected(), Some(true));
            window.press("down", cx);
            window.press("enter", cx);
        })
        .unwrap();
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            assert!(window.try_find("find-query").is_some());
            assert!(window.try_find("find-status").is_none());
            assert_eq!(window.find("prev-hit").disabled(), Some(true));
            window.input("PAGE", cx);
        })
        .unwrap();
        cx.update_window(window.into(), |_, window, cx| {
            assert_eq!(entity.read(cx).find_hits, [1, 2, 3]);
            assert_eq!(entity.read(cx).find_hit, Some(4));
            assert_eq!(window.find("find-status").label(), Some("3 of 3"));
            window.press("enter", cx);
        })
        .unwrap();
        cx.update_window(window.into(), |_, window, cx| {
            assert_eq!(entity.read(cx).find_hit, Some(3));
            assert_eq!(window.find("find-status").label(), Some("2 of 3"));
            entity.update(cx, |inbox, cx| {
                inbox.chats[0].messages[2].body = "edited".into();
                inbox.update_hits(cx);
                assert_eq!(inbox.find_hits, [1, 3]);
                assert_eq!(inbox.find_hit, None);
            });
            window.render_frame(cx);
            assert_eq!(window.find("find-status").label(), Some("2 matches"));
            entity.update(cx, |inbox, cx| {
                inbox.chats[0].messages.truncate(2);
                inbox.update_hits(cx);
            });
            window.render_frame(cx);
            assert_eq!(window.find("find-status").label(), Some("1 match"));
            window.input("xyz", cx);
        })
        .unwrap();
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            assert_eq!(window.find("find-status").label(), Some("No matches"));
            assert_eq!(window.find("next-hit").disabled(), Some(true));
            // Pressing Find again while Find is open keeps it open instead of closing.
            window.press(
                if cfg!(target_os = "macos") {
                    "cmd-f"
                } else {
                    "ctrl-f"
                },
                cx,
            );
            assert!(matches!(entity.read(cx).panel, Some(Panel::Find)));
            window.press("escape", cx);
            assert!(entity.read(cx).panel.is_none());
            window.click("settings", cx);
            assert!(matches!(entity.read(cx).panel, Some(Panel::Settings)));
            assert_eq!(
                window.find("Compact spacing").label(),
                Some("Compact spacing")
            );
            window.click("Compact spacing", cx);
            assert!(entity.read(cx).settings.compact);
            // Invalid repository error clears when Preferences closes.
            entity.update(cx, |inbox, cx| {
                inbox
                    .tool_input
                    .update(cx, |input, cx| input.set_value("bad repo", window, cx));
                inbox.apply_repository(cx);
                assert!(inbox.settings_error.is_some());
            });
            window.click("close-panel", cx);
            assert!(entity.read(cx).settings_error.is_none());
            assert!(window.try_find("thread").is_some());
        })
        .unwrap();
    }
}
