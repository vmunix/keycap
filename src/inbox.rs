mod actions;
mod attention;
mod avatars;
mod content;
mod detail;
mod emoji;
mod gallery;
mod history;
mod media;
mod navigation;
mod reactions;
mod reads;
mod sections;
mod sidebar;
mod tools;
use crate::settings::{Session, Settings};
use tools::{Panel, PanelKind};
mod composer;
mod updates;

use crate::{
    FindChat, FindNext, FindPrevious, NeedsMe, NextChat, NextUnread, PreviousChat, Refresh,
    backend::Backend, chat::Conversation, timing::Sample,
};
use composer::Draft;
use gpui_kit::{
    base::Selectable,
    component::{
        ActiveTheme, Icon, IconName, Sizable,
        button::{Button, ButtonCustomVariant, ButtonVariants},
        input::{Input, InputEvent, InputState},
    },
    prelude::*,
    *,
};
use std::collections::HashMap;
use updates::Updates;

use std::time::Instant;

enum Status {
    Preview,
    Starting,
    Loading,
    Ready { thread_offline: bool },
    Failed(&'static str),
}

pub(super) fn on_visible(
    cx: &Context<Inbox>,
    action: impl FnOnce(&mut Inbox, &mut Context<Inbox>) + 'static,
) -> Canvas<()> {
    let this = cx.weak_entity();
    canvas(
        |_, _, _| (),
        move |bounds, _, window, cx| {
            if bounds.intersects(&window.content_mask().bounds) {
                window.defer(cx, move |_, cx| {
                    let _ = this.update(cx, |s, cx| {
                        if !matches!(s.status, Status::Loading) {
                            action(s, cx)
                        }
                    });
                });
            }
        },
    )
}

// Keep the frame and separators outside the individual hit targets.
fn control_strip(cx: &App, controls: impl IntoIterator<Item = impl IntoElement>) -> Div {
    let theme = cx.theme();
    let mut strip = div()
        .flex()
        .flex_shrink_0()
        .h_6()
        .border_1()
        .border_color(theme.input)
        .rounded(px(2.))
        .bg(theme.background);
    for (i, control) in controls.into_iter().enumerate() {
        if i > 0 {
            strip = strip.child(div().w(px(1.)).flex_shrink_0().bg(theme.border));
        }
        strip = strip.child(control);
    }
    strip
}

fn segment(button: Button) -> Button {
    button.ghost().compact().rounded(px(0.)).h_full()
}

fn choice_segment(button: Button, selected: bool) -> Button {
    segment(button)
        .when(selected, |b| b.primary())
        .selected(selected)
        .toggled(selected)
}

fn accent_segment(button: Button, cx: &App) -> Button {
    let theme = cx.theme();
    segment(button).custom(
        ButtonCustomVariant::new(cx)
            .foreground(Inbox::readable_accent(theme.primary, theme.is_dark()))
            .hover(theme.accent)
            .hover_foreground(theme.accent_foreground)
            .active(theme.list_active),
    )
}

// Keep structural labels and metadata distinct from conversation text.
fn metadata(cx: &App) -> Div {
    div()
        .font_family(cx.theme().mono_font_family.clone())
        .text_xs()
        .text_color(cx.theme().muted_foreground)
}

fn panel_label(label: &str, cx: &App) -> Div {
    metadata(cx)
        .font_weight(FontWeight::SEMIBOLD)
        .child(label.to_ascii_uppercase())
}

const WIDE_KEYBIND_BAR_REMS: f32 = 55.;
pub(super) const TOP_RAIL_HEIGHT: Pixels = px(36.);

pub(super) fn top_rail(cx: &App) -> Div {
    let theme = cx.theme();
    div()
        .h(TOP_RAIL_HEIGHT)
        .flex_shrink_0()
        .px_3()
        .bg(theme.title_bar)
        .border_b_1()
        .border_color(theme.title_bar_border)
        .overflow_hidden()
        .flex()
        .items_center()
        .justify_between()
        .gap_2()
}

pub(super) fn status_chip(text: impl Into<SharedString>, color: Option<Hsla>, cx: &App) -> Div {
    let theme = cx.theme();
    let fg = color
        .map(|c| Inbox::readable_accent(c, theme.is_dark()))
        .unwrap_or(theme.muted_foreground);
    let border = color.map(|c| c.opacity(0.4)).unwrap_or(theme.border);
    div()
        .flex_shrink_0()
        .px_1p5()
        .py(px(1.))
        .rounded(theme.radius)
        .border_1()
        .border_color(border)
        .bg(theme.muted)
        .font_family(theme.mono_font_family.clone())
        .text_size(px(10.))
        .line_height(px(12.))
        .text_color(fg)
        .child(text.into())
}

struct ContextMenuPopup {
    popup: Entity<component::menu::PopupMenu>,
    position: Point<Pixels>,
    previous_focus: Option<FocusHandle>,
    _subscription: Subscription,
}

pub struct Inbox {
    window_id: WindowId,
    backend: Option<Backend>,
    status: Status,
    inbox_offline: bool,
    updates: Updates,
    reads: reads::Reads,
    attention: attention::Attention,
    drafts: HashMap<String, Draft>,
    reactions: reactions::Reactions,
    picker: Option<reactions::Picker>,
    context_menu: Option<ContextMenuPopup>,
    frequent_reactions: Vec<String>,
    confirm_quit: bool,
    sidebar_collapsed: bool,
    action_notice: Option<(&'static str, Task<()>)>,
    #[cfg(target_os = "macos")]
    titlebar_drag: bool,
    samples: Vec<Sample>,
    list_scroll: [UniformListScrollHandle; 3],
    reveal_active: bool,
    navigation: navigation::Navigation,
    history: ListState,
    timeline: history::Timeline,
    username: Option<String>,
    media: crate::media::Media,
    file_ops: media::FileOps,
    video: Option<media::Video>,
    lightbox: Option<Entity<media::Viewer>>,
    avatars: avatars::Avatars,
    emojis: emoji::Emojis,
    settings: Settings,
    font_picker: Option<Entity<tools::SelectPicker>>,
    light_theme_picker: Option<Entity<tools::SelectPicker>>,
    dark_theme_picker: Option<Entity<tools::SelectPicker>>,
    panel: Option<Panel>,
    panel_return_focus: Option<FocusHandle>,
    detail: detail::Detail,
    preview_scroll: ScrollHandle,
    tool_input: Entity<InputState>,
    _tool_events: Subscription,
    find_hit: Option<u32>,
    highlight_seq: u64,
    flash_active: bool,
    _flash_timer: Option<Task<()>>,
    settings_error: Option<&'static str>,
    chats: Vec<Conversation>,
    selected: Option<String>,

    focus: FocusHandle,
    search: Entity<InputState>,
    _changes: Subscription,
}

impl Inbox {
    pub fn new(mut chats: Vec<Conversation>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        cx.observe_window_activation(window, |s, _, cx| {
            s.reads.cancel();
            cx.notify();
        })
        .detach();
        cx.observe_window_visibility(window, |s, _, _, cx| {
            s.reads.cancel();
            cx.notify();
        })
        .detach();
        cx.on_app_quit(|s, _| {
            // macOS can terminate without dropping application state.
            for draft in s.drafts.values_mut() {
                draft.discard_files();
            }
            s.file_ops.cleanup();
            async {}
        })
        .detach();
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        let hint = if cfg!(target_os = "macos") {
            "Filter by name  ⌘K"
        } else {
            "Filter by name  Ctrl+K"
        };
        let search = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(hint)
                .clean_on_escape()
        });
        let changes = cx.subscribe_in(&search, window, |inbox, _, event, window, cx| match event {
            InputEvent::Change => {
                if inbox.panel_is(PanelKind::Find) {
                    inbox.dismiss_panel(cx);
                }
                inbox.navigation.index = 0;
                let query = inbox.search.read(cx).value();
                if query.is_empty() {
                    inbox
                        .navigation
                        .recent_scroll
                        .scroll_to_item(0, ScrollStrategy::Top);
                }
                // Changes can arrive after a keypress for the same query.
                inbox
                    .navigation
                    .filter_target
                    .take_if(|(q, _)| q != query.as_str());
                inbox.reveal_active = true;
                cx.notify();
            }
            InputEvent::PressEnter { .. } => {
                if !matches!(inbox.panel, Some(Panel::Sections { .. } | Panel::Feeds))
                    && let Some(chat) = inbox.active_chat(cx)
                {
                    inbox.select(chat.id.clone(), window, cx);
                }
            }
            _ => {}
        });
        let (tool_input, events) = Self::tool_input(window, cx);
        let detail = detail::Detail::new(window, cx);
        let settings = Settings::default();
        settings.arrange(&mut chats, None);
        Self {
            window_id: window.window_handle().window_id(),
            backend: None,
            status: Status::Preview,
            inbox_offline: false,
            updates: Updates::default(),
            reads: Default::default(),
            attention: Default::default(),
            drafts: HashMap::new(),
            reactions: Default::default(),
            picker: None,
            context_menu: None,
            frequent_reactions: Vec::new(),
            confirm_quit: false,
            sidebar_collapsed: false,
            action_notice: None,
            #[cfg(target_os = "macos")]
            titlebar_drag: false,
            samples: Vec::new(),
            list_scroll: Default::default(),
            reveal_active: false,
            navigation: Default::default(),
            history: ListState::new(0, ListAlignment::Bottom, px(220.)),
            timeline: history::Timeline::preview(&chats),
            username: None,
            media: Default::default(),
            file_ops: Default::default(),
            video: None,
            lightbox: None,
            avatars: Default::default(),
            emojis: Default::default(),
            settings,
            font_picker: None,
            light_theme_picker: None,
            dark_theme_picker: None,
            panel: None,
            panel_return_focus: None,
            detail,
            preview_scroll: ScrollHandle::new(),
            tool_input,
            _tool_events: events,
            find_hit: None,
            highlight_seq: 0,
            flash_active: false,
            _flash_timer: None,
            settings_error: None,
            chats,
            selected: None,
            focus,
            search,
            _changes: changes,
        }
    }

    pub(super) fn flash_action(&mut self, label: &'static str, cx: &mut Context<Self>) {
        let delay = cx
            .background_executor()
            .timer(std::time::Duration::from_millis(1500));
        self.action_notice = Some((
            label,
            cx.spawn(async move |this, cx| {
                delay.await;
                let _ = this.update(cx, |s, cx| {
                    s.action_notice = None;
                    cx.notify();
                });
            }),
        ));
        cx.notify();
    }

    pub(super) fn toggle_sidebar(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.sidebar_collapsed = !self.sidebar_collapsed;
        if self.sidebar_collapsed && self.search.read(cx).focus_handle(cx).is_focused(window) {
            self.focus.focus(window, cx);
        }
        self.history.remeasure();
        cx.notify();
    }

