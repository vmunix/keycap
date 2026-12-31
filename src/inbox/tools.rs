use super::*;
use crate::chat::Goal;
use crate::settings::{ChatOrder, Grouping};
use gpui_kit::component::Disableable;
mod preferences;
pub(super) use preferences::SelectPicker;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum PanelKind {
    Commands,
    Settings,
    Sections,
    Feeds,
    Attention,
    CatchUp,
    Find,
    SearchInbox,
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
    CatchUp,
    Find {
        hits: Vec<usize>,
    },
    SearchInbox {
        query: String,
        hits: Vec<crate::rpc::SearchHit>,
        selected: usize,
        loading: bool,
        percent_indexed: Option<i32>,
        offline: bool,
        error: Option<&'static str>,
        scroll: ScrollHandle,
        _pending: Option<crate::worker::Pending>,
        _debounce: Option<Task<()>>,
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
            Self::CatchUp => PanelKind::CatchUp,
            Self::Find { .. } => PanelKind::Find,
            Self::SearchInbox { .. } => PanelKind::SearchInbox,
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
            PanelKind::CatchUp => Self::CatchUp,
            PanelKind::Find => Self::Find { hits: Vec::new() },
            PanelKind::SearchInbox => Self::SearchInbox {
                query: String::new(),
                hits: Vec::new(),
                selected: 0,
                loading: false,
                percent_indexed: None,
                offline: false,
                error: None,
                scroll: ScrollHandle::new(),
                _pending: None,
                _debounce: None,
            },
        }
    }
}

