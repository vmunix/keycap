use super::*;
use crate::chat::Goal;
use crate::settings::{ChatOrder, Grouping};
use gpui_kit::component::Disableable;
mod preferences;
pub(super) use preferences::FontPicker;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum PanelKind {
    Commands,
    Settings,
    Sections,
    Feeds,
    Attention,
    Find,
}

pub(super) enum Panel {
    Commands {
        index: usize,
        scroll: ScrollHandle,
    },
    Settings,
    Sections {
        editing: Option<usize>,
        confirm_dissolve: bool,
    },
    Feeds,
    Attention,
    Find {
        hits: Vec<usize>,
    },
}

impl Panel {
    pub(super) fn kind(&self) -> PanelKind {
        match self {
            Self::Commands { .. } => PanelKind::Commands,
            Self::Settings => PanelKind::Settings,
            Self::Sections { .. } => PanelKind::Sections,
            Self::Feeds => PanelKind::Feeds,
            Self::Attention => PanelKind::Attention,
            Self::Find { .. } => PanelKind::Find,
        }
    }

    pub(super) fn open(kind: PanelKind) -> Self {
        match kind {
            PanelKind::Commands => Self::Commands {
                index: 0,
                scroll: ScrollHandle::new(),
            },
            PanelKind::Settings => Self::Settings,
            PanelKind::Sections => Self::Sections {
                editing: None,
                confirm_dissolve: false,
            },
            PanelKind::Feeds => Self::Feeds,
            PanelKind::Attention => Self::Attention,
            PanelKind::Find => Self::Find { hits: Vec::new() },
        }
    }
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
    MarkRead,
    MarkUnread,
    Older,
    Refresh,
    NextUnread,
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
    (Command::MarkRead, "Mark conversation as read"),
    (Command::MarkUnread, "Mark conversation as unread"),
    (Command::Older, "Load older messages"),
    (Command::NextUnread, "Next unread conversation"),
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

fn command_shortcut(cmd: Command) -> Option<&'static str> {
    let mac = cfg!(target_os = "macos");
    Some(match cmd {
        Command::Switch => {
            if mac {
                "⌘K"
            } else {
                "Ctrl+K"
            }
        }
        Command::Search => {
            if mac {
                "⌘F"
            } else {
                "Ctrl+F"
            }
        }
        Command::Latest => {
            if mac {
                "⌘End"
            } else {
                "Ctrl+End"
            }
        }
        Command::NextUnread => "Alt+Shift+↓",
        Command::Next => "Ctrl+Tab",
        Command::Previous => "Ctrl+Shift+Tab",
        Command::Preferences => {
            if mac {
                "⌘,"
            } else {
                "Ctrl+,"
            }
        }
        Command::Attention => {
            if mac {
                "⌘Shift+I"
            } else {
                "Ctrl+Shift+I"
            }
        }
        Command::Refresh => {
            if mac {
                "⌘R"
            } else {
                "Ctrl+R"
            }
        }
        _ => return None,
    })
}