    pub(super) fn focus_sidebar_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.sidebar_collapsed {
            self.sidebar_collapsed = false;
            self.history.remeasure();
            cx.notify();
        }
        self.navigation.show_recent = !self.navigation.recent.is_empty();
        self.navigation.index = 0;
        self.navigation
            .recent_scroll
            .scroll_to_item(0, ScrollStrategy::Top);
        self.search.read(cx).focus_handle(cx).focus(window, cx);
        cx.notify();
    }

    pub(super) fn sidebar_reopen_button(
        &self,
        window: &Window,
        cx: &Context<Self>,
    ) -> Option<AnyElement> {
        if !self.sidebar_collapsed {
            return None;
        }
        let theme = cx.theme();
        let mac_inset = cfg!(target_os = "macos") && !self.confirm_quit && !window.is_fullscreen();
        let unread_chats = self
            .chats
            .iter()
            .filter(|c| self.settings.signals_unread(c))
            .count();
        Some(
            div()
                .flex_shrink_0()
                .flex()
                .items_center()
                .gap_1()
                .when(mac_inset, |el| el.pl(px(64.)))
                .child(
                    Button::new("toggle-sidebar")
                        .ghost()
                        .xsmall()
                        .compact()
                        .tab_stop(false)
                        .icon(IconName::PanelLeftOpen)
                        .accessibility_label("Show sidebar")
                        .tooltip(if cfg!(target_os = "macos") {
                            "Show sidebar · ⌘B"
                        } else {
                            "Show sidebar · Ctrl+B"
                        })
                        .on_click(
                            cx.listener(|inbox, _, window, cx| inbox.toggle_sidebar(window, cx)),
                        ),
                )
                .when(unread_chats > 0, |el| {
                    el.child(status_chip(
                        format!("{unread_chats} UNREAD"),
                        Some(theme.info),
                        cx,
                    ))
                })
                .into_any_element(),
        )
    }

    fn panel_title(
        &self,
        id: &'static str,
        label: &str,
        window: &Window,
        cx: &Context<Self>,
    ) -> Div {
        top_rail(cx)
            .children(self.sidebar_reopen_button(window, cx))
            .child(
                self.titlebar_drag(
                    div()
                        .id(id)
                        .h_full()
                        .flex()
                        .items_center()
                        .flex_1()
                        .min_w_0(),
                    cx,
                )
                .child(panel_label(label, cx)),
            )
    }

    pub(super) fn panel_rail(
        &self,
        id: &'static str,
        label: &str,
        window: &Window,
        cx: &Context<Self>,
    ) -> Div {
        self.panel_title(id, label, window, cx)
            .child(self.close_button(cx))
    }

    pub(super) fn flash_hit(&mut self, id: u32, cx: &mut Context<Self>) {
        self.reveal_bot_row(id, cx);
        self.find_hit = Some(id);
        self.highlight_seq = self.highlight_seq.wrapping_add(1);
        self.flash_active = true;
        let seq = self.highlight_seq;
        let delay = cx
            .background_executor()
            .timer(std::time::Duration::from_millis(1000));
        self._flash_timer = Some(cx.spawn(async move |this, cx| {
            delay.await;
            let _ = this.update(cx, |s, cx| {
                if s.highlight_seq == seq {
                    s.flash_active = false;
                    s._flash_timer = None;
                    cx.notify();
                }
            });
        }));
    }

    pub(super) fn readable_accent(color: Hsla, dark: bool) -> Hsla {
        Hsla {
            l: if dark {
                color.l.max(0.68)
            } else {
                color.l.min(0.34)
            },
            ..color
        }
    }

    pub fn starting(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut inbox = Self::new(Vec::new(), window, cx);
        let session = if cfg!(test) {
            Session::default()
        } else {
            Session::load()
        };
        inbox.timeline = history::Timeline::restore(session);
        inbox.status = Status::Starting;
        inbox
    }

    pub fn attach_backend(
        &mut self,
        result: Result<Backend, &'static str>,
        cx: &mut Context<Self>,
    ) {
        match result {
            Ok(backend) => {
                self.backend = Some(backend);
                self.settings_error = None;
                self.status = Status::Loading;
                self.connect(cx);
            }
            Err(error) => {
                self.status = Status::Failed(error);
            }
        }
        cx.notify();
    }

    fn open(&mut self, id: String, cx: &mut Context<Self>) {
        // A refresh can remove the selected chat or invalidate a painted row.
        if !self.chats.iter().any(|chat| chat.id == id) {
            return;
        }
        if self.selected.as_ref() == Some(&id)
            && matches!(self.status, Status::Loading | Status::Ready { .. })
        {
            self.reveal_active = true;
            cx.notify();
            return;
        }
        self.picker = None;
        self.timeline.cursor = None;
        self.reads.failed.remove(&id);
        if self.reads.suppressed.as_deref() != Some(id.as_str()) {
            self.reads.suppressed = None;
        }
        self.remember_position();
        if let Some(previous) = self.visit_id().cloned()
            && previous != id
        {
            self.navigation.recent.retain(|key| *key != previous);
            self.navigation.recent.push_front(previous);
            self.navigation.recent.truncate(8);
        }
        self.emojis.reset_catalog();
        self.timeline.people_only = None;
        self.timeline.reset_bot_view();
        let old = self.selected.replace(id.clone());
        if let Some(previous) = old.as_ref()
            && previous != &id
            && self.drafts.get(previous).is_some_and(|draft| {
                draft.sending.is_none()
                    && !draft.has_outgoing()
                    && draft.label().is_none()
                    && draft.input.read(cx).value().is_empty()
            })
        {
            self.drafts.remove(previous);
        }
        if !matches!(self.status, Status::Preview) {
            if let Some(previous) = old {
                self.leave_chat(&previous);
            }
            self.switch_thread(cx);
        } else if self.panel_is(PanelKind::Find) {
            self.update_hits(cx);
        }
        self.reveal_active = true;
        cx.notify();
    }

    fn refresh(&mut self, _: &Refresh, _window: &mut Window, cx: &mut Context<Self>) {
        if self.backend.is_some() && !matches!(self.status, Status::Preview | Status::Starting) {
            self.attention.catch_failed.clear();
            self.connect(cx);
            cx.notify();
        }
    }

    fn visible(&self, cx: &App) -> (Vec<usize>, usize) {
        let query = self.search.read(cx).value().trim().to_lowercase();
        let words: Vec<_> = query.split_whitespace().collect();
        let matches: Vec<_> = self
            .chats
            .iter()
            .enumerate()
            .filter(|(_, chat)| {
                if words.is_empty() {
                    return true;
                }
                let name = chat.display_name(self.username.as_deref()).to_lowercase();
                words.iter().all(|word| name.contains(word))
            })
            .map(|(i, _)| i)
            .collect();
        let find = |id: &String| matches.iter().position(|&i| &self.chats[i].id == id);
        let active = if words.is_empty() {
            None
        } else {
            self.navigation
                .filter_target
                .as_ref()
                .filter(|(q, _)| q == self.search.read(cx).value().as_str())
                .and_then(|(_, id)| find(id))
        }
        .or_else(|| self.selected.as_ref().and_then(find))
        .unwrap_or(0);
        (matches, active)
    }

    fn active_chat(&self, cx: &App) -> Option<&Conversation> {
        let (matches, active) = self.visible(cx);
        matches.get(active).map(|&i| &self.chats[i])
    }

    pub(super) fn chat(&self, id: &str) -> Option<&Conversation> {
        self.chats.iter().find(|c| c.id == id)
    }

    fn has_composer(&self) -> bool {
        self.backend.is_some()
    }

    pub(super) fn expand_if_collapsed(&mut self, id: &str, cx: &mut Context<Self>) {
        if let Some(chat) = self.chat(id)
            && self.settings.collapsed(chat)
        {
            if let Some(i) = self.settings.personal(id) {
                self.settings.sections[i].collapsed = false;
            } else {
                self.settings.feeds_collapsed = false;
            }
            self.persist_settings(cx);
        }
    }

    fn select(&mut self, id: String, window: &mut Window, cx: &mut Context<Self>) {
        if self.chat(&id).is_none() {
            return;
        }
        if self.selected.as_ref() != Some(&id) {
            self.record_visit(window, cx);
        }
        self.select_destination(id, window, cx);
    }

    fn select_destination(&mut self, id: String, window: &mut Window, cx: &mut Context<Self>) {
        self.navigation.show_recent = false;
        self.navigation.filter_target = None;
        self.dismiss_panel(cx);
        self.search
            .update(cx, |input, cx| input.set_value("", window, cx));
        self.focus.focus(window, cx);
        self.expand_if_collapsed(&id, cx);
        self.open(id.clone(), cx);
        if self.selected.as_ref() == Some(&id) && self.has_composer() {
            self.draft(&id, window, cx)
                .input
                .read(cx)
                .focus_handle(cx)
                .focus(window, cx);
        }
    }

    pub(super) fn step_unread(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.chats.is_empty() {
            return;
        }
        let current = self
            .selected
            .as_ref()
            .and_then(|id| self.chats.iter().position(|c| &c.id == id))
            .unwrap_or(self.chats.len() - 1);
        let len = self.chats.len();
        if let Some(id) = (1..=len).find_map(|delta| {
            let chat = &self.chats[(current + delta) % len];
            self.settings.signals_unread(chat).then(|| chat.id.clone())
        }) {
            self.select(id, window, cx);
        }
    }

    fn step(&mut self, backwards: bool, window: &mut Window, cx: &mut Context<Self>) {
        let (matches, index) = self.visible(cx);
        if matches.is_empty() {
            return;
        }
        let selected = self.selected.as_ref() == Some(&self.chats[matches[index]].id)
            || matches!(self.status, Status::Preview);
        let searching = !self.search.read(cx).value().trim().is_empty();
        let start = usize::from(backwards || selected || searching);
        let Some(id) = (start..start + matches.len()).find_map(|step| {
            let delta = if backwards {
                matches.len() - step
            } else {
                step
            };
            let chat = &self.chats[matches[(index + delta) % matches.len()]];
            (searching || !self.settings.collapsed(chat)).then(|| chat.id.clone())
        }) else {
            return;
        };
        if self.search.read(cx).focus_handle(cx).is_focused(window) {
            if !matches!(self.panel, Some(Panel::Sections { .. } | Panel::Feeds)) {
                if searching {
                    if self.panel_is(PanelKind::Find) {
                        self.dismiss_panel(cx);
                    }
                    // Browsing matches should not load threads or add visits.
                    self.navigation.filter_target =
                        Some((self.search.read(cx).value().to_string(), id));
                    self.reveal_active = true;
                    cx.notify();
                } else {
                    if self.selected.as_ref() != Some(&id) {
                        self.record_visit(window, cx);
                    }
                    self.open(id, cx);
                }
            }
        } else {
            self.select(id, window, cx);
        }
    }

    #[cfg(target_os = "macos")]
    pub(super) fn titlebar_drag(&self, el: Stateful<Div>, cx: &Context<Self>) -> Stateful<Div> {
        use gpui_kit::component::InteractiveElementExt as _;
        el.on_double_click(|_, window, _| window.titlebar_double_click())
            .on_mouse_down_out(cx.listener(|s, _, _, _| s.titlebar_drag = false))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|s, _, window, _| {
                    s.titlebar_drag = !window.default_prevented();
                }),
            )
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|s, _, _, _| s.titlebar_drag = false),
            )
            .on_mouse_move(cx.listener(|s, event: &MouseMoveEvent, window, cx| {
                if event.pressed_button != Some(MouseButton::Left) {
                    s.titlebar_drag = false;
                    return;
                }
                if s.titlebar_drag {
                    s.titlebar_drag = false;
                    cx.stop_active_drag(window);
                    window.start_window_move();
                }
            }))
    }

    #[cfg(not(target_os = "macos"))]
    pub(super) fn titlebar_drag(&self, el: Stateful<Div>, _cx: &Context<Self>) -> Stateful<Div> {
        el
    }

    pub(super) fn open_context_menu(
        &mut self,
        position: Point<Pixels>,
        build: impl FnOnce(
            component::menu::PopupMenu,
            &mut Window,
            &mut Context<component::menu::PopupMenu>,
        ) -> component::menu::PopupMenu,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.picker = None;
        let previous_focus = self
            .context_menu
            .as_ref()
            .and_then(|menu| menu.previous_focus.clone())
            .or_else(|| window.focused(cx));
        let restore = previous_focus.clone().unwrap_or_else(|| self.focus.clone());
        let popup = component::menu::PopupMenu::build(window, cx, |menu, window, cx| {
            build(menu.action_context(restore), window, cx)
        });
        if popup.read(cx).is_empty() {
            self.context_menu = None;
            return;
        }
        let subscription = cx.subscribe(&popup, |inbox, popup, _: &DismissEvent, cx| {
            if inbox
                .context_menu
                .as_ref()
                .is_some_and(|m| m.popup == popup)
            {
                inbox.context_menu = None;
                cx.notify();
            }
        });
        popup.focus_handle(cx).focus(window, cx);
        self.context_menu = Some(ContextMenuPopup {
            popup,
            position,
            previous_focus,
            _subscription: subscription,
        });
        cx.notify();
    }

    pub(super) fn bot_badge(id: Option<ElementId>, with_icon: bool, cx: &App) -> AnyElement {
        let theme = cx.theme();
        let badge = div()
            .flex_shrink_0()
            .px_1()
            .py(px(1.))
            .rounded(theme.radius)
            .border_1()
            .border_color(theme.border)
            .bg(theme.muted)
            .font_family(theme.mono_font_family.clone())
            .text_size(px(9.))
            .line_height(px(10.))
            .text_color(theme.muted_foreground)
            .flex()
            .items_center()
            .gap_1()
            .when(with_icon, |el| {
                el.child(Icon::new(IconName::Bot).size(px(10.)))
            })
            .child("BOT");
        match id {
            Some(id) => badge.id(id).test_support().into_any_element(),
            None => badge.into_any_element(),
        }
    }

    pub(super) fn bot_menu_item(
        user: String,
        in_bot_list: bool,
        view: WeakEntity<Self>,
    ) -> component::menu::PopupMenuItem {
        let label = if in_bot_list {
            format!("Unmark @{user} as bot")
        } else {
            format!("Mark @{user} as bot")
        };
        component::menu::PopupMenuItem::new(label).on_click(move |_, window, cx| {
            let _ = view.update(cx, |s, cx| s.toggle_bot(&user, window, cx));
        })
    }

    fn thread(
        &self,
        chat: &Conversation,
        detail_overlay: bool,
        thread_width: Pixels,
        window: &Window,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let theme = cx.theme();
        let short_header = thread_width < window.rem_size() * 30.;
        let show_header_find = !self.settings.keybind_bar
            || window.viewport_size().width < window.rem_size() * WIDE_KEYBIND_BAR_REMS;
        let drop_id = chat.id.clone();
        let name = chat.display_name(self.username.as_deref());
        let offline = matches!(
            self.status,
            Status::Ready {
                thread_offline: true
            }
        ) && self.selected.as_ref() == Some(&chat.id);
        let subtitle = if !chat.headline.is_empty() && chat.headline != chat.topic {
            if chat.topic.is_empty() {
                chat.headline.clone()
            } else {
                format!("{} · {}", chat.headline, chat.topic)
            }
        } else {
            chat.topic.clone()
        };
        let is_channel = chat.kind == crate::chat::ChatKind::Channel;
        let heading = {
            let mut row = div()
                .flex()
                .items_baseline()
                .gap_1p5()
                .min_w_0()
                .overflow_hidden();
            if is_channel && let Some((team, channel)) = name.split_once(" #") {
                row = row
                    .child(
                        div()
                            .id("thread-channel")
                            .test_support()
                            .min_w_0()
                            .flex_shrink_0()
                            .max_w(relative(0.72))
                            .truncate()
                            .text_sm()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(format!("#{channel}")),
                    )
                    .child(metadata(cx).min_w_0().truncate().child(team.to_owned()));
            } else {
                row = row.child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_sm()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(name.clone()),
                );
            }
            row.when(!short_header && !subtitle.is_empty(), |row| {
                row.child(metadata(cx).flex_shrink_0().child("·")).child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child(subtitle.clone()),
                )
            })
        };
        let title_hint = if subtitle.is_empty() {
            name.clone()
        } else {
            format!("{name} · {subtitle}")
        };
        let title = self
            .titlebar_drag(
                div()
                    .id("thread")
                    .h_full()
                    .flex()
                    .items_center()
                    .flex_1()
                    .min_w_0()
                    .mr_1(),
                cx,
            )
            .test_support()
            .aria_label(name)
            .tooltip(move |window, cx| {
                component::tooltip::Tooltip::new(title_hint.clone()).build(window, cx)
            })
            .child(heading);
        let quiet = self.settings.quiet.contains(&chat.id);
        let channel_repo = self.settings.repository_for(&chat.id);
        let show_repo_chip = is_channel
            && !channel_repo.is_empty()
            && !show_header_find
            && !short_header
            && !(self.detail.open && !detail_overlay);
        let minimap = self.timeline_minimap(chat, cx);
        let has_minimap = minimap.is_some();
        let timeline_focused =
            self.focus.is_focused(window) && self.panel.is_none() && self.timeline.cursor.is_some();
        div()
            .on_drop(cx.listener(move |s, files: &ExternalPaths, _, cx| {
                s.stage_files(&drop_id, files.paths().to_vec(), cx)
            }))
            .relative()
            .flex_1()
            .min_w_0()
            .h_full()
            .flex()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .flex()
                    .flex_col()
                    .child(
                        top_rail(cx)
                            .when(timeline_focused, |rail| rail.border_color(theme.primary))
                            .children(self.sidebar_reopen_button(window, cx))
                            .child(title)
                            .when(offline, |row| {
                                row.child(status_chip("CACHED", Some(theme.warning), cx))
                            })
                            .when(chat.muted, |row| row.child(status_chip("MUTED", None, cx)))
                            .when(quiet, |row| row.child(status_chip("QUIET", None, cx)))
                            .when(show_repo_chip, |row| {
                                row.child(
                                    status_chip(channel_repo.to_owned(), None, cx)
                                        .max_w(px(140.))
                                        .truncate(),
                                )
                            })
                            .when(!self.settings.keybind_bar, |row| {
                                row.child(self.link_telemetry(cx))
                            })
                            .when(
                                self.selected.as_ref() == Some(&chat.id)
                                    && self.timeline.next.is_some(),
                                |row| {
                                    row.child(
                                        Button::new("older")
                                            .ghost()
                                            .xsmall()
                                            .label(if self.timeline.loading_older {
                                                "Loading…"
                                            } else if self.timeline.older_error {
                                                "Retry older"
                                            } else {
                                                "Older"
                                            })
                                            .on_click(
                                                cx.listener(|inbox, _, _, cx| inbox.older(cx)),
                                            ),
                                    )
                                },
                            )
                            .when(show_header_find, |row| {
                                row.child(
                                    Button::new("find-message")
                                        .ghost()
                                        .xsmall()
                                        .when(short_header, |b| {
                                            b.icon(IconName::Search)
                                                .accessibility_label("Find messages")
                                        })
                                        .when(!short_header, |b| {
                                            b.label(if cfg!(target_os = "macos") {
                                                "Find  ⌘F"
                                            } else {
                                                "Find  Ctrl+F"
                                            })
                                        })
                                        .tooltip(if cfg!(target_os = "macos") {
                                            "Find messages in this chat · ⌘F"
                                        } else {
                                            "Find messages in this chat · Ctrl+F"
                                        })
                                        .on_click(cx.listener(|inbox, _, window, cx| {
                                            inbox.show_panel(PanelKind::Find, window, cx)
                                        })),
                                )
                            })
                            .child(
                                Button::new("toggle-details")
                                    .ghost()
                                    .xsmall()
                                    .selected(self.detail.open)
                                    .when(short_header, |b| {
                                        b.icon(if self.detail.open {
                                            IconName::PanelRightClose
                                        } else {
                                            IconName::PanelRightOpen
                                        })
                                        .accessibility_label("Inspector")
                                    })
                                    .when(!short_header, |b| b.label("Inspector"))
                                    .tooltip(if cfg!(target_os = "macos") {
                                        "Conversation details and settings  ⌘."
                                    } else {
                                        "Conversation details and settings  Ctrl+."
                                    })
                                    .on_click(cx.listener(|inbox, _, window, cx| {
                                        inbox.toggle_details(window, cx)
                                    })),
                            ),
                    )
                    .when(
                        self.panel_is(PanelKind::Find) && self.showing_thread(cx),
                        |v| v.child(self.find_bar(chat, cx)),
                    )
                    .when(
                        self.timeline.people_only.as_ref() == Some(&chat.id),
                        |view| view.child(self.people_bar(cx)),
                    )
                    .when_some(self.notice(Some(chat)), |view, text| {
                        view.child(
                            div()
                                .px_4()
                                .pt_2()
                                .text_color(theme.muted_foreground)
                                .child(text),
                        )
                    })
                    .child(
                        div()
                            .relative()
                            .flex_1()
                            .min_h_0()
                            .flex()
                            .child(self.message_list(chat, short_header, cx))
                            .children(minimap)
                            .when(
                                self.selected.as_ref() == Some(&chat.id)
                                    && !matches!(self.status, Status::Preview)
                                    && !self.history.is_following_tail(),
                                |pane| {
                                    let base_right = if has_minimap { px(24.) } else { px(16.) };
                                    let pill_right = if detail_overlay && self.detail.open {
                                        detail::WIDTH + base_right
                                    } else {
                                        base_right
                                    };
                                    pane.child(
                                        div()
                                            .occlude()
                                            .absolute()
                                            .right(pill_right)
                                            .bottom_3()
                                            .overflow_hidden()
                                            .rounded(theme.radius)
                                            .bg(theme.popover)
                                            .border_1()
                                            .border_color(theme.border)
                                            .when(theme.shadow, |el| el.shadow_md())
                                            .child(
                                                Button::new("latest")
                                                    .xsmall()
                                                    .ghost()
                                                    .rounded(theme.radius)
                                                    .font_family(theme.mono_font_family.clone())
                                                    .label("↓ LATEST")
                                                    .accessibility_label("Jump to latest")
                                                    .tooltip("Jump to latest")
                                                    .on_click(
                                                        cx.listener(|s, _, _, cx| {
                                                            s.jump_latest(cx)
                                                        }),
                                                    ),
                                            )
                                            .with_animation(
                                                "latest-reveal",
                                                Animation::new(std::time::Duration::from_millis(
                                                    110,
                                                ))
                                                .with_easing(|t| 1. - (1. - t).powi(3)),
                                                |el, delta| {
                                                    el.opacity(delta).mb(px(-4. * (1. - delta)))
                                                },
                                            ),
                                    )
                                },
                            ),
                    )
                    .when(self.selected.as_ref() == Some(&chat.id), |view| {
                        if let Some(draft) = self.drafts.get(&chat.id) {
                            view.child(self.composer(chat, draft, window, cx))
                        } else {
                            view
                        }
                    }),
            )
            .when(self.detail.open, |row| {
                row.child(self.detail_pane(chat, detail_overlay, window, cx))
            })
    }

    fn link_telemetry(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let theme = cx.theme();
        let state = self.connection_state();
        let dot = match state.tone {
            updates::LinkTone::Online => theme.green,
            updates::LinkTone::Syncing => theme.info,
            updates::LinkTone::Offline => theme.warning,
            updates::LinkTone::Error => theme.danger,
            updates::LinkTone::Preview => theme.muted_foreground,
        };
        let is_error = state.tone == updates::LinkTone::Error;
        let can_refresh = self.backend.is_some() && state.detail != crate::rpc::SERVICE_STOPPED;
        let detail = state.detail;
        let display = if is_error { state.detail } else { state.label };
        let aria = format!("{}: {}", state.label, state.detail);
        let border = if is_error {
            theme.danger.opacity(0.6)
        } else {
            theme.border
        };
        let fg = if is_error {
            Self::readable_accent(theme.danger, theme.is_dark())
        } else {
            theme.muted_foreground
        };
        div()
            .id("link-telemetry")
            .when(can_refresh, |el| el.role(Role::Button))
            .test_support()
            .aria_label(aria)
            .flex_shrink_0()
            .h(px(18.))
            .my_auto()
            .px_2()
            .rounded(theme.radius)
            .border_1()
            .border_color(border)
            .bg(theme.sidebar)
            .flex()
            .items_center()
            .gap_1p5()
            .font_family(theme.mono_font_family.clone())
            .text_size(px(11.))
            .line_height(px(11.))
            .text_color(fg)
            .tooltip(move |window, cx| {
                let text = if can_refresh {
                    format!("{detail} · Click to refresh")
                } else {
                    detail.to_owned()
                };
                component::tooltip::Tooltip::new(text).build(window, cx)
            })
            .when(can_refresh, |el| {
                el.cursor_pointer().hover(|s| s.bg(theme.muted)).on_click(
                    cx.listener(|s, _, window, cx| s.refresh(&crate::Refresh, window, cx)),
                )
            })
            .child(if state.tone == updates::LinkTone::Syncing {
                div()
                    .size(px(6.))
                    .flex_shrink_0()
                    .rounded(px(1.))
                    .bg(dot)
                    .with_animation(
                        "telemetry-pulse",
                        Animation::new(std::time::Duration::from_millis(900))
                            .repeat()
                            .with_max_fps(15.)
                            .with_easing(|t| {
                                let wave = if t < 0.5 { t * 2. } else { (1. - t) * 2. };
                                1. - 0.65 * wave
                            }),
                        |el, delta| el.opacity(delta),
                    )
                    .into_any_element()
            } else {
                div()
                    .size(px(6.))
                    .flex_shrink_0()
                    .rounded(px(1.))
                    .bg(dot)
                    .into_any_element()
            })
            .child(div().line_height(px(11.)).child(display))
    }

    fn keybind_bar(
        &self,
        viewport_width: Pixels,
        rem: Pixels,
        window: &Window,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let theme = cx.theme();
        let mac = cfg!(target_os = "macos");
        let wide = viewport_width >= rem * WIDE_KEYBIND_BAR_REMS;
        let extra_wide = viewport_width >= rem * 64.;
        let panel_kind = self.panel.as_ref().map(Panel::kind);
        let attention_count = self.attention.count(&self.chats);
        let viewing_saved =
            panel_kind == Some(PanelKind::Attention) && self.attention.viewing_saved;
        let needs_me_label = if viewing_saved {
            format!("SAVED ({})", self.attention.saved_count(&self.chats))
        } else if attention_count > 99 {
            "NEEDS ME (99+)".to_owned()
        } else if attention_count > 0 {
            format!("NEEDS ME ({attention_count})")
        } else {
            "NEEDS ME".to_owned()
        };
        let key_fg = Self::readable_accent(theme.primary, theme.is_dark());
        let mode_tab =
            |id: &'static str,
             label: String,
             active: bool,
             shortcut: &'static str,
             on_click: fn(&mut Self, &mut Window, &mut Context<Self>)| {
                let hint = format!("{label} · {shortcut}");
                div()
                    .id(id)
                    .role(Role::Button)
                    .aria_label(label.clone())
                    .aria_selected(active)
                    .test_support()
                    .cursor_pointer()
                    .flex_shrink_0()
                    .px_1p5()
                    .py_0p5()
                    .rounded(theme.radius)
                    .when(active, |el| {
                        el.bg(theme.primary)
                            .text_color(theme.primary_foreground)
                            .font_weight(FontWeight::SEMIBOLD)
                    })
                    .when(!active, |el| {
                        el.text_color(theme.muted_foreground)
                            .hover(|s| s.bg(theme.muted).text_color(theme.foreground))
                    })
                    .tooltip(move |window, cx| {
                        component::tooltip::Tooltip::new(hint.clone()).build(window, cx)
                    })
                    .on_click(cx.listener(move |s, _, window, cx| on_click(s, window, cx)))
                    .child(label)
            };
        let item = |id: &'static str,
                    key: &'static str,
                    label: String,
                    active: bool,
                    on_click: fn(&mut Self, &mut Window, &mut Context<Self>)| {
            div()
                .id(id)
                .role(Role::Button)
                .aria_label(label.clone())
                .test_support()
                .cursor_pointer()
                .flex_shrink_0()
                .px_1p5()
                .py_0p5()
                .rounded(theme.radius)
                .when(active, |el| el.bg(theme.accent))
                .hover(|s| s.bg(theme.muted))
                .flex()
                .items_center()
                .gap_1()
                .on_click(cx.listener(move |s, _, window, cx| on_click(s, window, cx)))
                .child(
                    div()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(key_fg)
                        .child(key),
                )
                .child(
                    div()
                        .text_color(if active {
                            theme.foreground
                        } else {
                            theme.muted_foreground
                        })
                        .child(label),
                )
        };
        let hint = |key: &'static str, label: &'static str| {
            div()
                .id(key)
                .test_support()
                .flex_shrink_0()
                .px_1()
                .flex()
                .items_center()
                .gap_1()
                .child(
                    div()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(key_fg)
                        .child(key),
                )
                .child(div().text_color(theme.muted_foreground).child(label))
        };
        let sep = || div().w(px(1.)).h(px(12.)).flex_shrink_0().bg(theme.border);
        let in_chat = matches!(panel_kind, None | Some(PanelKind::Find));
        let cursor = self
            .cursor_message(cx)
            .filter(|_| self.focus.is_focused(window));
        let active_target = self
            .selected
            .as_ref()
            .and_then(|id| self.drafts.get(id))
            .is_some_and(|d| d.target.is_some() && d.sending.is_none());
        let loading_media = self.media.loading();

        let middle = div()
            .flex_1()
            .min_w_0()
            .overflow_hidden()
            .flex()
            .items_center()
            .gap_1p5();
        let middle = match panel_kind {
            Some(PanelKind::Find) => middle
                .child(hint("⏎", "NEXT"))
                .child(hint("⇧⏎", "PREV"))
                .child(item(
                    "kb-close-find",
                    "ESC",
                    "CLOSE".into(),
                    false,
                    |s, w, cx| s.close_panel(w, cx),
                )),
            Some(PanelKind::CatchUp) => middle
                .child(hint("J/K", "MOVE"))
                .child(hint("⏎", "FIRST UNREAD"))
                .child(hint("ESC", "CLOSE")),
            Some(PanelKind::Attention) => middle
                .when(
                    (if self.attention.viewing_saved {
                        self.attention.saved_count(&self.chats)
                    } else {
                        attention_count
                    }) > 0
                        && self.focus.is_focused(window),
                    |bar| {
                        bar.child(hint("↑↓", "MOVE"))
                            .child(hint("⏎", "OPEN"))
                            .child(hint(
                                "S",
                                if self.attention.viewing_saved {
                                    "REMOVE"
                                } else {
                                    "SAVE"
                                },
                            ))
                            .when(!self.attention.viewing_saved, |bar| {
                                bar.child(hint("D", "DONE"))
                            })
                    },
                )
                .child(item(
                    "kb-close-panel",
                    "ESC",
                    "CHAT".into(),
                    false,
                    |s, w, cx| s.close_panel(w, cx),
                )),
            Some(PanelKind::SearchInbox) => middle
                .child(hint("↑↓", "MOVE"))
                .child(hint("⏎", "JUMP"))
                .child(item(
                    "kb-close-panel",
                    "ESC",
                    "CHAT".into(),
                    false,
                    |s, w, cx| s.close_panel(w, cx),
                )),
            Some(PanelKind::Commands) => middle
                .child(hint("↑↓", "MOVE"))
                .child(hint("⏎", "RUN"))
                .child(item(
                    "kb-close-panel",
                    "ESC",
                    "CLOSE".into(),
                    false,
                    |s, w, cx| s.close_panel(w, cx),
                )),
            Some(PanelKind::Settings | PanelKind::Feeds | PanelKind::Sections) => middle.child(
                item("kb-close-panel", "ESC", "CHAT".into(), false, |s, w, cx| {
                    s.close_panel(w, cx)
                }),
            ),
            None if cursor
                .is_some_and(|(chat, i)| self.timeline.listing_prs(chat, chat.messages[i].id)) =>
            {
                middle
                    .child(hint("J/K", "MOVE"))
                    .child(hint("SPACE", "COLLAPSE"))
                    .child(hint(
                        "⏎",
                        if cursor.is_some_and(|(chat, i)| {
                            self.timeline
                                .dependency_group(chat.messages[i].id)
                                .is_some()
                        }) {
                            "DEPS"
                        } else {
                            "POSTS"
                        },
                    ))
            }
            None if cursor.is_some_and(|(chat, i)| self.collapsed_run(chat.messages[i].id)) => {
                middle
                    .child(hint("J/K", "MOVE"))
                    .child(hint("SPACE", "EXPAND"))
                    .child(hint("ESC", "CLEAR"))
            }
            None if let Some((chat, index)) = cursor => {
                let msg = &chat.messages[index];
                let reply = msg.can_react() && self.can_target(&chat.id, actions::Mode::Reply);
                let actions = msg.can_react() && self.can_target(&chat.id, actions::Mode::Choose);
                let react = msg.can_react() && self.can_react(&chat.id);
                middle
                    .child(hint("J/K", "MOVE"))
                    .when(reply, |bar| bar.child(hint("R", "REPLY")))
                    .when(react, |bar| bar.child(hint("E", "REACT")))
                    .when(msg.can_react() && self.can_save_message(), |bar| {
                        bar.child(hint(
                            "S",
                            if self.attention.is_saved(&chat.id, msg.id) {
                                "REMOVE"
                            } else {
                                "SAVE"
                            },
                        ))
                    })
                    .when(actions, |bar| bar.child(hint("M", "ACTIONS")))
                    .when(!msg.body.is_empty(), |bar| bar.child(hint("C", "COPY")))
                    .when(active_target, |bar| bar.child(hint("ESC", "CANCEL")))
                    .when(!active_target, |bar| {
                        bar.child(item(
                            "kb-clear-cursor",
                            "ESC",
                            "CLEAR".into(),
                            false,
                            |s, _, cx| {
                                s.timeline.cursor = None;
                                cx.notify();
                            },
                        ))
                    })
            }
            None => middle
                .child(item(
                    "kb-switch",
                    if mac { "⌘K" } else { "^K" },
                    "SWITCH".into(),
                    false,
                    |_, window, cx| window.dispatch_action(Box::new(crate::FindChat), cx),
                ))
                .when(wide, |bar| {
                    bar.child(item(
                        "kb-find",
                        if mac { "⌘F" } else { "^F" },
                        "FIND".into(),
                        false,
                        |s, window, cx| s.show_panel(PanelKind::Find, window, cx),
                    ))
                })
                .child(item(
                    "kb-details",
                    if mac { "⌘." } else { "^." },
                    "INSPECTOR".into(),
                    self.detail.open,
                    |s, window, cx| s.toggle_details(window, cx),
                ))
                .child(item(
                    "kb-commands",
                    if mac { "⇧⌘P" } else { "^⇧P" },
                    "COMMANDS".into(),
                    false,
                    |s, window, cx| s.show_panel(PanelKind::Commands, window, cx),
                ))
                .when(active_target && extra_wide, |bar| {
                    bar.child(hint("ESC", "CANCEL"))
                }),
        };

        div()
            .id("keybind-bar")
            .test_support()
            .h(px(26.))
            .flex_shrink_0()
            .px_2p5()
            .bg(theme.status_bar)
            .border_t_1()
            .border_color(theme.status_bar_border)
            .overflow_hidden()
            .flex()
            .items_center()
            .gap_1p5()
            .font_family(theme.mono_font_family.clone())
            .text_size(px(11.))
            .child(mode_tab(
                "kb-chat",
                "CHAT".into(),
                in_chat,
                "Esc",
                |s, window, cx| s.close_panel(window, cx),
            ))
            .child(mode_tab(
                "kb-needs-me",
                needs_me_label,
                panel_kind == Some(PanelKind::Attention),
                if viewing_saved {
                    "Esc"
                } else if mac {
                    "⇧⌘I"
                } else {
                    "^⇧I"
                },
                |s, window, cx| {
                    if s.panel_is(PanelKind::Attention) {
                        s.close_panel(window, cx)
                    } else {
                        s.show_attention(false, window, cx)
                    }
                },
            ))
            .when(wide || panel_kind == Some(PanelKind::SearchInbox), |bar| {
                bar.child(mode_tab(
                    "kb-search",
                    "SEARCH".into(),
                    panel_kind == Some(PanelKind::SearchInbox),
                    if mac { "⇧⌘F" } else { "^⇧F" },
                    |s, window, cx| s.show_panel(PanelKind::SearchInbox, window, cx),
                ))
            })
            .child(mode_tab(
                "kb-settings",
                "PREFS".into(),
                panel_kind == Some(PanelKind::Settings),
                if mac { "⌘," } else { "^," },
                |s, window, cx| s.show_panel(PanelKind::Settings, window, cx),
            ))
            .child(sep())
            .child(middle)
            .when_some(self.action_notice.as_ref(), |bar, (label, _)| {
                bar.child(status_chip(*label, Some(theme.foreground), cx))
            })
            .when(loading_media > 0, |bar| {
                bar.child(status_chip(
                    format!("MEDIA {loading_media}/{}", media::MAX_MEDIA_LOADS),
                    Some(theme.info),
                    cx,
                ))
            })
            .child(self.link_telemetry(cx))
    }

    fn notice(&self, chat: Option<&Conversation>) -> Option<&'static str> {
        match self.status {
            Status::Preview => None,
            Status::Starting => Some("Starting Keybase service…"),
            Status::Failed(reason) if self.chats.is_empty() => Some(reason),
            Status::Loading if self.chats.is_empty() => Some("Loading inbox…"),
            _ if self.chats.is_empty() => Some("Your inbox is empty"),
            _ if chat.map(|c| &c.id) != self.selected.as_ref() => {
                Some("Press Enter in search or click a chat to open it.")
            }
            Status::Loading if chat.is_some_and(|c| !c.messages.is_empty()) => None,
            Status::Loading => Some("Loading messages…"),
            Status::Failed(reason) => Some(reason),
            _ if chat.is_some_and(|c| {
                c.messages.is_empty()
                    && self
                        .drafts
                        .get(&c.id)
                        .is_none_or(|d| d.timeline_rows().next().is_none())
            }) =>
            {
                Some("No displayable messages on this page.")
            }
            _ => None,
        }
    }
}

