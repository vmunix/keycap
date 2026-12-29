use super::*;
use crate::{
    chat::ChatKind,
    settings::{ChatOrder, Grouping},
};
use gpui_kit::component::{
    menu::{DropdownMenu, PopupMenu, PopupMenuItem},
    resizable::{ResizablePanelGroup, h_resizable, resizable_panel, v_resizable},
    tooltip::Tooltip,
};
use std::cmp::Reverse;

enum Row {
    Heading(&'static str, usize),
    Section(Group, usize),
    Chat(usize),
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Group {
    Pinned,
    Personal(usize),
    Feeds,
    Regular(usize, &'static str),
}

impl Group {
    fn heading(self) -> &'static str {
        match self {
            Self::Pinned => "Pinned",
            Self::Regular(_, name) => name,
            _ => unreachable!(),
        }
    }
}

impl Settings {
    fn section(&self, chat: &Conversation) -> Group {
        let id = &chat.id;
        let kind = chat.kind;
        if self.pins.contains(id) {
            return Group::Pinned;
        }
        if let Some(i) = self.personal(id) {
            return Group::Personal(i);
        }
        if self.quiet.contains(id) {
            return Group::Feeds;
        }
        match (self.grouping, kind) {
            (Grouping::Combined, _) => Group::Regular(1, "Conversations"),
            (Grouping::ChannelsFirst, ChatKind::Channel) => Group::Regular(1, "Channels"),
            (Grouping::DmsFirst, ChatKind::Channel) => Group::Regular(2, "Channels"),
            (Grouping::DmsFirst, ChatKind::Direct) => Group::Regular(1, "Direct messages"),
            (Grouping::ChannelsFirst, ChatKind::Direct) => Group::Regular(2, "Direct messages"),
        }
    }

    pub(super) fn collapsed(&self, chat: &Conversation) -> bool {
        match self.section(chat) {
            Group::Personal(i) => self.sections[i].collapsed,
            Group::Feeds => self.feeds_collapsed,
            _ => false,
        }
    }

    pub(super) fn signals_unread(&self, chat: &Conversation) -> bool {
        chat.read < chat.latest && !chat.muted && !self.quiet.contains(&chat.id)
    }

    // Sort once per inbox or preference change. Filtering and keyboard
    // navigation then operate on the same sequence as the sidebar.
    pub(super) fn arrange(&self, chats: &mut [Conversation], username: Option<&str>) {
        chats.sort_by_cached_key(|chat| {
            let group = self.section(chat);
            let quiet = self.quiet.contains(&chat.id);
            let pin = self.pins.iter().position(|id| id == &chat.id);
            let read = self.order == ChatOrder::Unread && !self.signals_unread(chat);
            let recent =
                (!quiet && self.order != ChatOrder::Alphabetical).then_some(Reverse(chat.activity));
            (
                group,
                pin,
                quiet && self.order != ChatOrder::Alphabetical,
                read,
                recent,
                chat.display_name(username).to_lowercase(),
                chat.id.clone(),
            )
        });
    }
}

impl Inbox {
    pub(super) fn sort_chats(&mut self) {
        self.settings
            .arrange(&mut self.chats, self.username.as_deref());
    }

    pub(super) fn arrange(&mut self, cx: &mut Context<Self>) {
        for scroll in &self.list_scroll {
            scroll.scroll_to_item(0, ScrollStrategy::Top);
        }
        self.apply_sidebar(cx);
    }

    fn apply_sidebar(&mut self, cx: &mut Context<Self>) {
        if matches!(self.status, Status::Preview) && self.selected.is_none() {
            self.selected = self.active_chat(cx).map(|c| c.id.clone());
        }
        self.sort_chats();
        self.persist_settings(cx);
    }

    pub(super) fn toggle_pin(&mut self, id: &str, cx: &mut Context<Self>) {
        let pins = &mut self.settings.pins;
        if let Some(i) = pins.iter().position(|p| p == id) {
            pins.remove(i);
        } else {
            pins.push(id.to_owned());
        }
        self.apply_sidebar(cx);
    }

    pub(super) fn split_inbox(
        &self,
        chats: Vec<usize>,
        active: Option<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> (ResizablePanelGroup, Pixels) {
        let rem = window.rem_size();
        let min = rem * 14.;
        let max = (window.viewport_size().width - px(420.)).clamp(min, rem * 32.);
        let view = cx.weak_entity();
        // A fixed panel remembers its first measured width. Reset just the splitter
        // when the saved width fits again or the user changes UI scale.
        let width = (rem * self.settings.sidebar_width_rem).clamp(min, max);
        let state = window.use_keyed_state(
            ("sidebar-width", width.as_f32().round() as usize),
            cx,
            |_, _| Default::default(),
        );
        let split = h_resizable("inbox-split")
            .with_state(&state)
            .with_handle_appearance(std::rc::Rc::new(|handle, _, cx| {
                let engaged = handle.state() != gpui_kit::base::ResizeHandleState::Idle;
                Some(
                    div()
                        .flex_none()
                        .h_full()
                        .w(px(if engaged { 2. } else { 1. }))
                        .ml(px(if engaged { -1. } else { 0. }))
                        .bg(if engaged {
                            cx.theme().primary
                        } else {
                            cx.theme().sidebar_border
                        })
                        .into_any_element(),
                )
            }))
            .child(
                resizable_panel()
                    .fixed()
                    .size(width)
                    .size_range(min..max)
                    .child(self.sidebar(chats, active, width < rem * 16., window, cx)),
            )
            .on_resize(move |state, _, cx| {
                if rem > px(0.) {
                    let width = state.read(cx).sizes()[0] / rem;
                    if width.is_finite() && width > 0. {
                        let _ = view.update(cx, |inbox, cx| {
                            inbox.settings.sidebar_width_rem = width;
                            inbox.persist_settings(cx);
                            inbox.history.remeasure();
                        });
                    }
                }
            });
        (split, width)
    }

    fn organize(&self, compact: bool, cx: &Context<Self>) -> impl IntoElement + use<> {
        fn choices<T: Copy + PartialEq + 'static>(
            view: WeakEntity<Inbox>,
            current: T,
            options: [(T, &'static str); 3],
            set: fn(&mut Settings, T),
        ) -> impl Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu {
            move |mut menu, _, _| {
                for (value, label) in options {
                    let view = view.clone();
                    menu = menu.item(
                        PopupMenuItem::new(label)
                            .checked(current == value)
                            .on_click(move |_, _, cx| {
                                let _ = view.update(cx, |s, cx| {
                                    set(&mut s.settings, value);
                                    s.arrange(cx);
                                });
                            }),
                    );
                }
                menu
            }
        }

        let view = cx.weak_entity();
        let grouping = self.settings.grouping;
        let order = self.settings.order;
        Button::new("organize")
            .small()
            .compact()
            .ghost()
            .tab_stop(false)
            .accessibility_label("Organize conversations")
            .map(|button| {
                if compact {
                    button.icon(IconName::Settings2)
                } else {
                    button
                        .label("Organize")
                        .child(Icon::new(IconName::ChevronDown).xsmall())
                }
            })
            .tooltip("Organize sections, quiet feeds, grouping and sorting")
            .dropdown_menu(move |menu, window, cx| {
                let open = |label: &'static str, panel| {
                    let view = view.clone();
                    PopupMenuItem::new(label).on_click(move |_, window, _| {
                        // Let the menu dismiss and restore its caller's focus first.
                        let view = view.clone();
                        window.on_next_frame(move |window, cx| {
                            let _ = view.update(cx, |s, cx| s.show_panel(panel, window, cx));
                        });
                    })
                };
                menu.item(open("Sections", PanelKind::Sections))
                    .item(open("Quiet feeds", PanelKind::Feeds))
                    .separator()
                    .submenu(
                        "Group conversations",
                        window,
                        cx,
                        choices(
                            view.clone(),
                            grouping,
                            [
                                (Grouping::ChannelsFirst, "Channels first"),
                                (Grouping::DmsFirst, "DMs first"),
                                (Grouping::Combined, "Combined"),
                            ],
                            |s, g| s.grouping = g,
                        ),
                    )
                    .submenu(
                        "Sort conversations",
                        window,
                        cx,
                        choices(
                            view.clone(),
                            order,
                            [
                                (ChatOrder::Recent, "Recent"),
                                (ChatOrder::Unread, "Unread first"),
                                (ChatOrder::Alphabetical, "A–Z"),
                            ],
                            |s, o| s.order = o,
                        ),
                    )
            })
    }

    fn row(
        &self,
        chat: &Conversation,
        active: bool,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let theme = cx.theme();
        let hover = theme.sidebar_accent.opacity(0.55);
        let id = chat.id.clone();
        let name = chat.display_name(self.username.as_deref());
        let pinned = self.settings.pins.contains(&id);
        let target = id.clone();
        let pin = div()
            .flex_shrink_0()
            .when(!pinned, |el| {
                el.opacity(0.).group_hover("sidebar-row", |s| s.opacity(1.))
            })
            .child(
                Button::new(SharedString::from(format!("pin-{id}")))
                    .ghost()
                    .xsmall()
                    .compact()
                    .tab_stop(false)
                    .icon(
                        Icon::new(if pinned {
                            IconName::StarFill
                        } else {
                            IconName::Star
                        })
                        .text_color(if pinned {
                            theme.warning
                        } else {
                            theme.muted_foreground
                        }),
                    )
                    .tooltip(if pinned {
                        "Unpin conversation"
                    } else {
                        "Pin conversation"
                    })
                    .on_click(cx.listener(move |s, _, _, cx| {
                        cx.stop_propagation();
                        s.toggle_pin(&target, cx);
                    })),
            );
        let last = chat
            .messages
            .last()
            .filter(|_| matches!(self.status, Status::Preview));
        let compact = self.settings.compact;
        let attention = if chat.muted {
            0
        } else {
            self.attention.count_for(&chat.id)
        };
        let quiet = self.settings.quiet.contains(&chat.id);
        let muted = chat.muted;
        let is_dm = chat.kind == ChatKind::Direct;
        let label = div()
            .flex_1()
            .min_w_0()
            .font_weight(if muted {
                FontWeight::NORMAL
            } else {
                FontWeight::SEMIBOLD
            })
            .when(muted, |el| el.text_color(theme.muted_foreground));
        let label = if !is_dm && let Some((team, channel)) = name.split_once(" #") {
            let hint = name.clone();
            label
                .flex()
                .items_baseline()
                .gap_1p5()
                .overflow_hidden()
                .child(
                    div()
                        .id("channel-name")
                        .test_support()
                        .flex_shrink_0()
                        .max_w(relative(0.72))
                        .truncate()
                        .child(format!("#{channel}")),
                )
                .child(
                    div()
                        .id("channel-team")
                        .test_support()
                        .min_w_0()
                        .truncate()
                        .text_xs()
                        .font_weight(FontWeight::NORMAL)
                        .text_color(theme.muted_foreground)
                        .child(team.to_owned()),
                )
                .id("channel-label")
                .tooltip(move |window, cx| Tooltip::new(hint.clone()).build(window, cx))
                .into_any_element()
        } else {
            label.truncate().child(name.clone()).into_any_element()
        };
        let single_dm_user = (is_dm
            && !name.is_empty()
            && !name.contains([',', '@', ' '])
            && !self
                .username
                .as_deref()
                .is_some_and(|me| me.eq_ignore_ascii_case(&name)))
        .then(|| name.clone());
        let is_bot_dm = single_dm_user
            .as_deref()
            .is_some_and(|u| self.settings.bots.contains(&u.to_ascii_lowercase()));
        let dm_initials = is_dm.then(|| super::history::initials(&name));
        let menu_chat_id = id.clone();
        let menu_dm_user = single_dm_user;
        div()
            .id(id.clone())
            .group("sidebar-row")
            .role(Role::Button)
            .aria_label(name)
            .aria_selected(active)
            .test_support()
            .w_full()
            .cursor_pointer()
            .flex()
            .flex_col()
            .gap(px(if compact { 0. } else { 1. }))
            .px_3()
            .py(px(if compact { 2. } else { 4. }))
            .when(active, |row| {
                row.bg(theme.sidebar_accent).child(
                    div()
                        .absolute()
                        .left_0()
                        .top_0p5()
                        .bottom_0p5()
                        .w(px(2.))
                        .bg(theme.primary),
                )
            })
            .when(!active, |row| row.hover(move |row| row.bg(hover)))
            .on_click(cx.listener(move |inbox, _, window, cx| inbox.select(id.clone(), window, cx)))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .when(self.settings.signals_unread(chat), |row| {
                        row.child(
                            div()
                                .size(px(6.))
                                .flex_shrink_0()
                                .rounded(theme.radius)
                                .bg(theme.info),
                        )
                    })
                    .when_some(dm_initials, |row, initials| {
                        row.child(
                            div()
                                .size(px(18.))
                                .flex_shrink_0()
                                .rounded(theme.radius)
                                .bg(theme.muted)
                                .text_color(theme.muted_foreground)
                                .font_family(theme.mono_font_family.clone())
                                .text_size(px(10.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .flex()
                                .items_center()
                                .justify_center()
                                .child(if is_bot_dm {
                                    Icon::new(IconName::Bot).size(px(11.)).into_any_element()
                                } else {
                                    initials.into_any_element()
                                }),
                        )
                    })
                    .child(label)
                    .when(is_bot_dm, |row| {
                        row.child(Inbox::bot_badge(
                            Some(SharedString::from(format!("sidebar-bot-{}", chat.id)).into()),
                            false,
                            cx,
                        ))
                    })
                    .when(compact && muted, |row| {
                        row.child(
                            div()
                                .flex_shrink_0()
                                .text_xs()
                                .text_color(theme.muted_foreground)
                                .child("Muted"),
                        )
                    })
                    .when(attention > 0, |row| {
                        row.child(
                            div()
                                .id(SharedString::from(format!("attention-badge-{}", chat.id)))
                                .test_support()
                                .flex_shrink_0()
                                .px_1p5()
                                .py(px(1.))
                                .rounded(theme.radius)
                                .font_family(theme.mono_font_family.clone())
                                .text_size(px(10.))
                                .line_height(px(12.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .bg(theme.primary)
                                .text_color(theme.primary_foreground)
                                .child(attention.to_string()),
                        )
                    })
                    .when(compact && quiet, |row| {
                        row.child(
                            div()
                                .flex_shrink_0()
                                .text_xs()
                                .text_color(theme.muted_foreground)
                                .child("Quiet"),
                        )
                    })
                    .when_some(
                        self.drafts
                            .get(&chat.id)
                            .and_then(Draft::label)
                            .or_else(|| self.reactions.failed(&chat.id).map(|_| "Check action")),
                        |row, label| {
                            row.child(
                                div()
                                    .text_xs()
                                    .text_color(theme.muted_foreground)
                                    .child(label),
                            )
                        },
                    )
                    .when_some(last, |row, msg| {
                        row.child(metadata(cx).flex_shrink_0().child(msg.time.clone()))
                    })
                    .child(pin),
            )
            .when(!compact, |row| {
                row.child(
                    div()
                        .text_xs()
                        .truncate()
                        .when(last.is_none(), |el| {
                            el.font_family(theme.mono_font_family.clone())
                        })
                        .text_color(theme.muted_foreground)
                        .child({
                            let topic = last.map_or(&chat.topic, |msg| &msg.body);
                            match (muted, quiet) {
                                (true, true) => format!("Muted · Quiet · {topic}"),
                                (true, false) => format!("Muted · {topic}"),
                                (false, true) => format!("Quiet · {topic}"),
                                (false, false) => topic.clone(),
                            }
                        }),
                )
            })
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |s, e: &MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    let view = cx.weak_entity();
                    let pin_id = menu_chat_id.clone();
                    let quiet_id = menu_chat_id.clone();
                    let dm_user = menu_dm_user.clone();
                    s.open_context_menu(
                        e.position,
                        move |menu, _, _| {
                            let pin_view = view.clone();
                            let quiet_view = view.clone();
                            let mut menu = menu
                                .item(
                                    PopupMenuItem::new(if pinned {
                                        "Unpin conversation"
                                    } else {
                                        "Pin conversation"
                                    })
                                    .on_click(
                                        move |_, _, cx| {
                                            let _ = pin_view
                                                .update(cx, |s, cx| s.toggle_pin(&pin_id, cx));
                                        },
                                    ),
                                )
                                .item(
                                    PopupMenuItem::new(if quiet {
                                        "Remove from quiet feeds"
                                    } else {
                                        "Make quiet feed"
                                    })
                                    .on_click(
                                        move |_, _, cx| {
                                            let _ = quiet_view
                                                .update(cx, |s, cx| s.toggle_quiet(&quiet_id, cx));
                                        },
                                    ),
                                );
                            if let Some(user) = dm_user {
                                menu = menu.separator().item(Inbox::bot_menu_item(
                                    user,
                                    is_bot_dm,
                                    view.clone(),
                                ));
                            }
                            menu
                        },
                        window,
                        cx,
                    );
                }),
            )
    }

    fn heading(name: &'static str, count: usize, cx: &App) -> impl IntoElement + use<> {
        div()
            .id(name)
            .role(Role::Heading)
            .test_support()
            .aria_label(format!("{name} · {count}"))
            .w_full()
            .flex_shrink_0()
            .flex()
            .items_center()
            .gap_2()
            .px_3()
            .py_1()
            .child(panel_label(name, cx).min_w_0().truncate())
            .child(div().flex_1().h(px(1.)).bg(cx.theme().border))
            .child(metadata(cx).child(count.to_string()))
    }

    fn chat_lists(&self, chats: Vec<usize>, active: Option<usize>, cx: &Context<Self>) -> Div {
        let lists = div().flex_1().min_h_0().flex().flex_col();
        let combined = self.settings.grouping == Grouping::Combined;
        let mut panes: [Vec<Row>; 3] = Default::default();
        // Filtering preserves the section order established by Settings::arrange.
        let mut remaining = chats.as_slice();
        while let Some(&first) = remaining.first() {
            let section = self.settings.section(&self.chats[first]);
            let count =
                remaining.partition_point(|&i| self.settings.section(&self.chats[i]) == section);
            let (group, rest) = remaining.split_at(count);
            remaining = rest;
            let pane = match section {
                Group::Regular(index, _) if !combined => index,
                _ => 0,
            };
            let rows = &mut panes[pane];
            let personal = matches!(section, Group::Personal(_) | Group::Feeds);
            if personal {
                let unread = group
                    .iter()
                    .filter(|&&j| self.settings.signals_unread(&self.chats[j]))
                    .count();
                rows.push(Row::Section(section, unread));
                if self.settings.collapsed(&self.chats[first])
                    && self.search.read(cx).value().trim().is_empty()
                {
                    continue;
                }
            } else if combined {
                rows.push(Row::Heading(section.heading(), group.len()));
            }
            for &i in group {
                if self.reveal_active && Some(i) == active {
                    self.list_scroll[pane].scroll_to_item_with_offset(
                        rows.len(),
                        ScrollStrategy::Nearest,
                        usize::from((combined || personal) && i == first),
                    );
                }
                rows.push(Row::Chat(i));
            }
        }

        let pane = |index: usize, rows: Vec<Row>| {
            let mut container = div().flex().flex_col().min_h_0();
            if !combined && let Some(Row::Chat(i)) = rows.first() {
                container = container.child(Self::heading(
                    self.settings.section(&self.chats[*i]).heading(),
                    rows.iter()
                        .take_while(|row| matches!(row, Row::Chat(_)))
                        .count(),
                    cx,
                ));
            }
            let measure = rows.iter().position(|row| matches!(row, Row::Chat(_)));
            let list = uniform_list(
                ("chat-list", index),
                rows.len(),
                cx.processor(move |inbox, range: std::ops::Range<usize>, _, cx| {
                    rows[range]
                        .iter()
                        .map(|row| match *row {
                            Row::Section(i, unread) => {
                                inbox.section_heading(i, unread, cx).into_any_element()
                            }
                            Row::Heading(name, count) => div()
                                .size_full()
                                .flex()
                                .items_end()
                                .child(Self::heading(name, count, cx))
                                .into_any_element(),
                            Row::Chat(i) => inbox
                                .row(&inbox.chats[i], Some(i) == active, cx)
                                .into_any_element(),
                        })
                        .collect()
                }),
            )
            .with_width_from_item(measure)
            .with_sizing_behavior(ListSizingBehavior::Infer)
            .track_scroll(&self.list_scroll[index])
            .min_h_0()
            .test_support();
            container.child(list)
        };
        let [pins, top, bottom] = panes;
        // Keep collapsed-only headers (e.g. a single collapsed Quiet feeds row)
        // content-sized instead of claiming a full resizable split pane.
        let pins_has_chats = pins.iter().any(|r| matches!(r, Row::Chat(_)));
        let (lists, pins) = if !pins.is_empty() && !pins_has_chats {
            (lists.child(pane(0, pins).flex_shrink_0()), Vec::new())
        } else {
            (lists, pins)
        };
        let has_pins = !pins.is_empty();
        let has_top = !top.is_empty();
        let has_bottom = !bottom.is_empty();
        let active_panes = usize::from(has_pins) + usize::from(has_top) + usize::from(has_bottom);
        if active_panes <= 1 {
            return lists
                .when(has_pins, |v| v.child(pane(0, pins).flex_1()))
                .when(has_top, |v| v.child(pane(1, top).flex_1()))
                .when(has_bottom, |v| v.child(pane(2, bottom).flex_1()));
        }
        // Each ordering and pane combination gets its own splitter so a change
        // restores the saved proportions cleanly without capping pinned chats.
        let channels_first = self.settings.grouping == Grouping::ChannelsFirst;
        let share = self.settings.channel_share.clamp(0., 1.);
        let top_share = if channels_first { share } else { 1. - share };
        let pins_share = self.settings.pins_share.clamp(0.1, 0.8);
        let min_pane = px(if self.settings.compact { 58. } else { 80. });
        // A personal section header shares the uniform list's row height.
        // Keep the heading and its first chat visible together.
        let pins_min = if matches!(pins.first(), Some(Row::Section(..))) {
            (cx.theme().font_size * if self.settings.compact { 4. } else { 6.5 }).max(min_pane)
        } else {
            min_pane
        };
        let panel = |index, rows, fraction| {
            let minimum = if index == 0 { pins_min } else { min_pane };
            resizable_panel()
                .size_range(minimum..Pixels::MAX)
                .h(relative(fraction))
                .child(pane(index, rows).size_full())
        };
        let view = cx.weak_entity();
        let id = match (has_pins, has_top, has_bottom, channels_first) {
            (true, true, true, true) => "pins-channels-top",
            (true, true, true, false) => "pins-dms-top",
            (true, true, false, _) => "pins-top",
            (true, false, true, _) => "pins-bottom",
            (false, true, true, true) => "channels-top",
            (false, true, true, false) => "dms-top",
            _ => unreachable!(),
        };
        let mut split =
            v_resizable(id).with_handle_appearance(std::rc::Rc::new(|handle, _, cx| {
                let engaged = handle.state() != gpui_kit::base::ResizeHandleState::Idle;
                let theme = cx.theme();
                Some(
                    div()
                        .flex_none()
                        .flex()
                        .justify_center()
                        .w_full()
                        .h(px(1.))
                        .bg(if engaged {
                            theme.primary
                        } else {
                            theme.sidebar_border
                        })
                        .child(
                            div()
                                .id("sidebar-grip")
                                .test_support()
                                .flex_none()
                                .mt(px(-1.5))
                                .w(px(if engaged { 52. } else { 36. }))
                                .h(px(4.))
                                .rounded(theme.radius)
                                .bg(if engaged { theme.primary } else { theme.border }),
                        )
                        .into_any_element(),
                )
            }));
        if has_pins && has_top && has_bottom {
            let rest = 1. - pins_share;
            split = split
                .child(panel(0, pins, pins_share))
                .child(panel(1, top, rest * top_share))
                .child(panel(2, bottom, rest * (1. - top_share)));
        } else if has_pins {
            let (idx, rows) = if has_top { (1, top) } else { (2, bottom) };
            split =
                split
                    .child(panel(0, pins, pins_share))
                    .child(panel(idx, rows, 1. - pins_share));
        } else {
            split = split
                .child(panel(1, top, top_share))
                .child(panel(2, bottom, 1. - top_share));
        }
        let split = split.on_resize(move |state, _, cx| {
            let sizes = state.read(cx).sizes();
            if has_pins && has_top && has_bottom && sizes.len() == 3 {
                let total = sizes[0] + sizes[1] + sizes[2];
                let lower = sizes[1] + sizes[2];
                if total > px(0.) && lower > px(0.) {
                    let next_pins = sizes[0] / total;
                    let next_channels = sizes[1 + usize::from(!channels_first)] / lower;
                    if next_pins.is_finite() && next_channels.is_finite() {
                        let _ = view.update(cx, |inbox, cx| {
                            inbox.settings.pins_share = next_pins;
                            inbox.settings.channel_share = next_channels;
                            inbox.persist_settings(cx);
                        });
                    }
                }
            } else if has_pins && sizes.len() == 2 {
                let total = sizes[0] + sizes[1];
                if total > px(0.) {
                    let next_pins = sizes[0] / total;
                    if next_pins.is_finite() {
                        let _ = view.update(cx, |inbox, cx| {
                            inbox.settings.pins_share = next_pins;
                            inbox.persist_settings(cx);
                        });
                    }
                }
            } else if sizes.len() == 2 {
                let total = sizes[0] + sizes[1];
                if total > px(0.) {
                    let channel_share = sizes[usize::from(!channels_first)] / total;
                    if channel_share.is_finite() {
                        let _ = view.update(cx, |inbox, cx| {
                            inbox.settings.channel_share = channel_share;
                            inbox.persist_settings(cx);
                        });
                    }
                }
            }
        });
        lists.child(div().flex_1().min_h_0().child(split))
    }

    fn sidebar(
        &self,
        chats: Vec<usize>,
        active: Option<usize>,
        compact: bool,
        window: &Window,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let count = self.attention.count(&self.chats);
        let theme = cx.theme();
        let mac_inset = cfg!(target_os = "macos") && !self.confirm_quit && !window.is_fullscreen();
        let search_focused = self.search.read(cx).focus_handle(cx).is_focused(window);
        let search = Input::new(&self.search)
            .id("search")
            .aria_label("Filter conversations by name")
            .small()
            .prefix(Icon::new(IconName::Search).small())
            .cleanable(true);
        div()
            .id("sidebar")
            .test_support()
            .size_full()
            .flex()
            .flex_col()
            .bg(theme.sidebar)
            .child(
                top_rail(cx)
                    .when(search_focused, |rail| rail.border_color(theme.primary))
                    .child(
                        self.titlebar_drag(
                            div()
                                .id("sidebar-drag")
                                .h_full()
                                .when(mac_inset, |el| el.pl(px(64.)))
                                .flex_1()
                                .min_w_0(),
                            cx,
                        )
                        .test_support(),
                    )
                    .when(!self.settings.keybind_bar, |rail| {
                        rail.child(
                            Button::new("commands")
                                .ghost()
                                .xsmall()
                                .icon(IconName::SquareTerminal)
                                .accessibility_label("Commands")
                                .tooltip(if cfg!(target_os = "macos") {
                                    "Commands · ⇧⌘P"
                                } else {
                                    "Commands · Ctrl+Shift+P"
                                })
                                .on_click(cx.listener(|inbox, _, window, cx| {
                                    inbox.show_panel(PanelKind::Commands, window, cx)
                                })),
                        )
                        .child(
                            Button::new("settings")
                                .ghost()
                                .xsmall()
                                .icon(IconName::Settings)
                                .accessibility_label("Preferences")
                                .tooltip(if cfg!(target_os = "macos") {
                                    "Preferences · ⌘,"
                                } else {
                                    "Preferences · Ctrl+,"
                                })
                                .on_click(cx.listener(|inbox, _, window, cx| {
                                    inbox.show_panel(PanelKind::Settings, window, cx)
                                })),
                        )
                    })
                    .child(
                        Button::new("toggle-sidebar")
                            .ghost()
                            .xsmall()
                            .compact()
                            .tab_stop(false)
                            .icon(IconName::PanelLeftClose)
                            .accessibility_label("Hide sidebar")
                            .tooltip(if cfg!(target_os = "macos") {
                                "Hide sidebar · ⌘B"
                            } else {
                                "Hide sidebar · Ctrl+B"
                            })
                            .on_click(
                                cx.listener(|inbox, _, window, cx| {
                                    inbox.toggle_sidebar(window, cx)
                                }),
                            ),
                    ),
            )
            .child(
                div()
                    .px_2()
                    .py_1p5()
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(div().flex_1().min_w_0().child(search))
                    .when(self.settings.keybind_bar, |row| {
                        row.child(self.organize(true, cx))
                    }),
            )
            .when(!self.settings.keybind_bar, |sidebar| {
                sidebar.child(
                    div()
                        .flex()
                        .items_center()
                        .px_3()
                        .pb_1()
                        .justify_between()
                        .child(
                            Button::new("needs-me")
                                .tab_stop(false)
                                .small()
                                .compact()
                                .ghost()
                                .label(match count {
                                    0 => "Needs me".to_owned(),
                                    1..=99 => format!("Needs me · {count}"),
                                    _ => "Needs me · 99+".to_owned(),
                                })
                                .tooltip("Mentions, replies and people in quiet feeds")
                                .on_click(
                                    cx.listener(|s, _, w, cx| s.show_attention(false, w, cx)),
                                ),
                        )
                        .child(self.organize(compact, cx)),
                )
            })
            .when(
                self.settings.read_only || self.settings_error == Some(crate::settings::SAVE_ERROR),
                |v| {
                    v.child(div().px_4().text_xs().text_color(theme.danger).child(
                        if self.settings.read_only {
                            "Cannot read settings.json. Changes are temporary."
                        } else {
                            crate::settings::SAVE_ERROR
                        },
                    ))
                },
            )
            .child({
                let recent = self.recents(window, cx);
                if recent.is_empty() {
                    self.chat_lists(chats, active, cx).into_any_element()
                } else {
                    div()
                        .id("recent-chats")
                        .on_mouse_down(MouseButton::Left, |_, w, _| w.prevent_default())
                        .test_support()
                        .flex_1()
                        .min_h_0()
                        .flex()
                        .flex_col()
                        .child(Self::heading("Recent", recent.len(), cx))
                        .child(
                            uniform_list(
                                "recent-rows",
                                recent.len(),
                                cx.processor(move |s, range: std::ops::Range<usize>, _, cx| {
                                    range
                                        .map(|i| {
                                            s.row(
                                                &s.chats[recent[i]],
                                                i == s.navigation.index.min(recent.len() - 1),
                                                cx,
                                            )
                                        })
                                        .collect::<Vec<_>>()
                                }),
                            )
                            .track_scroll(&self.navigation.recent_scroll)
                            .min_h_0()
                            .flex_1(),
                        )
                        .into_any_element()
                }
            })
            .when(!self.settings.keybind_bar, |sidebar| {
                sidebar.child(
                    div()
                        .p_4()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(self.connection_label())
                        .when(self.backend.is_some(), |bar| {
                            bar.child(Button::new("refresh").small().label("Refresh").on_click(
                                cx.listener(|inbox, _, window, cx| {
                                    inbox.refresh(&Refresh, window, cx)
                                }),
                            ))
                        }),
                )
            })
    }
}

#[cfg(test)]
mod tests {
    use super::{
        AppContext, ChatOrder, Conversation, Grouping, Inbox, Settings, TestAppContext, px, size,
    };
    use crate::{init, preview};
    use gpui_kit::{ScrollDelta, base::Root, point, test::TestWindowExt};

    fn names(chats: &[Conversation]) -> Vec<&str> {
        chats.iter().map(|c| c.id.as_str()).collect()
    }

    #[test]
    fn group_and_sort_without_moving_pins() {
        let mut chats = preview::conversations();
        chats.reverse();
        let mut settings = Settings::default();
        settings.arrange(&mut chats, None);
        assert_eq!(names(&chats), ["api", "builds", "dm-1", "dm-2"]);
        settings.grouping = Grouping::DmsFirst;
        settings.order = ChatOrder::Alphabetical;
        settings.arrange(&mut chats, None);
        assert_eq!(names(&chats), ["dm-2", "dm-1", "api", "builds"]);
        settings.grouping = Grouping::Combined;
        settings.order = ChatOrder::Recent;
        settings.arrange(&mut chats, None);
        assert_eq!(names(&chats), ["api", "dm-1", "builds", "dm-2"]);
        chats[2].read = 0;
        chats[3].read = 0;
        settings.order = ChatOrder::Unread;
        settings.arrange(&mut chats, None);
        assert_eq!(names(&chats), ["builds", "dm-2", "api", "dm-1"]);
        settings.pins = vec!["dm-1".into(), "api".into()];
        settings.channel_share = 0.75;
        let mut restored: Settings =
            serde_json::from_slice(&serde_json::to_vec(&settings).unwrap()).unwrap();
        assert_eq!(restored.channel_share, 0.75);
        restored.arrange(&mut chats, None);
        assert_eq!(names(&chats), ["dm-1", "api", "builds", "dm-2"]);
        restored.grouping = Grouping::DmsFirst;
        chats[1].activity += 1_000_000;
        restored.arrange(&mut chats, None);
        assert_eq!(names(&chats), ["dm-1", "api", "dm-2", "builds"]);
    }

    #[gpui_kit::test]
    fn sidebar_drag_saves_width_and_keeps_both_panes_usable(cx: &mut TestAppContext) {
        cx.update(init);
        let mut entity = None;
        let window = cx.open_window(size(px(940.), px(620.)), |window, cx| {
            let inbox = cx.new(|cx| {
                let mut chats = preview::conversations();
                for id in 6..106 {
                    let mut reply = crate::chat::Message {
                        id,
                        author: "maya".into(),
                        body: "Hello".into(),
                        ..Default::default()
                    };
                    reply.meta.text = true;
                    reply.meta.reply_uid = Some(vec![1]);
                    chats[0].messages.push(reply);
                }
                let mut inbox = Inbox::new(chats, window, cx);
                inbox.preview_attention();
                assert!(inbox.attention.count(&inbox.chats) >= 100);
                inbox
            });
            entity = Some(inbox.clone());
            Root::new(inbox, window, cx)
        });
        let inbox = entity.unwrap();
        cx.update_window(window.into(), |_, w, cx| {
            w.render_frame(cx);
            let edge = |w: &gpui_kit::Window| w.find("sidebar").bounds().right();
            assert_eq!(edge(w), px(264.));
            let start = point(edge(w), px(126.));
            w.drag(start, start + point(px(80.), px(0.)), cx);
            w.render_frame(cx);
            assert_eq!(edge(w), px(344.));
            let saved: Settings =
                serde_json::from_slice(&serde_json::to_vec(&inbox.read(cx).settings).unwrap())
                    .unwrap();
            assert_eq!(saved.sidebar_width_rem * 16., 344.);
            assert_eq!(saved.channel_share, 0.5);
            w.click("kb-settings", cx);
            assert_eq!(edge(w), px(344.));
            w.click("scale-up", cx);
            w.render_frame(cx);
            assert!((edge(w) - px(344. * 1.1)).abs() < px(1.));
            w.click("scale-down", cx);
            w.render_frame(cx);
            w.drag(point(edge(w), px(200.)), point(px(900.), px(200.)), cx);
            w.render_frame(cx);
            assert!(edge(w) <= px(520.));
            w.drag(point(edge(w), px(200.)), point(px(70.), px(200.)), cx);
            w.render_frame(cx);
            assert_eq!(edge(w), px(224.));
            let organize = w.find("organize").bounds();
            let search = w.find("search").bounds();
            assert!(
                search.right() <= organize.left() && organize.right() <= edge(w),
                "{search:?} {organize:?}"
            );
            w.click("organize", cx);
            assert!(w.find("popup-menu").visible());
            w.within("popup-menu").click(3usize, cx);
            w.within("submenu").click(1usize, cx);
            assert!(inbox.read(cx).settings.grouping == Grouping::DmsFirst);
        })
        .unwrap();
        cx.update_window(window.into(), |_, w, cx| {
            w.render_frame(cx);
            assert!(w.try_find("popup-menu").is_none());
            w.click("organize", cx);
            w.within("popup-menu").click(4usize, cx);
            w.within("submenu").click(2usize, cx);
            assert!(inbox.read(cx).settings.order == ChatOrder::Alphabetical);
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn wide_sidebar_recovers_after_starting_in_a_small_window(cx: &mut TestAppContext) {
        cx.update(init);
        let window = cx.open_window(size(px(720.), px(440.)), |window, cx| {
            let inbox = cx.new(|cx| {
                let mut inbox = Inbox::new(preview::conversations(), window, cx);
                inbox.settings.sidebar_width_rem = 28.;
                inbox
            });
            Root::new(inbox, window, cx)
        });
        for (width, expected) in [(720., 300.), (820., 400.), (940., 448.), (1024., 448.)] {
            cx.simulate_window_resize(window.into(), size(px(width), px(440.)));
            cx.update_window(window.into(), |_, w, cx| {
                w.render_frame(cx);
                assert_eq!(w.find("sidebar").bounds().right(), px(expected));
                assert!(w.find("toggle-details").bounds().right() <= px(width));
                if width < 880. {
                    assert!(w.find("find-message").bounds().right() <= px(width));
                } else {
                    assert!(w.try_find("find-message").is_none());
                    assert!(w.find("kb-find").visible());
                }
            })
            .unwrap();
        }
    }

    #[gpui_kit::test]
    fn dragging_preserves_channel_share_when_reordering(cx: &mut TestAppContext) {
        cx.update(init);
        let mut entity = None;
        let window = cx.open_window(size(px(940.), px(620.)), |window, cx| {
            let inbox = cx.new(|cx| Inbox::new(preview::conversations(), window, cx));
            entity = Some(inbox.clone());
            Root::new(inbox, window, cx)
        });
        let inbox = entity.unwrap();
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            let bounds = window.find("Direct messages").bounds();
            let grip = window.find("sidebar-grip").bounds();
            assert!(grip.size.width >= px(32.) && grip.size.height >= px(4.));
            let start = grip.center();
            window.drag(start, start - point(px(0.), px(60.)), cx);
            window.render_frame(cx);
            let height = window.find("Direct messages").bounds().top()
                - window.find("Channels").bounds().top();
            assert!(window.find("Direct messages").bounds().top() < bounds.top() - px(50.));
            let share = inbox.read(cx).settings.channel_share;
            assert!(share < 0.4, "share {share}");
            inbox.update(cx, |inbox, cx| {
                inbox.settings.grouping = Grouping::DmsFirst;
                inbox.arrange(cx);
            });
            window.render_frame(cx);
            let dm_height = window.find("Channels").bounds().top()
                - window.find("Direct messages").bounds().top();
            assert!(
                (dm_height * share - height * (1. - share)).abs() < px(2.),
                "dm={dm_height:?} channels={height:?} share={share}"
            );
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn short_window_keeps_the_quiet_heading_with_the_first_chat(cx: &mut TestAppContext) {
        cx.update(init);
        let win = cx.open_window(size(px(720.), px(440.)), |w, cx| {
            gpui_kit::component::Theme::update(cx, |t| t.font_size = px(19.2));
            let v = cx.new(|cx| {
                let mut s = Inbox::new(preview::conversations(), w, cx);
                s.settings.quiet.insert("builds".into());
                s.settings.feeds_collapsed = false;
                s.settings.pins_share = 0.1;
                s.sort_chats();
                s
            });
            Root::new(v, w, cx)
        });
        cx.update_window(win.into(), |_, w, cx| {
            w.render_frame(cx);
            w.click("api", cx);
            w.click("builds", cx);
            w.render_frame(cx);
            let list = w.find(("chat-list", 0usize)).bounds();
            assert!(w.find("feeds-heading").bounds().top() >= list.top() - px(1.));
            assert!(w.find("builds").bounds().bottom() <= list.bottom() + px(1.));
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn pins_and_both_chat_groups_scroll_independently(cx: &mut TestAppContext) {
        cx.update(init);
        let mut entity = None;
        let window = cx.open_window(size(px(940.), px(620.)), |window, cx| {
            let inbox = cx.new(|cx| {
                let mut chats = Vec::new();
                let mut pins = Vec::new();
                for i in 0..8 {
                    for mut chat in preview::conversations() {
                        chat.id = format!("{}-{i}", chat.id);
                        if chat.id.starts_with("builds") {
                            pins.push(chat.id.clone());
                        }
                        chats.push(chat);
                    }
                }
                let mut inbox = Inbox::new(chats, window, cx);
                inbox.settings.pins = pins;
                inbox.sort_chats();
                inbox
            });
            entity = Some(inbox.clone());
            Root::new(inbox, window, cx)
        });
        let inbox = entity.unwrap();
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            assert!(window.find("Direct messages").visible());
            assert!(window.find("Channels").visible());
            let channels_height = window.find(("chat-list", 1usize)).bounds().size.height;
            let offset = |i: usize, cx: &gpui_kit::App| {
                inbox.read(cx).list_scroll[i]
                    .0
                    .borrow()
                    .base_handle
                    .offset()
                    .y
            };
            for i in 0..2usize {
                window.scroll(
                    ("chat-list", i),
                    ScrollDelta::Pixels(point(px(0.), px(-100.))),
                    cx,
                );
                window.render_frame(cx);
                assert!(offset(i, cx) < px(0.));
                assert_eq!(offset(i + 1, cx), px(0.));
            }
            window.press("ctrl-shift-tab", cx);
            assert!(offset(2, cx) < px(0.));
            window.press("ctrl-tab", cx);
            assert_eq!(offset(0, cx), px(0.));
            window.click("search", cx);
            window.input("forge", cx);
            assert!(window.try_find("Direct messages").is_none());
            assert!(
                window.find(("chat-list", 1usize)).bounds().size.height > channels_height * 1.9
            );
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn combined_list_reveals_distant_chats_across_headers_and_filters(cx: &mut TestAppContext) {
        cx.update(init);
        let window = cx.open_window(size(px(940.), px(620.)), |window, cx| {
            let inbox = cx.new(|cx| {
                let chats = (0..500)
                    .map(|i| {
                        let mut chat = preview::conversations().remove(0);
                        chat.id = format!("chat-{i:03}");
                        chat.name = format!("Room {i:03}");
                        chat
                    })
                    .collect();
                let mut inbox = Inbox::new(chats, window, cx);
                inbox.settings.grouping = Grouping::Combined;
                inbox.settings.pins.push("chat-100".into());
                inbox.sort_chats();
                inbox
            });
            Root::new(inbox, window, cx)
        });
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            assert!(window.find("Pinned").visible());
            assert!(window.find("Conversations").visible());
            assert_eq!(window.find("Pinned").label(), Some("Pinned · 1"));
            assert_eq!(window.find("Pinned").role(), Some(gpui_kit::Role::Heading));
            assert_eq!(
                window.find("Conversations").label(),
                Some("Conversations · 499")
            );
            assert_eq!(
                window.find("Pinned").bounds().bottom(),
                window.find("chat-100").bounds().top()
            );
            assert!(window.try_find("chat-499").is_none());
            window.press("ctrl-shift-tab", cx);
            assert_eq!(window.find("thread").label(), Some("Room 499"));
            assert!(window.find("chat-499").visible());
            assert!(window.try_find("chat-100").is_none());
            window.press("ctrl-tab", cx);
            assert!(window.find("chat-100").visible());
            assert!(window.find("Pinned").visible());

            window.click("search", cx);
            window.input("253", cx);
            assert!(window.try_find("Pinned").is_none());
            window.click("chat-253", cx);
            assert_eq!(window.find("thread").label(), Some("Room 253"));
            assert!(window.find("chat-253").visible());
            window.press("ctrl-tab", cx);
            assert!(window.find("chat-254").visible());
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn command_palette_can_pin_combine_and_sort(cx: &mut TestAppContext) {
        cx.update(init);
        let window = cx.open_window(size(px(940.), px(620.)), |window, cx| {
            let inbox = cx.new(|cx| Inbox::new(preview::conversations(), window, cx));
            Root::new(inbox, window, cx)
        });
        let shortcut = if cfg!(target_os = "macos") {
            "cmd-shift-p"
        } else {
            "ctrl-shift-p"
        };
        for q in ["pin", "combine", "alphabet"] {
            cx.update_window(window.into(), |_, window, cx| {
                window.render_frame(cx);
                window.press(shortcut, cx);
                window.input(q, cx);
            })
            .unwrap();
            cx.update_window(window.into(), |_, window, cx| {
                window.press("enter", cx);
            })
            .unwrap();
        }
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            assert!(window.find("Pinned").visible());
            assert!(window.find("Conversations").visible());
            assert!(window.find("api").bounds().top() < window.find("dm-2").bounds().top());
            window.press("ctrl-tab", cx);
            assert_eq!(window.find("thread").label(), Some("eli"));
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn pinning_another_result_keeps_find_on_the_highlighted_chat(cx: &mut TestAppContext) {
        cx.update(init);
        let window = cx.open_window(size(px(940.), px(620.)), |window, cx| {
            let inbox = cx.new(|cx| Inbox::new(preview::conversations(), window, cx));
            Root::new(inbox, window, cx)
        });
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            window.click("dm-2", cx);
            window.click("search", cx);
            window.input("forge", cx);
            window.click("kb-find", cx);
            window.input("421", cx);
            window.click("pin-builds", cx);
            assert_eq!(window.find("thread").label(), Some("forge #api"));
            window.click("prev-hit", cx);
            assert_eq!(window.find("thread").label(), Some("forge #api"));
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn pin_does_not_open_the_chat_and_navigation_follows_rows(cx: &mut TestAppContext) {
        cx.update(init);
        let window = cx.open_window(size(px(940.), px(620.)), |window, cx| {
            let inbox = cx.new(|cx| Inbox::new(preview::conversations(), window, cx));
            Root::new(inbox, window, cx)
        });
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            assert!(window.find("Channels").visible());
            assert!(window.find("Direct messages").visible());
            let pane = window.find(("chat-list", 2usize)).bounds();
            for id in ["dm-1", "dm-2"] {
                assert_eq!(window.find(id).bounds().size.width, pane.size.width);
            }
            window.click("pin-dm-2", cx);
            assert_eq!(window.find("api").selected(), Some(true));
            assert_eq!(window.find("dm-2").selected(), Some(false));
            assert_eq!(window.find("thread").label(), Some("forge #api"));
            assert!(window.find("Pinned").visible());
            assert_eq!(
                window.find("Direct messages").label(),
                Some("Direct messages · 1")
            );
            assert!(window.find("dm-2").bounds().top() < window.find("api").bounds().top());
            window.press("ctrl-shift-tab", cx);
            assert_eq!(window.find("dm-2").selected(), Some(true));
            assert_eq!(window.find("thread").label(), Some("eli"));
            window.click("pin-dm-2", cx);
            assert!(window.try_find("Pinned").is_none());
            assert_eq!(window.find("thread").label(), Some("eli"));
            window.click("search", cx);
            window.input("BUILDS forge", cx);
            assert!(window.try_find("Direct messages").is_none());
            assert_eq!(window.find("Channels").label(), Some("Channels · 1"));
            assert_eq!(window.find("thread").label(), Some("forge #builds"));
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn narrow_sidebar_prioritizes_the_channel_and_keeps_the_full_label(cx: &mut TestAppContext) {
        cx.update(init);
        let window = cx.open_window(size(px(940.), px(620.)), |window, cx| {
            let inbox = cx.new(|cx| {
                let mut chats = preview::conversations();
                chats[0].name = "engineering.platform #release-announcements".into();
                chats[0].read = 0;
                chats[2].name = "operations.platform #release-announcements".into();
                let mut inbox = Inbox::new(chats, window, cx);
                inbox.status = super::Status::Ready {
                    thread_offline: false,
                };
                inbox.settings.sidebar_width_rem = 14.;
                inbox.settings.pins.push("api".into());
                inbox
            });
            Root::new(inbox, window, cx)
        });
        cx.update_window(window.into(), |_, w, cx| {
            w.render_frame(cx);
            for (id, full) in [
                ("api", "engineering.platform #release-announcements"),
                ("builds", "operations.platform #release-announcements"),
            ] {
                assert_eq!(w.find(id).label(), Some(full));
                let channel = w.within(id).find("channel-name").bounds();
                let team = w.within(id).find("channel-team").bounds();
                assert!(channel.size.width > team.size.width && channel.right() < team.left());
                assert!(team.size.width >= px(30.), "{channel:?} {team:?}");
                assert!(team.right() <= w.find("sidebar").bounds().right());
            }
            assert!(w.within("dm-1").try_find("channel-team").is_none());
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn sidebar_shows_needs_me_badge_and_denser_single_line_compact_rows(cx: &mut TestAppContext) {
        cx.update(init);
        let mut entity = None;
        let window = cx.open_window(size(px(940.), px(620.)), |window, cx| {
            let inbox = cx.new(|cx| {
                let mut inbox = Inbox::new(preview::conversations(), window, cx);
                inbox.attention_account(vec![1], cx);
                inbox.chats[0].read = 2;
                inbox.preview_attention();
                inbox
            });
            entity = Some(inbox.clone());
            Root::new(inbox, window, cx)
        });
        let inbox = entity.unwrap();
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            assert!(window.find("attention-badge-api").visible());
            let normal_height = window.find("api").bounds().size.height;
            inbox.update(cx, |s, cx| {
                s.settings.compact = true;
                cx.notify();
            });
            window.render_frame(cx);
            let compact_height = window.find("api").bounds().size.height;
            assert!(compact_height < normal_height);
            assert!(window.find("attention-badge-api").visible());
        })
        .unwrap();
    }
}