impl Inbox {
    pub(super) fn tool_input(
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> (Entity<InputState>, Subscription) {
        let input = cx.new(|cx| InputState::new(window, cx));
        let events = cx.subscribe_in(&input, window, |inbox, _, event, window, cx| match event {
            InputEvent::Change => {
                if let Some(Panel::Commands { index, scroll }) = &mut inbox.panel {
                    *index = 0;
                    scroll.scroll_to_item(0);
                }
                if inbox.panel_is(PanelKind::Find) {
                    inbox.cancel_seek(cx);
                    inbox.find_hit = None;
                    inbox.update_hits(cx);
                    inbox.find_next(false, cx);
                }
                cx.notify();
            }
            InputEvent::PressEnter { shift, .. } => match &inbox.panel {
                Some(Panel::Find { .. }) => inbox.find_next(*shift, cx),
                Some(Panel::Commands { index, .. }) => {
                    let i = *index;
                    if let Some((cmd, _)) = inbox.commands(cx).nth(i) {
                        inbox.execute(cmd, window, cx)
                    }
                }
                Some(Panel::Feeds) => inbox.save_bots(cx),
                Some(Panel::Attention) => {}
                Some(Panel::Sections { .. }) => inbox.save_section(window, cx),
                Some(Panel::Settings) => inbox.apply_repository(cx),
                None => {}
            },
            _ => {}
        });
        (input, events)
    }

    pub(super) fn panel_is(&self, kind: PanelKind) -> bool {
        self.panel.as_ref().is_some_and(|p| p.kind() == kind)
    }

    pub(super) fn show_panel(
        &mut self,
        panel: PanelKind,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.picker = None;
        if self.panel_is(panel) {
            if panel == PanelKind::Find {
                self.tool_input.read(cx).focus_handle(cx).focus(window, cx);
                return;
            }
            self.close_panel(window, cx);
            return;
        }
        if panel == PanelKind::Find {
            let Some(chat) = self.active_chat(cx) else {
                return;
            };
            if self.selected.as_ref() != Some(&chat.id) {
                self.open(chat.id.clone(), cx);
            }
        }
        self.cancel_seek(cx);
        if panel != PanelKind::Find
            && let Some(video) = &self.video
        {
            video.pause(cx);
        }
        self.panel = Some(Panel::open(panel));
        self.find_hit = None;
        let value = if panel == PanelKind::Settings {
            self.settings.repository.clone()
        } else if panel == PanelKind::Feeds {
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
            PanelKind::Find => "Find in loaded messages",
            PanelKind::Commands => "Filter commands",
            PanelKind::Settings => "owner/repo",
            PanelKind::Sections => "Section name",
            PanelKind::Feeds => "Automated usernames, separated by commas",
            PanelKind::Attention => "",
        };
        self.tool_input.update(cx, |input, cx| {
            input.set_placeholder(placeholder, window, cx);
            input.set_value(value, window, cx);
        });
        if panel == PanelKind::Settings {
            if self.settings_error != Some(crate::settings::SAVE_ERROR) {
                self.settings_error = self
                    .settings
                    .read_only
                    .then_some(crate::settings::SAVE_ERROR);
            }
            self.open_font_picker(window, cx);
            self.focus.focus(window, cx)
        } else if panel == PanelKind::Attention {
            self.attention.selected = self
                .attention_items()
                .first()
                .map(|(_, id, key, _)| (id.clone(), *key));
            self.focus.focus(window, cx);
            self.load_summaries(cx);
        } else if panel == PanelKind::Feeds {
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
        let words: Vec<String> = q.split_whitespace().map(str::to_owned).collect();
        let active = self.showing_thread(cx);
        let live = self.has_composer();
        COMMANDS.iter().copied().filter(move |(cmd, name)| {
            (active
                || !matches!(
                    cmd,
                    Command::Latest
                        | Command::Unread
                        | Command::MarkRead
                        | Command::MarkUnread
                        | Command::Older
                        | Command::Pin
                        | Command::Search
                ))
                && (live || !matches!(cmd, Command::MarkRead | Command::MarkUnread))
                && {
                    let lower = name.to_lowercase();
                    words.iter().all(|w| lower.contains(w))
                }
        })
    }

    pub(super) fn move_command(&mut self, up: bool, cx: &mut Context<Self>) {
        let n = self.commands(cx).count();
        if n > 0
            && let Some(Panel::Commands { index, scroll }) = &mut self.panel
        {
            *index = (*index + if up { n - 1 } else { 1 }) % n;
            scroll.scroll_to_item(*index);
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
            Command::Attention => self.show_panel(PanelKind::Attention, window, cx),
            Command::Feeds => self.show_panel(PanelKind::Feeds, window, cx),
            Command::Sections => self.show_panel(PanelKind::Sections, window, cx),
            Command::Preferences => self.show_panel(PanelKind::Settings, window, cx),
            Command::Search => self.show_panel(PanelKind::Find, window, cx),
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
            Command::MarkRead => self.mark_chat_read(cx),
            Command::MarkUnread => self.mark_chat_unread(cx),
            Command::Older => self.older(cx),
            Command::Refresh => self.refresh(&Refresh, window, cx),
            Command::NextUnread => self.step_unread(window, cx),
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
        let Some(Panel::Commands { index, scroll }) = &self.panel else {
            unreachable!("command palette rendered only when Panel::Commands is active");
        };
        let command_index = *index;
        let theme = cx.theme();
        div()
            .id("palette-backdrop")
            .occlude()
            .absolute()
            .inset_0()
            .flex()
            .justify_center()
            .items_start()
            .pt(px(56.))
            .px_4()
            .bg(gpui_kit::black().opacity(0.35))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|s, _, w, cx| s.close_panel(w, cx)),
            )
            .child(
                div()
                    .id("palette")
                    .test_support()
                    .w(px(480.))
                    .max_w_full()
                    .max_h(px(420.))
                    .p_4()
                    .flex()
                    .flex_col()
                    .bg(theme.popover)
                    .text_color(theme.popover_foreground)
                    .border_1()
                    .border_color(theme.border)
                    .rounded_lg()
                    .shadow_lg()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(
                        div()
                            .mb_2()
                            .flex()
                            .items_center()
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
                            .min_h_0()
                            .mt_2()
                            .track_scroll(scroll)
                            .overflow_y_scroll()
                            .children(self.commands(cx).enumerate().map(|(i, (cmd, label))| {
                                div()
                                    .id(("command", i))
                                    .role(Role::Button)
                                    .aria_selected(i == command_index)
                                    .test_support()
                                    .aria_label(label)
                                    .mt_1()
                                    .p_2()
                                    .rounded_md()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap_2()
                                    .when(i == command_index, |row| row.bg(cx.theme().accent))
                                    .hover(|s| s.bg(cx.theme().muted))
                                    .cursor_pointer()
                                    .child(div().flex_1().truncate().child(label))
                                    .when_some(command_shortcut(cmd), |row, keys| {
                                        row.child(
                                            div()
                                                .flex_shrink_0()
                                                .text_xs()
                                                .text_color(cx.theme().muted_foreground)
                                                .child(keys),
                                        )
                                    })
                                    .on_click(cx.listener(move |s, _, w, cx| s.execute(cmd, w, cx)))
                            })),
                    )
                    .when(self.commands(cx).next().is_none(), |v| {
                        v.child(
                            div()
                                .py_2()
                                .text_xs()
                                .text_color(theme.muted_foreground)
                                .child("No matching commands"),
                        )
                    }),
            )
    }

    pub(super) fn find_hits(&self) -> &[usize] {
        match &self.panel {
            Some(Panel::Find { hits }) => hits,
            _ => &[],
        }
    }

    // Rebuild when the query or messages change, never during paint.
    pub(super) fn update_hits(&mut self, cx: &App) {
        let selected = self.find_hit.take();
        if !self.panel_is(PanelKind::Find) {
            return;
        }
        let text = self.tool_input.read(cx).value().trim().to_lowercase();
        let next_hits = if text.is_empty() {
            Vec::new()
        } else if let Some(chat) = self.active_chat(cx) {
            let goal = Goal::Find(text);
            let hits: Vec<_> = chat
                .messages
                .iter()
                .enumerate()
                .filter_map(|(i, m)| goal.reached(m).then_some(i))
                .collect();
            self.find_hit = selected.filter(|id| hits.iter().any(|&i| chat.messages[i].id == *id));
            hits
        } else {
            Vec::new()
        };
        if let Some(Panel::Find { hits }) = &mut self.panel {
            *hits = next_hits;
        }
    }

    fn hit_index(&self, chat: &Conversation) -> Option<usize> {
        let id = self.find_hit?;
        // Hits follow the thread's ascending message IDs.
        self.find_hits()
            .binary_search_by_key(&id, |&i| chat.messages[i].id)
            .ok()
    }

    pub(super) fn find_next(&mut self, backwards: bool, cx: &mut Context<Self>) {
        let Some(chat) = self.active_chat(cx) else {
            return;
        };
        let hits = self.find_hits();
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
        let count = self.find_hits().len();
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
    use super::{Inbox, PanelKind};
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
            assert_eq!(entity.read(cx).find_hits(), [1, 2, 3]);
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
                assert_eq!(inbox.find_hits(), [1, 3]);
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
            assert!(entity.read(cx).panel_is(PanelKind::Find));
            window.press("escape", cx);
            assert!(entity.read(cx).panel.is_none());
            window.click("settings", cx);
            assert!(entity.read(cx).panel_is(PanelKind::Settings));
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

    #[gpui_kit::test]
    fn command_palette_multiword_overlay_and_find_shortcuts(cx: &mut TestAppContext) {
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
            // Overlay keeps thread mounted underneath.
            assert!(window.try_find("palette").is_some());
            assert!(window.try_find("thread").is_some());
            window.input("sort recent", cx);
        })
        .unwrap();
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            assert_eq!(
                window.find(("command", 0usize)).label(),
                Some("Sort by recent activity")
            );
            assert!(window.try_find(("command", 1usize)).is_none());
            window.press("escape", cx);
            assert!(entity.read(cx).panel.is_none());

            // Cmd+G / Cmd+Shift+G cycle matches in Find.
            window.press(
                if cfg!(target_os = "macos") {
                    "cmd-f"
                } else {
                    "ctrl-f"
                },
                cx,
            );
            window.input("page", cx);
        })
        .unwrap();
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            assert_eq!(entity.read(cx).find_hit, Some(4));
            window.press(
                if cfg!(target_os = "macos") {
                    "cmd-g"
                } else {
                    "ctrl-g"
                },
                cx,
            );
            assert_eq!(entity.read(cx).find_hit, Some(3));
            window.press(
                if cfg!(target_os = "macos") {
                    "cmd-shift-g"
                } else {
                    "ctrl-shift-g"
                },
                cx,
            );
            assert_eq!(entity.read(cx).find_hit, Some(4));
        })
        .unwrap();
    }
}