impl Render for Inbox {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let building = (!self.samples.is_empty()).then(Instant::now);
        self.emojis.begin_frame();
        if self.confirm_quit && self.lightbox.take().is_some() {
            self.focus.focus(window, cx);
        }
        self.finish_prepend(window, cx);
        self.check_dwell(window, cx);
        self.sync_detail(window, cx);
        if !self.panel_is(PanelKind::Attention) {
            self.attention.close_summaries();
        }
        if self.has_composer()
            && let Some(id) = self.selected.clone()
        {
            self.draft(&id, window, cx);
        }
        let (chats, active) = self.visible(cx);
        let active = chats.get(active).copied();
        self.layout_bots(active);
        self.fill_compact_history(window, cx);
        let (split, sidebar_width) = if self.sidebar_collapsed {
            (None, px(0.))
        } else {
            let (split, width) = self.split_inbox(chats, active, window, cx);
            (Some(split), width)
        };
        self.reveal_active = false;
        let theme = cx.theme();
        let view = div()
            .relative()
            .size_full()
            .flex()
            .text_sm()
            .bg(theme.background)
            .text_color(theme.foreground)
            .track_focus(&self.focus)
            .capture_key_down(cx.listener(|s, e: &KeyDownEvent, window, cx| {
                if e.keystroke.modifiers != Modifiers::default() {
                    return;
                }
                let key = e.keystroke.key.as_str();
                if matches!(key, "up" | "down" | "enter" | "escape") {
                    let rows = s.recents(window, cx);
                    if !rows.is_empty() {
                        let i = s.navigation.index.min(rows.len() - 1);
                        match key {
                            "up" => s.navigation.index = (i + rows.len() - 1) % rows.len(),
                            "down" => s.navigation.index = (i + 1) % rows.len(),
                            "enter" => s.select(s.chats[rows[i]].id.clone(), window, cx),
                            _ => s.focus.focus(window, cx),
                        }
                        s.navigation
                            .recent_scroll
                            .scroll_to_item(s.navigation.index, ScrollStrategy::Nearest);
                        cx.stop_propagation();
                        cx.notify();
                        return;
                    }
                }
                if s.panel_is(PanelKind::Commands) && matches!(key, "up" | "down") {
                    s.move_command(key == "up", cx);
                    cx.stop_propagation();
                    return;
                }
                if s.panel_is(PanelKind::SearchInbox)
                    && (s.tool_input.read(cx).focus_handle(cx).is_focused(window)
                        || s.focus.is_focused(window))
                {
                    if matches!(key, "up" | "down") {
                        s.move_search_hit(key == "up", cx);
                        cx.stop_propagation();
                        return;
                    }
                    if key == "enter" && s.focus.is_focused(window) {
                        s.open_selected_search_hit(window, cx);
                        cx.stop_propagation();
                        return;
                    }
                }
                if s.panel_is(PanelKind::CatchUp)
                    && s.focus.is_focused(window)
                    && ((e.is_held && key == "enter") || s.catch_up_key(key, window, cx))
                {
                    cx.stop_propagation();
                    return;
                }
                if s.panel_is(PanelKind::Attention)
                    && s.focus.is_focused(window)
                    && ((e.is_held && matches!(key, "enter" | "d" | "s" | "v"))
                        || s.attention_key(key, window, cx))
                {
                    cx.stop_propagation();
                    return;
                }
                if s.search.read(cx).focus_handle(cx).is_focused(window)
                    && !matches!(s.panel, Some(Panel::Sections { .. } | Panel::Feeds))
                    && matches!(key, "up" | "down")
                {
                    s.step(key == "up", window, cx);
                    cx.stop_propagation();
                    return;
                }
                if s.panel.is_none()
                    && s.picker.is_none()
                    && s.context_menu.is_none()
                    && s.focus.is_focused(window)
                {
                    if matches!(key, "j" | "k" | "up" | "down")
                        && s.step_cursor(matches!(key, "k" | "up"), cx)
                    {
                        cx.stop_propagation();
                        return;
                    }
                    if matches!(key, "r" | "e" | "c" | "m" | "s" | "space" | "enter")
                        && ((e.is_held && matches!(key, "s" | "space" | "enter"))
                            || s.cursor_action(key, window, cx))
                    {
                        cx.stop_propagation();
                        return;
                    }
                }
                if key == "escape" && s.picker.is_none() {
                    let has_completion = s
                        .selected
                        .as_ref()
                        .and_then(|id| s.drafts.get(id))
                        .is_some_and(composer::Draft::has_completion);
                    let active_search = s.search.read(cx).focus_handle(cx).is_focused(window)
                        && !s.search.read(cx).value().is_empty();
                    if s.detail
                        .repo_input
                        .read(cx)
                        .focus_handle(cx)
                        .is_focused(window)
                    {
                        s.close_details(window, cx);
                        cx.stop_propagation();
                    } else if s.panel.is_some() {
                        s.close_panel(window, cx);
                        cx.stop_propagation();
                    } else if !active_search && s.cancel_target(window, cx) {
                        cx.stop_propagation();
                    } else if !has_completion
                        && !active_search
                        && s.timeline.cursor.take().is_some()
                    {
                        cx.notify();
                        cx.stop_propagation();
                    } else if s.detail.open && !has_completion && !active_search {
                        s.close_details(window, cx);
                        cx.stop_propagation();
                    } else if !has_completion
                        && s.selected
                            .as_ref()
                            .and_then(|id| s.drafts.get(id))
                            .is_some_and(|d| d.input.read(cx).focus_handle(cx).is_focused(window))
                    {
                        s.focus.focus(window, cx);
                        cx.stop_propagation();
                    }
                }
            }))
            .on_action(cx.listener(Self::refresh))
            .on_action(cx.listener(|inbox, _: &crate::Commands, window, cx| {
                inbox.show_panel(PanelKind::Commands, window, cx)
            }))
            .on_action(cx.listener(|inbox, _: &crate::Preferences, window, cx| {
                inbox.show_panel(PanelKind::Settings, window, cx)
            }))
            .on_action(cx.listener(|inbox, _: &crate::FindMessage, window, cx| {
                inbox.show_panel(PanelKind::Find, window, cx)
            }))
            .on_action(cx.listener(|inbox, _: &crate::SearchInbox, window, cx| {
                inbox.show_panel(PanelKind::SearchInbox, window, cx)
            }))
            .on_action(cx.listener(|inbox, _: &crate::ToggleSidebar, window, cx| {
                inbox.toggle_sidebar(window, cx)
            }))
            .on_action(cx.listener(|inbox, _: &crate::ToggleDetails, window, cx| {
                inbox.toggle_details(window, cx)
            }))
            .on_action(cx.listener(|inbox, _: &FindNext, _, cx| {
                if inbox.panel_is(PanelKind::Find) {
                    inbox.find_next(false, cx);
                }
            }))
            .on_action(cx.listener(|inbox, _: &FindPrevious, _, cx| {
                if inbox.panel_is(PanelKind::Find) {
                    inbox.find_next(true, cx);
                }
            }))
            .on_action(
                cx.listener(|inbox, _: &NeedsMe, window, cx| {
                    inbox.show_attention(false, window, cx)
                }),
            )
            .on_action(
                cx.listener(|inbox, _: &NextUnread, window, cx| inbox.step_unread(window, cx)),
            )
            .on_action(cx.listener(|inbox, _: &crate::Latest, _, cx| inbox.jump_latest(cx)))
            .on_action(cx.listener(|s, _: &crate::NavigateBack, w, cx| s.navigate(false, w, cx)))
            .on_action(cx.listener(|s, _: &crate::NavigateForward, w, cx| s.navigate(true, w, cx)))
            .on_action(cx.listener(|inbox, _: &FindChat, window, cx| {
                if !matches!(inbox.panel, Some(Panel::Sections { .. } | Panel::Feeds)) {
                    inbox.close_panel(window, cx);
                }
                inbox.focus_sidebar_search(window, cx);
            }))
            .on_action(cx.listener(|inbox, _: &NextChat, window, cx| inbox.step(false, window, cx)))
            .on_action(
                cx.listener(|inbox, _: &PreviousChat, window, cx| inbox.step(true, window, cx)),
            );
        let viewport_width = window.viewport_size().width;
        let rem = window.rem_size();
        // Keep at least 22 rem for messages and the composer when docking Inspector.
        let detail_overlay = viewport_width - sidebar_width - detail::WIDTH < rem * 22.;
        let thread_width = viewport_width
            - sidebar_width
            - if self.detail.open && !detail_overlay {
                detail::WIDTH
            } else {
                px(0.)
            };
        let content: AnyElement = match self.panel {
            Some(Panel::CatchUp) => self.catch_up_panel(window, cx).into_any_element(),
            Some(Panel::Attention) => self.attention_panel(window, cx).into_any_element(),
            Some(Panel::SearchInbox { .. }) => {
                self.search_inbox_panel(window, cx).into_any_element()
            }
            Some(Panel::Feeds) => self.feed_editor(window, cx).into_any_element(),
            Some(Panel::Sections { .. }) => self.section_editor(window, cx).into_any_element(),
            Some(Panel::Settings) => self.preferences(window, cx).into_any_element(),
            _ => match active {
                Some(i) => self
                    .thread(&self.chats[i], detail_overlay, thread_width, window, cx)
                    .into_any_element(),
                None => div()
                    .flex_1()
                    .flex()
                    .flex_col()
                    .child(
                        top_rail(cx)
                            .children(self.sidebar_reopen_button(window, cx))
                            .child(self.titlebar_drag(
                                div().id("empty-titlebar").h_full().flex_1().min_w_0(),
                                cx,
                            )),
                    )
                    .child(
                        div()
                            .flex_1()
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_color(theme.muted_foreground)
                            .child(if self.chats.is_empty() {
                                self.notice(None).unwrap_or("No chats")
                            } else {
                                "No matching chats"
                            }),
                    )
                    .into_any_element(),
            },
        };
        let body: AnyElement = if let Some(split) = split {
            split
                .child(component::resizable::resizable_panel().child(content))
                .into_any_element()
        } else {
            div()
                .flex_1()
                .min_w_0()
                .h_full()
                .flex()
                .child(content)
                .into_any_element()
        };
        let view = view
            .child(body)
            .when(self.panel_is(PanelKind::Commands), |root| {
                root.child(self.command_palette(cx))
            });
        if self.confirm_quit && !self.has_pending_send() && !self.has_unsent_drafts(cx) {
            self.confirm_quit = false;
        }
        let view = div()
            .size_full()
            .flex()
            .flex_col()
            .when(self.confirm_quit, |root| {
                root.child(self.quit_notice(window, cx))
            })
            .child(view.min_h_0().flex_1())
            .when(self.settings.keybind_bar, |root| {
                root.child(self.keybind_bar(viewport_width, rem, window, cx))
            })
            .when(!self.settings.keybind_bar, |root| {
                root.when_some(self.action_notice.as_ref(), |root, (label, _)| {
                    root.child(
                        div()
                            .id("action-notice")
                            .test_support()
                            .absolute()
                            .bottom_2()
                            .right_3()
                            .bg(cx.theme().background)
                            .text_color(cx.theme().foreground)
                            .px_2()
                            .py_1()
                            .text_xs()
                            .child(*label),
                    )
                })
            })
            .children(self.picker_view(cx))
            .when_some(self.context_menu.as_ref(), |root, menu| {
                root.child(
                    deferred(
                        anchored()
                            .snap_to_window_with_margin(px(8.))
                            .anchor(Anchor::TopLeft)
                            .position(menu.position)
                            .child(menu.popup.clone()),
                    )
                    .with_priority(1),
                )
            })
            .when_some(self.lightbox.as_ref(), |root, viewer| {
                root.child(
                    div()
                        .absolute()
                        .inset_0()
                        .occlude()
                        .bg(black().opacity(0.74))
                        .px_4()
                        .pt(px(40.))
                        .pb_4()
                        .child(
                            div()
                                .size_full()
                                .border_1()
                                .border_color(theme.border)
                                .rounded(theme.radius)
                                .overflow_hidden()
                                .child(viewer.clone()),
                        ),
                )
            });
        #[cfg(target_os = "macos")]
        let view =
            crate::macos::window_actions(view).on_action(|_: &crate::CloseWindow, window, cx| {
                window.dispatch_action(Box::new(crate::Quit), cx)
            });
        if let Some(start) = building {
            let view_time = start.elapsed();
            for sample in self.samples.drain(..) {
                sample.report(view_time);
            }
        }
        view
    }
}