#[derive(Clone, Copy)]
enum Command {
    Back,
    Forward,
    Switch,
    Search,
    SearchInbox,
    ToggleSidebar,
    Details,
    PeopleOnly,
    Preferences,
    Sections,
    Feeds,
    Attention,
    CatchUp,
    Saved,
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
    (Command::SearchInbox, "Search across all conversations"),
    (Command::ToggleSidebar, "Toggle conversation sidebar"),
    (Command::Back, "Go back"),
    (Command::Forward, "Go forward"),
    (Command::Details, "Toggle conversation inspector"),
    (
        Command::PeopleOnly,
        "Toggle people only · hide routine bot posts",
    ),
    (Command::Latest, "Jump to latest message"),
    (Command::Unread, "Jump to first unread"),
    (Command::MarkRead, "Mark conversation as read"),
    (Command::MarkUnread, "Mark conversation as unread"),
    (Command::Older, "Load older messages"),
    (Command::NextUnread, "Next unread conversation"),
    (Command::Next, "Next conversation"),
    (Command::Previous, "Previous conversation"),
    (Command::Preferences, "Preferences and capabilities"),
    (
        Command::CatchUp,
        "Catch up · unread activity by conversation",
    ),
    (Command::Attention, "Needs me · mentions and replies"),
    (Command::Saved, "Saved messages · read later"),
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
        Command::Back => {
            if mac {
                "⌘["
            } else {
                "Alt+←"
            }
        }
        Command::Forward => {
            if mac {
                "⌘]"
            } else {
                "Alt+→"
            }
        }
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
        Command::SearchInbox => {
            if mac {
                "⌘Shift+F"
            } else {
                "Ctrl+Shift+F"
            }
        }
        Command::ToggleSidebar => {
            if mac {
                "⌘B"
            } else {
                "Ctrl+B"
            }
        }
        Command::Details => {
            if mac {
                "⌘."
            } else {
                "Ctrl+."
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
                } else if inbox.panel_is(PanelKind::SearchInbox) {
                    inbox.navigation.search_target = None;
                    inbox.schedule_inbox_search(cx);
                }
                cx.notify();
            }
            InputEvent::PressEnter { shift, .. } => match &inbox.panel {
                Some(Panel::Find { .. }) => inbox.find_next(*shift, cx),
                Some(Panel::SearchInbox { query, .. }) => {
                    let current = inbox.tool_input.read(cx).value().trim().to_owned();
                    if !current.is_empty() && current != *query {
                        inbox.run_inbox_search(cx);
                    } else {
                        inbox.open_selected_search_hit(window, cx);
                    }
                }
                Some(Panel::Commands { index, .. }) => {
                    let i = *index;
                    if let Some((cmd, _)) = inbox.commands(cx).nth(i) {
                        inbox.execute(cmd, window, cx)
                    }
                }
                Some(Panel::Feeds) => inbox.save_bots(cx),
                Some(Panel::Attention | Panel::CatchUp) => {}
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
        self.dismiss_member(cx);
        self.picker = None;
        self.context_menu = None;
        if self.panel_is(panel) {
            if matches!(panel, PanelKind::Find | PanelKind::SearchInbox) {
                self.panel_return_focus = self.panel_origin(window, cx);
                self.tool_input.read(cx).focus_handle(cx).focus(window, cx);
                return;
            }
            self.close_panel(window, cx);
            return;
        }
        if panel == PanelKind::Find {
            self.timeline.cursor = None;
            let Some(chat) = self.active_chat(cx) else {
                return;
            };
            if self.selected.as_ref() != Some(&chat.id) {
                let id = chat.id.clone();
                self.record_visit(window, cx);
                self.open(id, cx);
            }
        }
        self.cancel_seek(cx);
        if panel != PanelKind::Find
            && let Some(video) = &self.video
        {
            video.pause(cx);
        }
        self.panel_return_focus = self.panel_origin(window, cx);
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
            PanelKind::SearchInbox => "Search all chats (from:user, before:/after:)",
            PanelKind::Commands => "Filter commands",
            PanelKind::Settings => "owner/repo",
            PanelKind::Sections => "Section name",
            PanelKind::Feeds => "Automated usernames, separated by commas",
            PanelKind::Attention | PanelKind::CatchUp => "",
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
            self.open_preferences_pickers(window, cx);
            self.focus.focus(window, cx)
        } else if panel == PanelKind::CatchUp {
            self.focus.focus(window, cx);
            self.start_catch_up(cx);
        } else if panel == PanelKind::Attention {
            self.resume_attention();
            self.focus.focus(window, cx);
            self.load_summaries(cx);
        } else if panel == PanelKind::Feeds {
            self.focus_sidebar_search(window, cx);
        } else {
            self.tool_input.read(cx).focus_handle(cx).focus(window, cx)
        }
        cx.notify();
    }

    fn panel_origin(&self, window: &Window, cx: &App) -> Option<FocusHandle> {
        // Find leaves the chat interactive. Respect the user's latest choice
        // of input or keyboard navigation when they return to Find or close it.
        if (self.panel.is_none() || self.panel_is(PanelKind::Find))
            && let Some(current) = window.focused(cx)
            && current != self.tool_input.read(cx).focus_handle(cx)
        {
            return self.visible_input(&current, cx).then_some(current);
        }
        self.panel_return_focus
            .clone()
            .filter(|h| self.visible_input(h, cx))
    }

    fn visible_input(&self, handle: &FocusHandle, cx: &App) -> bool {
        if *handle == self.search.read(cx).focus_handle(cx) {
            return !self.sidebar_collapsed;
        }
        let Some(chat) = self.active_chat(cx) else {
            return false;
        };
        (self.detail.open
            && self.detail.settings_open
            && *handle == self.detail.repo_input.read(cx).focus_handle(cx))
            || (self.selected.as_ref() == Some(&chat.id)
                && self
                    .drafts
                    .get(&chat.id)
                    .is_some_and(|draft| *handle == draft.input.read(cx).focus_handle(cx)))
    }

    pub(super) fn dismiss_panel(&mut self, cx: &mut Context<Self>) {
        self.cancel_seek(cx);
        self.panel = None;
        self.navigation.search_target = None;
        self.find_hit = None;
        self.panel_return_focus = None;
    }

    pub(super) fn close_panel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let previous = self.panel_origin(window, cx);
        self.dismiss_panel(cx);
        if self.settings_error != Some(crate::settings::SAVE_ERROR) {
            self.settings_error = self
                .settings
                .read_only
                .then_some(crate::settings::SAVE_ERROR);
        }
        previous.as_ref().unwrap_or(&self.focus).focus(window, cx);
        cx.notify();
    }

    pub(super) fn close_button(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        Button::new("close-panel")
            .xsmall()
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
                        | Command::PeopleOnly
                        | Command::Details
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
            Command::Back | Command::Forward => {
                self.navigate(matches!(cmd, Command::Forward), window, cx)
            }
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
            Command::CatchUp => self.show_panel(PanelKind::CatchUp, window, cx),
            Command::Attention => self.show_attention(false, window, cx),
            Command::Saved => self.show_attention(true, window, cx),
            Command::Feeds => self.show_panel(PanelKind::Feeds, window, cx),
            Command::Sections => self.show_panel(PanelKind::Sections, window, cx),
            Command::Preferences => self.show_panel(PanelKind::Settings, window, cx),
            Command::Search => self.show_panel(PanelKind::Find, window, cx),
            Command::SearchInbox => self.show_panel(PanelKind::SearchInbox, window, cx),
            Command::ToggleSidebar => self.toggle_sidebar(window, cx),
            Command::Details => self.toggle_details(window, cx),
            Command::PeopleOnly => self.toggle_people_only(cx),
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
                    self.jump_to_message(&chat.id.clone(), chat.messages[index].id, cx);
                }
            }
            Command::MarkRead => self.mark_chat_read(cx),
            Command::MarkUnread => self.mark_chat_unread(cx),
            Command::Older => self.older(cx),
            Command::Refresh => self.refresh(&Refresh, window, cx),
            Command::NextUnread => self.step_unread(window, cx),
            Command::Next | Command::Previous => {
                // Commit the choice even if the palette opened from the sidebar filter.
                self.focus.focus(window, cx);
                self.step(matches!(cmd, Command::Previous), window, cx)
            }
            Command::Switch => self.focus_sidebar_search(window, cx),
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
        self.timeline.cursor = None;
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
            .bg(gpui_kit::black().opacity(if theme.is_dark() { 0.48 } else { 0.28 }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|s, _, w, cx| s.close_panel(w, cx)),
            )
            .child(
                div()
                    .id("palette")
                    .test_support()
                    .w(px(500.))
                    .max_w_full()
                    .max_h(px(420.))
                    .p_4()
                    .flex()
                    .flex_col()
                    .bg(theme.popover)
                    .text_color(theme.popover_foreground)
                    .border_1()
                    .border_color(theme.border)
                    .rounded(theme.radius_lg)
                    .when(theme.shadow, |el| el.shadow_2xl())
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(
                        div()
                            .mb_2()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(super::panel_label("Commands", cx))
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
                                let selected = i == command_index;
                                div()
                                    .id(("command", i))
                                    .role(Role::Button)
                                    .aria_selected(selected)
                                    .test_support()
                                    .aria_label(label)
                                    .relative()
                                    .mt_1()
                                    .px_3()
                                    .py_2()
                                    .rounded(cx.theme().radius)
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap_2()
                                    .when(selected, |row| {
                                        row.bg(cx.theme().accent).child(
                                            div()
                                                .absolute()
                                                .left_0()
                                                .top_0p5()
                                                .bottom_0p5()
                                                .w(px(2.))
                                                .bg(cx.theme().primary),
                                        )
                                    })
                                    .when(!selected, |row| row.hover(|s| s.bg(cx.theme().muted)))
                                    .cursor_pointer()
                                    .child(div().flex_1().truncate().child(label))
                                    .when_some(command_shortcut(cmd), |row, keys| {
                                        row.child(
                                            div()
                                                .flex_shrink_0()
                                                .px_1p5()
                                                .py_0p5()
                                                .rounded(cx.theme().radius)
                                                .bg(cx.theme().muted)
                                                .border_1()
                                                .border_color(cx.theme().border)
                                                .font_family(cx.theme().mono_font_family.clone())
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
                    })
                    .with_animation(
                        "palette-open",
                        Animation::new(std::time::Duration::from_millis(110))
                            .with_easing(|t| 1. - (1. - t).powi(3)),
                        |el, delta| el.opacity(0.65 + 0.35 * delta).mt(px(6. * (1. - delta))),
                    ),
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

    pub(super) fn hit_index(&self, chat: &Conversation) -> Option<usize> {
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
        // A minimap jump can land between hits. Enter moves toward older messages.
        let index = match self.find_hit {
            None => hits.len() - 1,
            Some(id) if backwards => {
                hits.partition_point(|&i| chat.messages[i].id <= id) % hits.len()
            }
            Some(id) => {
                let before = hits.partition_point(|&i| chat.messages[i].id < id);
                (before + hits.len() - 1) % hits.len()
            }
        };
        let i = hits[index];
        let row = self.timeline.galleries.row(i);
        let id = chat.messages[i].id;
        self.reveal_bot_row(id, cx);
        self.find_hit = Some(id);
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
                div()
                    .flex_1()
                    .min_w_0()
                    .capture_any_mouse_down(cx.listener(|s, _, window, cx| {
                        s.panel_return_focus = s.panel_origin(window, cx);
                    }))
                    .child(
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

    pub(super) fn move_search_hit(&mut self, up: bool, cx: &mut Context<Self>) {
        if let Some(Panel::SearchInbox {
            hits,
            selected,
            error,
            scroll,
            ..
        }) = &mut self.panel
            && !hits.is_empty()
        {
            self.navigation.search_target = None;
            let n = hits.len();
            *selected = (*selected + if up { n - 1 } else { 1 }) % n;
            *error = None;
            scroll.scroll_to_item(*selected);
            cx.notify();
        }
    }

    pub(super) fn open_selected_search_hit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let target = match &self.panel {
            Some(Panel::SearchInbox { hits, selected, .. }) => hits
                .get(*selected)
                .map(|hit| (hit.conv_id.clone(), hit.msg_id)),
            _ => None,
        };
        if let Some((conv_id, msg_id)) = target {
            self.open_search_hit(conv_id, msg_id, window, cx);
        }
    }

    fn open_search_hit(
        &mut self,
        conv_id: String,
        msg_id: u32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.chat(&conv_id).is_none() {
            if let Some(Panel::SearchInbox { error, .. }) = &mut self.panel {
                *error = Some("Conversation is not in the current inbox list.");
            }
            cx.notify();
            return;
        }
        if let Some(Panel::SearchInbox { hits, selected, .. }) = &mut self.panel
            && let Some(index) = hits
                .iter()
                .position(|h| h.conv_id == conv_id && h.msg_id == msg_id)
        {
            *selected = index;
        }
        self.show_hit(conv_id, msg_id, window, cx);
    }

    fn schedule_inbox_search(&mut self, cx: &mut Context<Self>) {
        let trimmed = self.tool_input.read(cx).value().trim().to_owned();
        if trimmed.is_empty() {
            if let Some(Panel::SearchInbox {
                query,
                hits,
                selected,
                loading,
                percent_indexed,
                offline,
                error,
                _pending,
                _debounce,
                ..
            }) = &mut self.panel
            {
                query.clear();
                hits.clear();
                *selected = 0;
                *loading = false;
                *percent_indexed = None;
                *offline = false;
                *error = None;
                *_pending = None;
                *_debounce = None;
            }
            return;
        }
        if self.backend.is_none() {
            self.run_inbox_search(cx);
            return;
        }
        let delay = cx
            .background_executor()
            .timer(std::time::Duration::from_millis(200));
        let timer = cx.spawn(async move |this, cx| {
            delay.await;
            let _ = this.update(cx, |inbox, cx| {
                if inbox.panel_is(PanelKind::SearchInbox) {
                    inbox.run_inbox_search(cx);
                }
            });
        });
        if let Some(Panel::SearchInbox {
            loading,
            percent_indexed,
            error,
            _pending,
            _debounce,
            ..
        }) = &mut self.panel
        {
            *loading = true;
            *percent_indexed = None;
            *error = None;
            *_pending = None;
            *_debounce = Some(timer);
        }
    }

    fn apply_search_event(&mut self, expected: &str, event: crate::rpc::SearchEvent) -> bool {
        let Some(Panel::SearchInbox {
            query,
            hits,
            selected,
            loading,
            percent_indexed,
            offline,
            error,
            _pending,
            ..
        }) = &mut self.panel
        else {
            return false;
        };
        if query != expected {
            return false;
        }
        match event {
            crate::rpc::SearchEvent::Hits(batch) => {
                let pinned = (*selected > 0)
                    .then(|| hits.get(*selected).map(|h| (h.conv_id.clone(), h.msg_id)))
                    .flatten();
                for hit in batch {
                    if let Some(existing) = hits
                        .iter_mut()
                        .find(|h| h.conv_id == hit.conv_id && h.msg_id == hit.msg_id)
                    {
                        *existing = hit;
                    } else {
                        hits.push(hit);
                    }
                }
                hits.sort_by(|a, b| {
                    b.timestamp
                        .cmp(&a.timestamp)
                        .then_with(|| b.msg_id.cmp(&a.msg_id))
                        .then_with(|| a.conv_id.cmp(&b.conv_id))
                });
                if let Some((cid, mid)) = pinned
                    && let Some(pos) = hits
                        .iter()
                        .position(|h| h.conv_id == cid && h.msg_id == mid)
                {
                    *selected = pos;
                } else if !hits.is_empty() {
                    *selected = (*selected).min(hits.len() - 1);
                } else {
                    *selected = 0;
                }
            }
            crate::rpc::SearchEvent::Progress(pct) => {
                *percent_indexed = Some(pct);
            }
            crate::rpc::SearchEvent::Done {
                percent_indexed: pct,
                offline: is_offline,
            } => {
                *loading = false;
                *offline = is_offline;
                *percent_indexed = pct;
                *_pending = None;
            }
            crate::rpc::SearchEvent::Error(err) => {
                *loading = false;
                *error = Some(err);
                *_pending = None;
            }
        }
        self.restore_result();
        true
    }

    pub(super) fn run_inbox_search(&mut self, cx: &mut Context<Self>) {
        let trimmed = self.tool_input.read(cx).value().trim().to_owned();
        if trimmed.is_empty() {
            return;
        }
        let Some(backend) = self.backend.clone() else {
            // Preview mode: search loaded fictional conversations in memory.
            let needle = trimmed.to_lowercase();
            let mut results = Vec::new();
            for chat in &self.chats {
                let conv_name = chat.display_name(self.username.as_deref());
                for msg in &chat.messages {
                    if msg.body.to_lowercase().contains(&needle)
                        || msg.author.to_lowercase().contains(&needle)
                    {
                        results.push(crate::rpc::SearchHit {
                            conv_id: chat.id.clone(),
                            conv_name: conv_name.clone(),
                            msg_id: msg.id,
                            author: msg.author.clone(),
                            timestamp: msg.timestamp,
                            time: msg.time.clone(),
                            excerpt: crate::actions::excerpt(&msg.author, &msg.body),
                        });
                    }
                }
            }
            results.sort_by(|a, b| {
                b.timestamp
                    .cmp(&a.timestamp)
                    .then_with(|| b.msg_id.cmp(&a.msg_id))
                    .then_with(|| a.conv_id.cmp(&b.conv_id))
            });
            if let Some(Panel::SearchInbox {
                query,
                hits,
                selected,
                loading,
                percent_indexed,
                offline,
                error,
                scroll,
                _pending,
                _debounce,
            }) = &mut self.panel
            {
                *query = trimmed;
                *hits = results;
                *selected = 0;
                *loading = false;
                *percent_indexed = Some(100);
                *offline = false;
                *error = None;
                *_pending = None;
                *_debounce = None;
                scroll.scroll_to_item(0);
            }
            self.restore_result();
            cx.notify();
            return;
        };

        let expected = trimmed.clone();
        let req_query = trimmed.clone();
        let pending = crate::worker::Pending::start(
            cx,
            |tx| async move {
                if let Err(err) = backend.search_inbox(&req_query, &tx).await {
                    let _ = tx.send(crate::rpc::SearchEvent::Error(err)).await;
                }
            },
            |rx, cx| {
                cx.spawn(async move |this, cx| {
                    while let Ok(event) = rx.recv().await {
                        let keep_going = this
                            .update(cx, |inbox, cx| {
                                let kept = inbox.apply_search_event(&expected, event);
                                if kept {
                                    cx.notify();
                                }
                                kept
                            })
                            .unwrap_or(false);
                        if !keep_going {
                            break;
                        }
                    }
                })
            },
        );
        if let Some(Panel::SearchInbox {
            query,
            hits,
            selected,
            loading,
            percent_indexed,
            offline,
            error,
            scroll,
            _pending,
            _debounce,
        }) = &mut self.panel
        {
            *query = trimmed;
            hits.clear();
            *selected = 0;
            *loading = true;
            *percent_indexed = None;
            *offline = false;
            *error = None;
            *_debounce = None;
            *_pending = Some(pending);
            scroll.scroll_to_item(0);
        }
        cx.notify();
    }

    pub(super) fn search_inbox_panel(
        &self,
        window: &Window,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let Some(Panel::SearchInbox {
            query,
            hits,
            selected,
            loading,
            percent_indexed,
            offline,
            error,
            scroll,
            ..
        }) = &self.panel
        else {
            unreachable!("search inbox panel rendered only when Panel::SearchInbox is active");
        };
        let selected = *selected;
        let current_input = self.tool_input.read(cx).value().trim().to_owned();
        let has_query = !current_input.is_empty();
        let debouncing = *loading && current_input != *query;
        let results_word = |n: usize| {
            if n == 1 {
                "1 result".to_owned()
            } else {
                format!("{n} results")
            }
        };
        let status = if let Some(err) = error {
            (*err).to_owned()
        } else if debouncing {
            "Searching…".to_owned()
        } else if *loading {
            match percent_indexed {
                Some(pct) if *pct < 100 => {
                    format!("Searching… ({} · {pct}% indexed)", results_word(hits.len()))
                }
                _ if !hits.is_empty() => format!("Searching… ({})", results_word(hits.len())),
                _ => "Searching…".to_owned(),
            }
        } else if !query.is_empty() {
            if *offline && hits.is_empty() {
                "Offline — search unavailable".to_owned()
            } else {
                let short_plain = hits.is_empty()
                    && !query.starts_with('/')
                    && !query.contains(':')
                    && query.split_whitespace().all(|w| w.len() < 3);
                let count = if short_plain {
                    "No matching messages · terms under 3 characters are not indexed".to_owned()
                } else if hits.is_empty() {
                    "No matching messages".to_owned()
                } else {
                    results_word(hits.len())
                };
                let suffix = if *offline {
                    " · Offline — search incomplete".to_owned()
                } else if let Some(pct) = percent_indexed
                    && *pct < 100
                {
                    format!(" · {pct}% indexed")
                } else {
                    String::new()
                };
                format!("{count}{suffix}")
            }
        } else {
            String::new()
        };
        self.search_inbox_shell(
            status,
            error.is_some(),
            hits,
            selected,
            scroll,
            has_query,
            window,
            cx,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn search_inbox_shell(
        &self,
        status: String,
        is_error: bool,
        hits: &[crate::rpc::SearchHit],
        selected: usize,
        scroll: &ScrollHandle,
        has_query: bool,
        window: &Window,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        div()
            .id("search-inbox-panel")
            .test_support()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .child(self.panel_rail("search-inbox-header", "Search all chats", window, cx))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .p_4()
                    .gap_2()
                    .child(
                        div().text_xs().text_color(muted).child(
                            "Search message history across conversations. Filters: from:user, to:user, before:date, after:date. ↑/↓ select, Enter jumps.",
                        ),
                    )
                    .child(
                        Input::new(&self.tool_input)
                            .id("search-inbox-query")
                            .aria_label("Search all chats"),
                    )
                    .when(!status.is_empty(), |panel| {
                        panel.child(
                            div()
                                .id("search-inbox-status")
                                .role(Role::Status)
                                .test_support()
                                .aria_label(status.clone())
                                .text_xs()
                                .text_color(if is_error { theme.danger } else { muted })
                                .child(status),
                        )
                    })
                    .child(
                        div()
                            .id("search-inbox-results")
                            .flex_1()
                            .min_h_0()
                            .track_scroll(scroll)
                            .overflow_y_scroll()
                            .children(hits.iter().enumerate().map(|(i, hit)| {
                                let conv_label = self
                                    .chat(&hit.conv_id)
                                    .map(|c| c.display_name(self.username.as_deref()))
                                    .unwrap_or_else(|| hit.conv_name.clone());
                                let conv_id = hit.conv_id.clone();
                                let msg_id = hit.msg_id;
                        div()
                            .id(("search-hit", i))
                            .role(Role::Button)
                            .aria_selected(i == selected)
                            .aria_label(format!("{conv_label}: {}", hit.excerpt))
                            .test_support()
                            .mt_1()
                            .px_3()
                            .py_2()
                            .rounded(theme.radius)
                            .cursor_pointer()
                            .when(i == selected, |row| row.bg(theme.accent))
                            .hover(|s| s.bg(theme.muted))
                            .on_click(cx.listener(move |inbox, _, window, cx| {
                                inbox.open_search_hit(conv_id.clone(), msg_id, window, cx);
                            }))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap_2()
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .truncate()
                                            .font_weight(FontWeight::MEDIUM)
                                            .child(conv_label),
                                    )
                                    .child(
                                        div()
                                            .flex_shrink_0()
                                            .text_xs()
                                            .text_color(muted)
                                            .child(hit.time.clone()),
                                    ),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(muted)
                                    .truncate()
                                    .child(hit.excerpt.clone()),
                            )
                    }))
                    .when(!has_query, |list| {
                        list.child(
                            div()
                                .py_4()
                                .text_xs()
                                .text_color(muted)
                                .child("Type a word or phrase to search across all conversations."),
                        )
                    }),
                ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::{Inbox, PanelKind};
    use crate::{init, preview};
    use gpui_kit::{
        AppContext, Focusable, TestAppContext, base::Root, px, size, test::TestWindowExt,
    };

    #[gpui_kit::test]
    fn explicit_unread_jump_reveals_a_filtered_post(cx: &mut TestAppContext) {
        cx.update(init);
        let (handle, view) = composer_window(cx);
        cx.update_window(handle.into(), |_, w, cx| {
            view.update(cx, |s, cx| {
                let c = s.chats.iter_mut().find(|c| c.id == "api").unwrap();
                c.read = 1;
                c.messages[0].meta.bot = true;
                c.messages[1].meta.bot = true;
                s.timeline.next = Some(vec![1]);
                s.toggle_people_only(cx);
            });
            w.render_frame(cx);
            assert!(w.try_find(("message", 2usize)).is_none());
            assert!(w.find("unread").visible());
            view.update(cx, |s, cx| s.execute(super::Command::Unread, w, cx));
            w.render_frame(cx);
            assert!(w.find(("message", 2usize)).visible());
            assert_eq!(view.read(cx).chat("api").unwrap().read, 1);
        })
        .unwrap();
    }

    fn composer_window(
        cx: &mut TestAppContext,
    ) -> (gpui_kit::WindowHandle<Root>, gpui_kit::Entity<Inbox>) {
        let mut entity = None;
        let window = cx.open_window(size(px(1120.), px(760.)), |window, cx| {
            let view = cx.new(|cx| {
                let mut inbox = Inbox::new(preview::conversations(), window, cx);
                inbox.backend = Some(crate::backend::Backend("unused".into()));
                inbox.selected = Some("api".into());
                inbox
            });
            entity = Some(view.clone());
            Root::new(view, window, cx)
        });
        (window, entity.unwrap())
    }

    #[gpui_kit::test]
    fn closing_panels_returns_to_the_draft_or_keyboard_navigation(cx: &mut TestAppContext) {
        cx.update(init);
        let (window, view) = composer_window(cx);
        cx.update_window(window.into(), |_, w, cx| {
            w.render_frame(cx);
            w.click("composer", cx);
            w.input("draft", cx);
            let input = view.read(cx).drafts["api"].input.clone();
            for panel in [
                "kb-find",
                "kb-search",
                "kb-settings",
                "kb-commands",
                "kb-needs-me",
            ] {
                w.click(panel, cx);
                assert!(!input.read(cx).focus_handle(cx).is_focused(w), "{panel}");
                w.press("escape", cx);
                assert!(input.read(cx).focus_handle(cx).is_focused(w), "{panel}");
            }
            w.click("kb-settings", cx);
            w.click("kb-needs-me", cx);
            w.click("kb-chat", cx);
            w.input("j", cx);
            assert_eq!(input.read(cx).value(), "draftj");

            w.click("search", cx);
            w.click("kb-find", cx);
            w.click("composer", cx);
            w.press("escape", cx);
            assert!(input.read(cx).focus_handle(cx).is_focused(w));

            w.press("escape", cx);
            w.click("kb-needs-me", cx);
            w.press("escape", cx);
            assert!(view.read(cx).focus.is_focused(w));
            w.press("j", cx);
            assert!(view.read(cx).timeline.cursor.is_some());
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn find_returns_to_the_last_place_the_user_chose(cx: &mut TestAppContext) {
        cx.update(init);
        let (window, view) = composer_window(cx);
        let find = if cfg!(target_os = "macos") {
            "cmd-f"
        } else {
            "ctrl-f"
        };
        cx.update_window(window.into(), |_, w, cx| {
            w.render_frame(cx);
            let input = view.read(cx).drafts["api"].input.clone();
            for shortcut in [true, false] {
                w.click("search", cx);
                w.press(find, cx);
                w.click("composer", cx);
                if shortcut {
                    w.press(find, cx);
                } else {
                    w.click("find-query", cx);
                }
                assert_eq!(w.find("find-query").focused(), Some(true));
                w.press("escape", cx);
                assert!(input.read(cx).focus_handle(cx).is_focused(w));
            }
            w.press(find, cx);
            w.click("close-panel", cx);
            assert!(input.read(cx).focus_handle(cx).is_focused(w));
            w.press(find, cx);
            w.click((gpui_kit::ElementId::from("history"), "api".to_owned()), cx);
            assert!(view.read(cx).focus.is_focused(w));
            w.press("escape", cx);
            assert!(view.read(cx).focus.is_focused(w));
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn organizer_and_commands_restore_only_visible_inputs(cx: &mut TestAppContext) {
        cx.update(init);
        let (window, view) = composer_window(cx);
        cx.update_window(window.into(), |_, w, cx| {
            w.render_frame(cx);
            w.click("composer", cx);
            w.click("organize", cx);
            w.within("popup-menu").click(0usize, cx);
        })
        .unwrap();
        cx.run_until_parked();
        cx.update_window(window.into(), |_, w, cx| {
            w.simulate_next_frame(cx);
            w.render_frame(cx);
            assert!(view.read(cx).panel_is(PanelKind::Sections));
            w.press("escape", cx);
            assert!(
                view.read(cx).drafts["api"]
                    .input
                    .read(cx)
                    .focus_handle(cx)
                    .is_focused(w)
            );

            // The filter can hide the original draft while a panel is open.
            w.click("kb-needs-me", cx);
            w.click("search", cx);
            w.input("maya", cx);
            w.click("kb-chat", cx);
            assert!(w.try_find("composer").is_none());
            assert!(view.read(cx).focus.is_focused(w));

            // Choosing a conversation from Commands commits the selection.
            w.click("search", cx);
            w.click("kb-commands", cx);
            view.update(cx, |s, cx| s.execute(super::Command::Next, w, cx));
            assert!(view.read(cx).search.read(cx).value().is_empty());
            assert_eq!(view.read(cx).selected.as_deref(), Some("dm-1"));
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn panel_focus_returns_only_to_visible_inputs(cx: &mut TestAppContext) {
        cx.update(init);
        let window = cx.open_window(size(px(1120.), px(760.)), |window, cx| {
            let view = cx.new(|cx| Inbox::new(preview::conversations(), window, cx));
            Root::new(view, window, cx)
        });
        cx.update_window(window.into(), |_, w, cx| {
            w.render_frame(cx);
            w.click("kb-details", cx);
            w.click("detail-settings", cx);
            assert_eq!(
                w.find("channel-repo").label(),
                Some("Conversation GitHub repository")
            );
            w.click("channel-repo", cx);
            w.click("kb-settings", cx);
            w.press("escape", cx);
            assert_eq!(w.find("channel-repo").focused(), Some(true));
            w.click("detail-settings", cx);
            assert!(w.try_find("channel-repo").is_none());
            w.press("j", cx);
            assert!(w.find("cursor-rail").visible());
            w.click("search", cx);
            w.click("kb-settings", cx);
            w.press("escape", cx);
            assert_eq!(w.find("search").focused(), Some(true));
            w.click("kb-settings", cx);
            w.click("toggle-sidebar", cx);
            w.press("escape", cx);
            assert!(w.try_find("sidebar").is_none());
            w.press("j", cx);
            assert!(w.find("cursor-rail").visible());
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn find_minimap_marker_keeps_keyboard_navigation(cx: &mut TestAppContext) {
        cx.update(init);
        let mut entity = None;
        let window = cx.open_window(size(px(940.), px(620.)), |window, cx| {
            let view = cx.new(|cx| Inbox::new(preview::conversations(), window, cx));
            entity = Some(view.clone());
            Root::new(view, window, cx)
        });
        let entity = entity.unwrap();
        cx.update_window(window.into(), |_, w, cx| {
            w.render_frame(cx);
            w.press("k", cx);
            assert!(entity.read(cx).timeline.cursor.is_some());
            w.press(
                if cfg!(target_os = "macos") {
                    "cmd-f"
                } else {
                    "ctrl-f"
                },
                cx,
            );
            assert!(entity.read(cx).timeline.cursor.is_none());
            w.input("page", cx);
        })
        .unwrap();
        cx.update_window(window.into(), |_, w, cx| {
            w.render_frame(cx);
            assert_eq!(w.find("find-status").label(), Some("3 of 3"));
            let height = w.find("timeline-minimap").bounds().size.height;
            w.click_at("timeline-minimap", gpui_kit::point(px(5.), height / 2.), cx);
            assert_eq!(entity.read(cx).find_hit, Some(3));
            w.press("enter", cx);
        })
        .unwrap();
        cx.update_window(window.into(), |_, w, cx| {
            assert_eq!(w.find("find-status").label(), Some("1 of 3"));
            // The first message is older than every match. Shift+Enter picks the nearest newer hit.
            w.click_at("timeline-minimap", gpui_kit::point(px(5.), px(6.)), cx);
            assert_eq!(entity.read(cx).find_hit, Some(1));
            entity.update(cx, |inbox, cx| {
                inbox.selected = Some("api".into());
                let page = crate::chat::ThreadPage {
                    messages: preview::conversations().remove(0).messages,
                    newest: 5,
                    events: 5,
                    next: None,
                    offline: false,
                };
                inbox.accept_history(page, cx);
            });
            w.press("shift-enter", cx);
        })
        .unwrap();
        cx.update_window(window.into(), |_, w, _| {
            assert_eq!(w.find("find-status").label(), Some("1 of 3"));
        })
        .unwrap();
    }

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
            window.click("kb-settings", cx);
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

    #[gpui_kit::test]
    fn search_inbox_panel_filters_steps_and_jumps_across_chats(cx: &mut TestAppContext) {
        cx.update(init);
        let mut entity = None;
        let window = cx.open_window(size(px(940.), px(620.)), |window, cx| {
            let mut chats = preview::conversations();
            // Seed a distinct cross-chat search term in two different chats.
            chats[0].messages[0].body = "deploy token rotation done".into();
            chats[1].messages[0].body = "deploy checklist ready".into();
            let view = cx.new(|cx| Inbox::new(chats, window, cx));
            entity = Some(view.clone());
            Root::new(view, window, cx)
        });
        let entity = entity.unwrap();
        let shortcut = if cfg!(target_os = "macos") {
            "cmd-shift-f"
        } else {
            "ctrl-shift-f"
        };
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            window.press(shortcut, cx);
            assert!(entity.read(cx).panel_is(PanelKind::SearchInbox));
            assert!(window.try_find("search-inbox-query").is_some());
            // Pressing the shortcut again while open keeps the panel open.
            window.press(shortcut, cx);
            assert!(entity.read(cx).panel_is(PanelKind::SearchInbox));
            window.input("deploy", cx);
        })
        .unwrap();
        let mut target = None;
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            assert_eq!(
                window.find("search-inbox-status").label(),
                Some("2 results")
            );
            assert_eq!(window.find(("search-hit", 0usize)).selected(), Some(true));
            window.press("down", cx);
            assert_eq!(window.find(("search-hit", 1usize)).selected(), Some(true));
            target = match &entity.read(cx).panel {
                Some(super::Panel::SearchInbox { hits, selected, .. }) => {
                    Some((hits[*selected].conv_id.clone(), hits[*selected].msg_id))
                }
                _ => panic!("expected SearchInbox panel"),
            };
            window.press("enter", cx);
        })
        .unwrap();
        let target = target.unwrap();
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            assert!(entity.read(cx).panel.is_none());
            assert_eq!(entity.read(cx).selected.as_deref(), Some(target.0.as_str()));
            assert_eq!(entity.read(cx).find_hit, Some(target.1));

            window.press(
                if cfg!(target_os = "macos") {
                    "cmd-["
                } else {
                    "alt-left"
                },
                cx,
            );
            assert_eq!(window.find(("search-hit", 1usize)).selected(), Some(true));
            window.press("escape", cx);
            // Test streaming events (dedup, pinned selection across sort, stale query, missing chat).
            window.press(shortcut, cx);
            entity.update(cx, |inbox, cx| {
                let hit = |cid: &str, mid: u32, ts: i64| crate::rpc::SearchHit {
                    conv_id: cid.into(),
                    conv_name: cid.into(),
                    msg_id: mid,
                    author: "maya".into(),
                    timestamp: ts,
                    time: "10:00".into(),
                    excerpt: format!("maya: hit {mid}"),
                };
                if let Some(super::Panel::SearchInbox { query, loading, .. }) = &mut inbox.panel {
                    *query = "token".into();
                    *loading = true;
                }
                assert!(inbox.apply_search_event(
                    "token",
                    crate::rpc::SearchEvent::Hits(vec![hit("api", 2, 200), hit("ghost", 1, 100)])
                ));
                inbox.move_search_hit(false, cx); // select index 1 ("ghost", 1)
                // Stream a newer hit; pinned selection stays on ("ghost", 1) at index 2.
                assert!(inbox.apply_search_event(
                    "token",
                    crate::rpc::SearchEvent::Hits(vec![hit("api", 3, 300), hit("api", 2, 200)])
                ));
                assert!(!inbox.apply_search_event("stale", crate::rpc::SearchEvent::Progress(50)));
                assert!(inbox.apply_search_event(
                    "token",
                    crate::rpc::SearchEvent::Done {
                        percent_indexed: Some(100),
                        offline: false,
                    }
                ));
                let Some(super::Panel::SearchInbox { hits, selected, .. }) = &inbox.panel else {
                    panic!()
                };
                assert_eq!(hits.len(), 3);
                assert_eq!(hits[*selected].conv_id, "ghost");
                inbox.open_selected_search_hit(window, cx);
                let Some(super::Panel::SearchInbox { error, .. }) = &inbox.panel else {
                    panic!()
                };
                assert!(error.is_some());
            });
            window.press("escape", cx);
            assert!(entity.read(cx).panel.is_none());
        })
        .unwrap();
    }
}