#[cfg(test)]
mod tests {
    use super::{Backend, Inbox, Status};
    use crate::{chat::Message, init, preview};
    use gpui_kit::{
        AppContext, Focusable, TestAppContext, base::Root, point, px, size, test::TestWindowExt,
    };

    #[gpui_kit::test]
    fn offline_preview_has_no_composer(cx: &mut TestAppContext) {
        cx.update(init);
        let window = cx.open_window(size(px(940.), px(620.)), |window, cx| {
            let view = cx.new(|cx| {
                let mut inbox = Inbox::new(preview::conversations(), window, cx);
                inbox.selected = Some("api".into());
                inbox
            });
            Root::new(view, window, cx)
        });
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            assert!(window.try_find("thread").is_some());
            assert!(window.try_find("composer").is_none());
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn filtering_preserves_the_loaded_thread(cx: &mut TestAppContext) {
        cx.update(init);
        let mut history = None;
        let window = cx.open_window(size(px(940.), px(620.)), |window, cx| {
            let view = cx.new(|cx| {
                let mut chats = preview::conversations();
                for chat in &mut chats {
                    chat.messages.clear();
                }
                chats[0].messages = (0..40)
                    .map(|i| Message {
                        author: "maya".into(),
                        time: "09:00".into(),
                        id: i + 1,
                        body: format!("Line {i}"),
                        ..Default::default()
                    })
                    .collect();
                let mut inbox = Inbox::new(chats, window, cx);
                inbox.status = Status::Ready {
                    thread_offline: false,
                };
                inbox.selected = Some("api".into());
                inbox.history.reset(40);
                inbox.history.set_follow_mode(super::FollowMode::Tail);
                history = Some(inbox.history.clone());
                inbox
            });
            Root::new(view, window, cx)
        });
        let history = history.unwrap();
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            let initial = history.logical_scroll_top();
            assert!(initial.item_ix > 0);
            window.click("search", cx);
            window.input("builds", cx);
            assert_eq!(window.find("thread").label(), Some("forge #builds"));
            window.click("toggle-details", cx);
            assert!(window.try_find("detail-people-only").is_none());
            window.click("close-details", cx);
            window.click("search", cx);
            window.press("escape", cx);
            assert_eq!(window.find("thread").label(), Some("forge #api"));
            assert_eq!(history.logical_scroll_top().item_ix, initial.item_ix);
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn quick_switcher_arrows_and_next_unread_navigation(cx: &mut TestAppContext) {
        cx.update(init);
        let mut entity = None;
        let window = cx.open_window(size(px(940.), px(620.)), |window, cx| {
            let view = cx.new(|cx| {
                let mut chats = preview::conversations();
                for chat in &mut chats {
                    chat.read = chat.latest;
                }
                chats[1].read = chats[1].latest.saturating_sub(1);
                chats[2].read = chats[2].latest.saturating_sub(1);
                let mut inbox = Inbox::new(chats, window, cx);
                inbox.selected = Some(inbox.chats[0].id.clone());
                inbox
            });
            entity = Some(view.clone());
            Root::new(view, window, cx)
        });
        let entity = entity.unwrap();
        let ids: Vec<String> = cx.read_entity(&entity, |inbox, _| {
            inbox.chats.iter().map(|c| c.id.clone()).collect()
        });
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            window.press(
                if cfg!(target_os = "macos") {
                    "cmd-k"
                } else {
                    "ctrl-k"
                },
                cx,
            );
            window.press("down", cx);
            assert_eq!(entity.read(cx).selected.as_deref(), Some(ids[1].as_str()));
            window.press("up", cx);
            assert_eq!(entity.read(cx).selected.as_deref(), Some(ids[0].as_str()));
            window.press("escape", cx);

            // Alt+Shift+Down jumps between unread chats and wraps.
            window.press("alt-shift-down", cx);
            assert_eq!(entity.read(cx).selected.as_deref(), Some(ids[1].as_str()));
            window.press("alt-shift-down", cx);
            assert_eq!(entity.read(cx).selected.as_deref(), Some(ids[2].as_str()));
            window.press("alt-shift-down", cx);
            assert_eq!(entity.read(cx).selected.as_deref(), Some(ids[1].as_str()));
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn starting_state_transitions_to_failed_or_loading(cx: &mut TestAppContext) {
        cx.update(init);
        let mut entity = None;
        let window = cx.open_window(size(px(940.), px(620.)), |window, cx| {
            let view = cx.new(|cx| Inbox::starting(window, cx));
            entity = Some(view.clone());
            Root::new(view, window, cx)
        });
        let entity = entity.unwrap();
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            assert_eq!(
                entity.read(cx).notice(None),
                Some("Starting Keybase service…")
            );
            assert_eq!(entity.read(cx).connection_label(), "Starting service…");
            assert_eq!(
                window.find("link-telemetry").label(),
                Some("STARTING: Starting service…")
            );
            assert!(window.try_find("refresh").is_none());
            entity.update(cx, |inbox, cx| {
                inbox.attach_backend(Err("Helper failed to start"), cx);
            });
            window.render_frame(cx);
            assert_eq!(entity.read(cx).notice(None), Some("Helper failed to start"));
            assert_eq!(entity.read(cx).connection_label(), "Service unavailable");
            assert_eq!(
                window.find("link-telemetry").label(),
                Some("DISCONNECTED: Service unavailable")
            );
            assert!(window.try_find("refresh").is_none());

            entity.update(cx, |inbox, cx| {
                inbox.settings.keybind_bar = false;
                inbox.attach_backend(Ok(super::Backend("unused".into())), cx);
            });
            window.render_frame(cx);
            assert_eq!(entity.read(cx).notice(None), Some("Loading inbox…"));
            assert!(window.try_find("refresh").is_some());
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn console_theme_telemetry_and_keybind_bar(cx: &mut TestAppContext) {
        cx.update(init);
        let mut entity = None;
        let window = cx.open_window(size(px(940.), px(620.)), |window, cx| {
            let view = cx.new(|cx| {
                let mut inbox = Inbox::new(preview::conversations(), window, cx);
                inbox.selected = Some("api".into());
                inbox
            });
            entity = Some(view.clone());
            Root::new(view, window, cx)
        });
        let entity = entity.unwrap();
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            assert_eq!(
                window.find("link-telemetry").label(),
                Some("PREVIEW: Offline preview · Sample chats")
            );
            assert!(window.try_find("keybind-bar").is_some());
            // Sidebar omits controls that live in the bottom mode/keybind rail.
            assert!(window.try_find("commands").is_none());
            assert!(window.try_find("settings").is_none());
            assert!(window.try_find("needs-me").is_none());
            assert!(window.try_find("kb-chat").is_some());
            // Context-sensitive hints adapt when entering Find or Needs me.
            window.click("kb-find", cx);
            window.render_frame(cx);
            assert!(window.try_find("kb-close-find").is_some());
            window.click("kb-close-find", cx);
            window.render_frame(cx);
            assert!(window.try_find("kb-close-find").is_none());
            window.click("kb-needs-me", cx);
            window.render_frame(cx);
            assert!(window.try_find("kb-close-panel").is_some());
            window.click("kb-chat", cx);
            window.render_frame(cx);
            assert!(window.try_find("thread").is_some());
            // Clicking INSPECTOR in the keybind bar toggles the detail pane.
            window.click("kb-details", cx);
            window.render_frame(cx);
            assert!(window.try_find("detail-pane").is_some());
            // Clicking PREFS opens Preferences and Code blocks remains visible above fold.
            window.click("kb-settings", cx);
            window.render_frame(cx);
            assert!(window.find("Code blocks").visible());
            // Selecting Console dark theme applies sharp instrument radii and flat shadows.
            window.click("Dark", cx);
            window.render_frame(cx);
            let dark_picker = entity.read(cx).dark_theme_picker.as_ref().unwrap().clone();
            dark_picker.update(cx, |_, cx| {
                cx.emit(gpui_kit::component::select::SelectEvent::<
                    gpui_kit::component::select::SearchableVec<String>,
                >::Confirm(Some("Console".into())))
            });
        })
        .unwrap();
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            let theme = gpui_kit::component::Theme::global(cx);
            assert_eq!(theme.theme_name().as_ref(), "Console");
            assert_eq!(theme.radius, px(2.));
            assert_eq!(theme.radius_lg, px(3.));
            assert!(!theme.shadow);
            // Switching to Light + Console Light also applies sharp radii.
            window.click("Light", cx);
            window.render_frame(cx);
            let light_picker = entity.read(cx).light_theme_picker.as_ref().unwrap().clone();
            light_picker.update(cx, |_, cx| {
                cx.emit(gpui_kit::component::select::SelectEvent::<
                    gpui_kit::component::select::SearchableVec<String>,
                >::Confirm(Some("Console Light".into())))
            });
        })
        .unwrap();
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            let theme = gpui_kit::component::Theme::global(cx);
            assert_eq!(theme.theme_name().as_ref(), "Console Light");
            assert_eq!(theme.radius, px(2.));
            assert_eq!(theme.radius_lg, px(3.));
            assert!(!theme.shadow);
            // Toggling Shortcut bar hides the footer cleanly, restores sidebar controls, and moves telemetry to thread header.
            window.click("Shortcut bar", cx);
            window.render_frame(cx);
            assert!(window.try_find("keybind-bar").is_none());
            assert!(window.try_find("commands").is_some());
            assert!(window.try_find("settings").is_some());
            assert!(window.try_find("needs-me").is_some());
            window.click("close-panel", cx);
            window.render_frame(cx);
            assert_eq!(
                window.find("link-telemetry").label(),
                Some("PREVIEW: Offline preview · Sample chats")
            );
            assert!(window.try_find("find-message").is_some());
            // Marking a user as a bot shows BOT badges in both transcript and sidebar DM rows.
            entity.update(cx, |inbox, cx| {
                inbox.username = Some("you".into());
                inbox.toggle_bot("you", window, cx); // self is ignored
                assert!(!inbox.settings.bots.contains("you"));
                inbox.toggle_bot("maya", window, cx);
                assert!(inbox.settings.bots.contains("maya"));
            });
            window.render_frame(cx);
            assert!(window.try_find("sidebar-bot-dm-1").is_some());
            window.click("dm-1", cx);
            window.render_frame(cx);
            assert!(window.try_find(("sender-bot-badge", 1usize)).is_some());
            entity.update(cx, |inbox, cx| inbox.toggle_bot("maya", window, cx));
            window.render_frame(cx);
            assert!(window.try_find("sidebar-bot-dm-1").is_none());
            assert!(window.try_find(("sender-bot-badge", 1usize)).is_none());
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn sidebar_bot_changes_survive_saving_a_dirty_feed_editor(cx: &mut TestAppContext) {
        cx.update(init);
        let mut entity = None;
        let window = cx.open_window(size(px(1040.), px(640.)), |w, cx| {
            let view = cx.new(|cx| Inbox::new(preview::conversations(), w, cx));
            entity = Some(view.clone());
            Root::new(view, w, cx)
        });
        let entity = entity.unwrap();
        cx.update_window(window.into(), |_, w, cx| {
            entity.update(cx, |s, cx| s.show_panel(super::PanelKind::Feeds, w, cx));
            w.render_frame(cx);
            w.click("bots", cx);
            w.input("autobot", cx);
            w.right_click("dm-1", cx);
            w.within("popup-menu").click(3usize, cx);
        })
        .unwrap();
        cx.update_window(window.into(), |_, w, cx| {
            assert_eq!(entity.read(cx).settings.bots, ["maya".into()].into());
            w.click("save-bots", cx);
            assert_eq!(
                entity.read(cx).settings.bots,
                ["autobot".into(), "maya".into()].into()
            );
            entity.update(cx, |s, cx| {
                s.tool_input
                    .update(cx, |input, cx| input.set_value("@MAYA, other", w, cx));
                s.toggle_bot("maya", w, cx);
            });
            assert_eq!(entity.read(cx).settings.bots, ["autobot".into()].into());
            w.click("save-bots", cx);
            assert_eq!(entity.read(cx).settings.bots, ["other".into()].into());
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn right_click_bot_menus_survive_sidebar_resort_and_skip_system_rows(cx: &mut TestAppContext) {
        cx.update(init);
        let mut entity = None;
        let window = cx.open_window(size(px(1080.), px(640.)), |window, cx| {
            let view = cx.new(|cx| {
                let mut chats = preview::conversations();
                if let Some(dm) = chats.iter_mut().find(|c| c.id == "dm-1") {
                    dm.messages.push(crate::chat::Message {
                        id: 99,
                        author: "Keybase".into(),
                        time: "10:15".into(),
                        day: "Today".into(),
                        timestamp: 9_999_999,
                        body: "Message unavailable".into(),
                        ..Default::default()
                    });
                }
                let mut inbox = Inbox::new(chats, window, cx);
                inbox.username = Some("you".into());
                inbox.selected = Some("dm-1".into());
                inbox
            });
            entity = Some(view.clone());
            Root::new(view, window, cx)
        });
        let entity = entity.unwrap();
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            // 1. System "Keybase" error row does not offer a bot context menu.
            window.right_click(("sender-name", 99usize), cx);
            window.render_frame(cx);
            assert!(window.try_find("popup-menu").is_none());

            // 2. Right-clicking a transcript sender name marks them as a bot.
            window.right_click(("sender-name", 1usize), cx);
            window.render_frame(cx);
            assert!(window.find("popup-menu").visible());
            window.within("popup-menu").click(0usize, cx);
        })
        .unwrap();
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            assert!(entity.read(cx).settings.bots.contains("maya"));
            assert!(window.try_find(("sender-bot-badge", 1usize)).is_some());
            assert!(window.try_find("sidebar-bot-dm-1").is_some());
            assert!(window.try_find("popup-menu").is_none());

            // 3. Right-clicking a sidebar 1:1 DM row stays open and clickable even after a re-sort.
            window.right_click("dm-1", cx);
            window.render_frame(cx);
            assert!(window.find("popup-menu").visible());
            entity.update(cx, |inbox, cx| {
                if let Some(other) = inbox.chats.iter_mut().find(|c| c.id == "dm-2") {
                    other.activity = i64::MAX / 2;
                }
                inbox.sort_chats();
                cx.notify();
            });
            window.render_frame(cx);
            assert!(window.find("popup-menu").visible());
            // Items: 0=Pin, 1=Quiet, 2=Separator, 3=Unmark @maya as bot.
            window.within("popup-menu").click(3usize, cx);
        })
        .unwrap();
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            assert!(!entity.read(cx).settings.bots.contains("maya"));
            assert!(window.try_find("sidebar-bot-dm-1").is_none());
            assert!(window.try_find("popup-menu").is_none());
            // Focus returns to the inbox after dismissing the context menu.
            assert!(entity.read(cx).focus.is_focused(window));

            // 4. Right-clicking a Detail Pane member marks them as a bot.
            window.click("toggle-details", cx);
            window.render_frame(cx);
            window.right_click(("detail-member", 0usize), cx);
            window.render_frame(cx);
            assert!(window.find("popup-menu").visible());
            window.within("popup-menu").click(0usize, cx);
        })
        .unwrap();
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            assert!(entity.read(cx).settings.bots.contains("maya"));
            assert!(window.try_find("detail-bot-maya").is_some());
            assert!(window.try_find("popup-menu").is_none());
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn instrument_chrome_fits_narrow_and_scaled_viewports(cx: &mut TestAppContext) {
        cx.update(init);
        let mut entity = None;
        let window = cx.open_window(size(px(880.), px(520.)), |window, cx| {
            let view = cx.new(|cx| {
                let mut chats = preview::conversations();
                chats[0].name = "super-long-organization-name #extremely-long-channel-title".into();
                chats[0].topic = "A very long channel topic that must truncate cleanly".into();
                let mut inbox = Inbox::new(chats, window, cx);
                inbox.selected = Some("api".into());
                inbox.settings.repository = "organization/very-long-repository-name".into();
                inbox.detail.open = true;
                inbox
            });
            entity = Some(view.clone());
            Root::new(view, window, cx)
        });
        let entity = entity.unwrap();
        // Check 100% scale at 880px and 120% scale at 880px and 720px.
        for (width, scale) in [(880., 16.), (880., 19.2), (720., 19.2)] {
            cx.simulate_window_resize(window.into(), size(px(width), px(440.)));
            cx.update_window(window.into(), |_, w, cx| {
                gpui_kit::component::Theme::update(cx, |theme| theme.font_size = px(scale));
                w.render_frame(cx);
                let telemetry = w.find("link-telemetry").bounds();
                assert!(
                    telemetry.right() <= px(width),
                    "telemetry clipped at {width}px (rem={scale}): {telemetry:?}"
                );
                let bar = w.find("keybind-bar").bounds();
                assert!(telemetry.right() <= bar.right());
                let details_btn = w.find("toggle-details").bounds();
                assert!(details_btn.right() <= px(width));
                let thread = w.find("thread").bounds();
                assert_eq!(thread.size.height, super::TOP_RAIL_HEIGHT - px(1.));
                if width == 720. {
                    assert_eq!(w.find("toggle-details").label(), Some("Inspector"));
                    assert_eq!(w.find("find-message").label(), Some("Find messages"));
                    assert!(w.find("thread-channel").bounds().size.width >= px(90.));
                }
            })
            .unwrap();
        }
        // Docked Inspector shares the same top rail baseline at wide width.
        cx.simulate_window_resize(window.into(), size(px(1100.), px(620.)));
        cx.update_window(window.into(), |_, w, cx| {
            gpui_kit::component::Theme::update(cx, |theme| theme.font_size = px(16.));
            w.render_frame(cx);
            assert_eq!(
                w.find("detail-pane").bounds().top(),
                w.find("sidebar").bounds().top()
            );
            assert_eq!(
                w.find("thread").bounds().bottom(),
                w.find("sidebar-drag").bounds().bottom()
            );
            let _ = &entity;
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn collapsible_sidebar_docks_inspector_and_reopens_on_switch(cx: &mut TestAppContext) {
        cx.update(init);
        let mut entity = None;
        let window = cx.open_window(size(px(820.), px(560.)), |window, cx| {
            let view = cx.new(|cx| {
                let mut chats = preview::conversations();
                chats[1].read = 0;
                let mut inbox = Inbox::new(chats, window, cx);
                inbox.backend = Some(Backend("unused".into()));
                inbox.selected = Some("api".into());
                inbox.detail.open = true;
                inbox
            });
            entity = Some(view.clone());
            Root::new(view, window, cx)
        });
        let entity = entity.unwrap();
        let toggle = if cfg!(target_os = "macos") {
            "cmd-b"
        } else {
            "ctrl-b"
        };
        let switch = if cfg!(target_os = "macos") {
            "cmd-k"
        } else {
            "ctrl-k"
        };
        cx.update_window(window.into(), |_, w, cx| {
            w.render_frame(cx);
            assert!(w.try_find("sidebar").is_some());
            // At 820px with sidebar open, Inspector overlays the composer.
            assert!(w.find("composer").bounds().right() > w.find("detail-pane").bounds().left());
            // Collapsing sidebar frees room so Inspector docks beside the composer.
            w.press(toggle, cx);
            w.render_frame(cx);
            assert!(entity.read(cx).sidebar_collapsed);
            assert!(w.try_find("sidebar").is_none());
            assert!(w.find("toggle-sidebar").visible());
            assert!(w.find("composer").bounds().right() <= w.find("detail-pane").bounds().left());
            // Cmd+K automatically re-expands the sidebar and focuses filter search.
            w.press(switch, cx);
            w.render_frame(cx);
            assert!(!entity.read(cx).sidebar_collapsed);
            assert!(w.try_find("sidebar").is_some());
            assert!(
                entity
                    .read(cx)
                    .search
                    .read(cx)
                    .focus_handle(cx)
                    .is_focused(w)
            );
            // Collapsing while search is focused moves focus to inbox so shortcuts stay live.
            w.press(toggle, cx);
            w.render_frame(cx);
            assert!(entity.read(cx).sidebar_collapsed);
            assert!(entity.read(cx).focus.is_focused(w));
            w.press(toggle, cx);
            w.render_frame(cx);
            assert!(!entity.read(cx).sidebar_collapsed);
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn keyboard_cursor_actions_and_canvas_minimap_jump(cx: &mut TestAppContext) {
        cx.update(init);
        let mut entity = None;
        let window = cx.open_window(size(px(940.), px(620.)), |window, cx| {
            let view = cx.new(|cx| {
                let mut chats = preview::conversations();
                chats[0].messages[0].body = "@you check the deploy logs".into();
                let mut inbox = Inbox::new(chats, window, cx);
                inbox.backend = Some(Backend("unused".into()));
                inbox.status = Status::Ready {
                    thread_offline: false,
                };
                inbox.selected = Some("api".into());
                inbox.username = Some("you".into());
                inbox.history.reset(inbox.chats[0].messages.len());
                inbox
            });
            entity = Some(view.clone());
            Root::new(view, window, cx)
        });
        let entity = entity.unwrap();
        cx.update_window(window.into(), |_, w, cx| {
            w.render_frame(cx);
            // @you mention produces the canvas minimap rail.
            let minimap = w.find("timeline-minimap").bounds();
            assert!(minimap.size.width >= px(8.) && minimap.size.height > px(100.));
            // Clicking near the top of the minimap jumps to the first message.
            w.click_at("timeline-minimap", point(px(5.), px(6.)), cx);
            w.render_frame(cx);
            assert_eq!(entity.read(cx).find_hit, Some(1));

            // Focus composer, then Escape drops back to timeline focus so k/j step messages.
            let input = entity.read(cx).drafts["api"].input.clone();
            input.read(cx).focus_handle(cx).focus(w, cx);
            w.press("escape", cx);
            assert!(entity.read(cx).focus.is_focused(w));
            w.press("k", cx);
            w.render_frame(cx);
            let last_id = entity.read(cx).chats[0].messages.last().unwrap().id;
            assert_eq!(entity.read(cx).timeline.cursor, Some(last_id));
            assert!(w.find("cursor-rail").visible());
            assert!(w.try_find("kb-clear-cursor").is_some());

            w.click_at("timeline-minimap", point(px(5.), px(6.)), cx);
            assert_eq!(entity.read(cx).timeline.cursor, Some(1));
            w.press("j", cx);
            assert_eq!(entity.read(cx).timeline.cursor, Some(2));
            w.press("escape", cx);
            w.press("k", cx);

            // Step up one message and press 'c' to copy its body.
            w.press("k", cx);
            w.render_frame(cx);
            let prev_msg =
                &entity.read(cx).chats[0].messages[entity.read(cx).chats[0].messages.len() - 2];
            let expected_body = prev_msg.body.clone();
            assert_eq!(entity.read(cx).timeline.cursor, Some(prev_msg.id));
            w.press("c", cx);
            w.render_frame(cx);
            assert_eq!(
                cx.read_from_clipboard().unwrap().text().as_deref(),
                Some(expected_body.as_str())
            );
            assert!(entity.read(cx).action_notice.is_some());
            entity.update(cx, |s, cx| {
                s.attention_account(vec![7], cx);
                s.settings.keybind_bar = false;
                cx.notify();
            });
            w.press("s", cx);
            w.render_frame(cx);
            assert!(entity.read(cx).attention.is_saved("api", 4));
            assert!(w.find("action-notice").visible());
            w.press("m", cx);
            w.click("save-message", cx);
            assert!(!entity.read(cx).attention.is_saved("api", 4));
            entity.update(cx, |s, cx| {
                s.settings.keybind_bar = true;
                cx.notify();
            });

            // Focusing composer hides cursor-only hints in keybind_bar.
            input.read(cx).focus_handle(cx).focus(w, cx);
            w.render_frame(cx);
            assert!(w.try_find("kb-clear-cursor").is_none());
            // Returning focus to timeline restores cursor hints and keeps telemetry unclipped at 720px @ 120%.
            entity.read(cx).focus.clone().focus(w, cx);
            gpui_kit::component::Theme::update(cx, |theme| theme.font_size = px(19.2));
            w.render_frame(cx);
            let telemetry = w.find("link-telemetry").bounds();
            assert!(telemetry.right() <= w.find("keybind-bar").bounds().right());
            gpui_kit::component::Theme::update(cx, |theme| theme.font_size = px(16.));
            w.render_frame(cx);

            for key in ["R", "E", "M", "C"] {
                assert!(w.try_find(key).is_some());
            }
            entity.update(cx, |s, cx| {
                s.inbox_offline = true;
                cx.notify();
            });
            w.render_frame(cx);
            for key in ["R", "E", "M"] {
                assert!(w.try_find(key).is_none());
            }
            assert!(w.try_find("C").is_some());

            // An active edit is protected when pressing 'r' on a cursored message.
            entity.update(cx, |s, cx| {
                s.inbox_offline = false;
                s.choose("api", last_id, cx);
                s.set_mode("api", Some(super::actions::Mode::Edit), w, cx);
                s.focus.focus(w, cx);
                cx.notify();
            });
            w.render_frame(cx);
            assert!(w.try_find("R").is_none());
            assert!(w.try_find("M").is_none());
            assert!(w.try_find("E").is_some());
            assert!(w.try_find("kb-clear-cursor").is_none());
            w.press("r", cx);
            assert_eq!(
                entity.read(cx).drafts["api"].target.as_ref().unwrap().mode,
                super::actions::Mode::Edit
            );
            w.press("escape", cx);
            assert!(entity.read(cx).drafts["api"].target.is_none());

            // Press 'r' when no edit is active to start replying to the cursored message.
            w.press("r", cx);
            w.render_frame(cx);
            assert!(entity.read(cx).timeline.cursor.is_none());
            assert_eq!(
                entity.read(cx).drafts["api"].target.as_ref().unwrap().mode,
                super::actions::Mode::Reply
            );
            w.press("escape", cx);
            assert!(entity.read(cx).drafts["api"].target.is_none());

            // Escape clears cursor before closing Inspector.
            entity.update(cx, |s, cx| {
                s.detail.open = true;
                s.focus.focus(w, cx);
                cx.notify();
            });
            w.render_frame(cx);
            w.press("k", cx);
            w.render_frame(cx);
            assert!(entity.read(cx).timeline.cursor.is_some());
            w.press("escape", cx);
            assert!(entity.read(cx).timeline.cursor.is_none());
            assert!(entity.read(cx).detail.open);

            entity.update(cx, |s, _| {
                let message = s.chats[0].messages.last_mut().unwrap();
                message.meta.text = false;
                message.body.clear();
            });
            w.press("k", cx);
            w.render_frame(cx);
            for key in ["R", "E", "M", "C"] {
                assert!(w.try_find(key).is_none());
            }
        })
        .unwrap();
    }
}
