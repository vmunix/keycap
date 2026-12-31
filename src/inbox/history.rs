mod bots;
mod identity;
mod pulls;
pub(super) use identity::{initials, username};
pub(super) use pulls::review_for;

use super::*;
use crate::{
    chat::{Goal, HistoryQuery, Message, ThreadPage},
    settings::{Position, Session},
};

// Bound live refreshes to two batches of four pages, even after manual paging.
const COMPACT_TAIL_LIMIT: usize = 8 * crate::chat::PAGE_SIZE;

#[derive(Default)]
pub(super) struct Timeline {
    pub next: Option<Vec<u8>>,
    pub positions: HashMap<String, Position>,
    senders: HashMap<String, Senders>,
    pub last: Option<String>,
    pub newest: u32,
    pub highlight: Option<u32>,
    pub cursor: Option<u32>,
    pub people_only: Option<String>,
    hidden_bots: std::collections::HashSet<u32>,
    // Remember the choice across sidebar filtering and temporary run merges.
    listed_bots: std::collections::HashSet<u32>,
    expanded_automation: std::collections::HashSet<u32>,
    pr_rows: HashMap<u32, Option<pulls::Update>>,
    bot_runs: HashMap<u32, std::ops::Range<usize>>,
    expanded_bots: std::collections::BTreeSet<u32>,
    pub galleries: gallery::Galleries,
    opening_read: Option<u32>,
    pub loading_older: bool,
    pub seek: Option<Goal>,
    pub older_error: bool,
    seam: Option<(usize, Pixels)>,
    compact_pages: usize,
    previous_first: Option<u32>,
    loaded_events: usize,
}

#[derive(Default)]
struct Senders {
    palette: identity::SenderColors,
    bots: std::collections::HashSet<String>,
}

impl Senders {
    fn observe(&mut self, messages: &[Message]) {
        self.palette.observe(messages);
        // Keybase flags bot senders on messages, not on the participant list.
        // Remember them when a refresh replaces older posts in this chat.
        self.bots.extend(
            messages
                .iter()
                .filter(|msg| msg.meta.bot)
                .map(|msg| username(&msg.author).to_ascii_lowercase()),
        );
    }
}

impl Timeline {
    pub(super) fn bot_sender(&self, chat: &str, lowercase_name: &str) -> bool {
        self.senders
            .get(chat)
            .is_some_and(|s| s.bots.contains(lowercase_name))
    }

    // Bound extra reads even when a bot has posted all day without a break.
    pub(super) fn start_fill(&mut self) {
        self.compact_pages = 3;
        self.previous_first = None;
    }

    pub(super) fn reset_bot_view(&mut self) {
        self.start_fill();
        self.expanded_bots.clear();
        self.listed_bots.clear();
        self.expanded_automation.clear();
        self.pr_rows.clear();
    }

    pub(super) fn automation_group(&self, id: u32) -> Option<(pulls::Automation, &[u32])> {
        let row = self.pr_rows.get(&id)?.as_ref()?;
        let group = &row.automation_group;
        (!group.is_empty()).then_some((row.automation()?, group))
    }

    pub(super) fn listing_prs(&self, chat: &Conversation, id: u32) -> bool {
        self.bot_runs
            .get(&id)
            .and_then(|r| chat.messages.get(r.end - 1))
            .is_some_and(|m| self.pr_rows.contains_key(&m.id))
    }

    pub(super) fn preview(chats: &[Conversation]) -> Self {
        let mut timeline = Self::default();
        for chat in chats {
            timeline
                .senders
                .entry(chat.id.clone())
                .or_default()
                .observe(&chat.messages);
        }
        timeline
    }

    // After catching up, keep the starting point for this visit. If new
    // messages arrive while reading history, jump to the actual unread gap.
    pub(super) fn read_boundary(&self, chat: &Conversation) -> u32 {
        if chat.read < chat.latest {
            chat.read
        } else {
            self.opening_read.unwrap_or(chat.read)
        }
    }

    // A hidden prefix can put the first painted row well past index three.
    fn near_top(&self, chat: &Conversation, start: usize) -> bool {
        chat.messages
            .iter()
            .take(start)
            .filter(|m| !self.hidden_bots.contains(&m.id))
            .nth(3)
            .is_none()
    }

    pub fn restore(session: Session) -> Self {
        let mut state = Self {
            last: session.chat,
            ..Default::default()
        };
        if let (Some(id), Some(p)) = (&state.last, session.position) {
            state.positions.insert(id.clone(), p);
        }
        state
    }
}

impl Inbox {
    pub(super) fn position(&self, chat: &Conversation) -> Option<Position> {
        // An offline cache can end before the saved row. Keep that target
        // until it loads or the reader moves away from the clipped top.
        let top = self.history.logical_scroll_top();
        if matches!(
            self.status,
            Status::Ready {
                thread_offline: true
            }
        ) && top.item_ix == 0
            && let Some(saved) = self.timeline.positions.get(&chat.id)
            && chat.messages.first().is_some_and(|m| saved.message < m.id)
        {
            return Some(*saved);
        }
        if self.history.is_following_tail() {
            return None;
        }
        let message = chat.messages.get(top.item_ix)?.id;
        Some(Position {
            message,
            offset: f32::from(top.offset_in_item),
        })
    }

    pub(super) fn remember_position(&mut self) {
        let Some(id) = self.selected.as_ref() else {
            return;
        };
        let Some(chat) = self.chat(id) else {
            return;
        };
        if chat.messages.is_empty() {
            return;
        }
        if let Some(p) = self.position(chat) {
            self.timeline.positions.insert(id.clone(), p);
        } else {
            self.timeline.positions.remove(id);
        }
    }

    pub(super) fn reset_history(&mut self, cx: &mut Context<Self>) {
        self.history = ListState::new(0, ListAlignment::Bottom, px(220.));
        self.history.set_follow_mode(FollowMode::Tail);
        self.reads.cancel();
        self.timeline.newest = 0;
        self.timeline.highlight = None;
        self.timeline.cursor = None;
        self.timeline.galleries = Default::default();
        self.timeline.opening_read = self
            .chats
            .iter()
            .find(|chat| Some(&chat.id) == self.selected.as_ref() && chat.read < chat.latest)
            .map(|chat| chat.read);
        self.timeline.start_fill();
        self.timeline.loaded_events = 0;
        self.timeline.seam = None;
        self.timeline.next = None;
        self.timeline.loading_older = false;
        self.timeline.seek = None;
        self.timeline.older_error = false;
        self.find_hit = None;
        if let Some(Panel::Find { hits }) = &mut self.panel {
            hits.clear();
        }
        self.sync_media(cx);
        let Some(id) = self.selected.clone() else {
            return;
        };
        let this = cx.weak_entity();
        self.history.set_scroll_handler(move |event, _, cx| {
            if !event.is_following_tail {
                let start = event.visible_range.start;
                let this = this.clone();
                let id = id.clone();
                cx.defer(move |cx| {
                    let _ = this.update(cx, |inbox, cx| {
                        if inbox.selected.as_ref() == Some(&id) {
                            inbox.reads.cancel();
                            if !inbox.timeline.older_error
                                && inbox
                                    .chat(&id)
                                    .is_some_and(|chat| inbox.timeline.near_top(chat, start))
                            {
                                inbox.older(cx);
                            }
                        }
                    });
                });
            }
        });
    }

    pub(super) fn history_query(&self) -> HistoryQuery {
        if self.timeline.loading_older {
            return HistoryQuery {
                next: self.timeline.next.clone(),
                goal: self.timeline.seek.clone(),
                ..Default::default()
            };
        }
        let chat = self
            .chats
            .iter()
            .find(|c| Some(&c.id) == self.selected.as_ref());
        let through = chat.and_then(|c| {
            if c.messages.is_empty() {
                self.timeline.positions.get(&c.id).map(|p| p.message)
            } else {
                self.position(c).map(|p| p.message)
            }
        });
        HistoryQuery {
            goal: through.map(Goal::Through),
            count: if through.is_some() {
                160
            } else if self.timeline.loaded_events > crate::chat::PAGE_SIZE
                && chat.is_some_and(|c| {
                    self.settings
                        .channels
                        .get(&c.id)
                        .is_some_and(|cfg| cfg.compact_bots)
                })
            {
                self.timeline.loaded_events.clamp(160, COMPACT_TAIL_LIMIT)
            } else {
                crate::chat::PAGE_SIZE
            },
            next: None,
        }
    }

    // The user can scroll or start Find while a tail refresh is in flight.
    // If the new viewport is outside that response, request the current window.
    pub(super) fn refresh_missed_view(&self, page: &ThreadPage) -> bool {
        if self.timeline.loading_older || page.offline || page.next.is_none() {
            return false;
        }
        matches!(self.history_query().goal, Some(Goal::Through(id))
            if page.messages.first().is_none_or(|m| m.id > id))
    }

    pub(super) fn accept_history(&mut self, mut page: ThreadPage, cx: &mut Context<Self>) {
        let id = self.selected.as_ref().expect("selected thread");
        let index = self.chats.iter().position(|c| &c.id == id).unwrap();
        let chat = &self.chats[index];
        // Keep jumps between matches across refreshes while dropping edited-out hits.
        let find_anchor = self
            .find_hit
            .filter(|_| self.panel_is(PanelKind::Find) && self.hit_index(chat).is_none());
        let first = chat.messages.is_empty();
        let anchor = if first {
            self.timeline.positions.get(id).copied()
        } else {
            self.position(chat)
        };
        let adding = self.timeline.loading_older;
        // A long local message can itself be at the top of the viewport.
        // Preserve the offset in memory even as the echo replaces that row.
        let local_anchor = if !adding && !self.history.is_following_tail() {
            let top = self.history.logical_scroll_top();
            top.item_ix
                .checked_sub(chat.messages.len())
                .and_then(|i| self.drafts.get(id)?.timeline_rows().nth(i))
                .map(|row| (row.anchor(), top.offset_in_item))
        } else {
            None
        };
        let seek = self.timeline.seek.take();
        let searching = matches!(seek, Some(Goal::Find(_)));
        let tail = !adding && self.history.is_following_tail();
        if seek.is_some() || (tail && page.events >= COMPACT_TAIL_LIMIT) {
            self.timeline.compact_pages = 0;
        } else if tail
            && !first
            && !page.offline
            && matches!(
                self.status,
                Status::Ready {
                    thread_offline: false
                }
            )
            && page.newest > self.timeline.newest
            && self.timeline.loaded_events < COMPACT_TAIL_LIMIT
            && self.timeline.compact_pages == 0
        {
            // A burst can push human rows off the page. Allow one measured
            // extension without changing the budget of a fill in progress.
            self.timeline.previous_first = None;
            self.timeline.compact_pages = 1;
        }
        self.timeline.loading_older = false;
        if page.offline && (page.events == 0 || (!adding && !first)) {
            self.timeline.highlight = None;
            self.timeline.older_error = adding;
            self.status = Status::Ready {
                thread_offline: true,
            };
            return;
        }
        self.timeline.older_error = page.offline && adding;
        // The service cursor includes control events that aren't rendered.
        self.timeline.loaded_events = if adding {
            self.timeline.loaded_events + page.events
        } else {
            page.events
        };
        let galleries = self.has_composer();
        let chat = &mut self.chats[index];
        self.timeline
            .senders
            .entry(id.clone())
            .or_default()
            .observe(&page.messages);
        let mut jump = None;
        let mut reveal = None;
        if adding {
            // Keep the boundary through any queued refresh until layout.
            self.timeline.previous_first = chat.messages.first().map(|m| m.id);
            if let Some(first) = chat.messages.first() {
                page.messages.retain(|m| m.id < first.id);
            }
            let n = page.messages.len();
            if let Some(goal @ Goal::Find(_)) = &seek {
                jump = page.messages.iter().rposition(|m| goal.reached(m));
                self.find_hit = jump.map(|i| page.messages[i].id);
            }
            page.messages.append(&mut chat.messages);
            chat.messages = page.messages;
            if let Some(Goal::Through(bound)) = seek
                && (!page.offline || chat.messages.first().is_some_and(|m| m.id <= bound))
            {
                jump = if let Some(target) = self.timeline.highlight {
                    chat.messages
                        .iter()
                        .position(|m| m.id == target)
                        .or_else(|| Some(chat.messages.partition_point(|m| m.id < target)))
                } else {
                    Some(chat.messages.partition_point(|m| m.id <= bound))
                };
            }
            // The old first row may lose its day and author headings when we
            // discover its predecessor. Anchor its bottom edge through reflow.
            if n > 0
                && seek.is_none()
                && self.history.logical_scroll_top().item_ix == 0
                && let Some(row) = self.history.bounds_for_item(0)
            {
                self.timeline.seam = Some((n, row.bottom()));
            }
            self.history.splice(0..0, n);
            if n > 0 && n < chat.messages.len() {
                self.history
                    .remeasure_items(n..gallery::Galleries::seam_end(&chat.messages, n));
            }
        } else {
            self.timeline.newest = page.newest;
            chat.messages = page.messages;
            self.timeline.cursor = self
                .timeline
                .cursor
                .filter(|id| chat.messages.binary_search_by_key(id, |m| m.id).is_ok());
        }
        if galleries {
            self.timeline.galleries.layout(&chat.messages);
            if adding && let Some((i, _)) = self.timeline.seam.as_mut() {
                *i = self.timeline.galleries.row(*i);
            }
        }
        self.timeline.next = page.next;
        self.reconcile_outgoing();
        let chat = &self.chats[index];
        let local = || {
            self.drafts
                .get(&chat.id)
                .into_iter()
                .flat_map(Draft::timeline_rows)
        };
        if !adding {
            self.history.reset(chat.messages.len() + local().count());
        }
        if let Some(i) = jump {
            self.history.scroll_to(ListOffset {
                item_ix: self.timeline.galleries.row(i),
                offset_in_item: px(0.),
            });
        } else if let Some(((token, receipt), offset_in_item)) = local_anchor
            && let Some(item_ix) = local()
                .position(|row| row.anchor().0 == token)
                .map(|i| chat.messages.len() + i)
                .or_else(|| {
                    chat.messages
                        .iter()
                        .position(|m| Some(m.id) == receipt || m.meta.outbox == Some(token))
                })
        {
            self.history.scroll_to(ListOffset {
                item_ix,
                offset_in_item,
            });
        } else if let Some(position) = anchor {
            let i = chat.messages.partition_point(|m| m.id < position.message);
            if i < chat.messages.len() {
                // Catch up can target read + 1 before its scan completes.
                // If that ID is a control event, reveal the row we scroll to
                // without highlighting it as an exact search or saved hit.
                if self.timeline.highlight == Some(position.message)
                    && chat.messages[i].id != position.message
                {
                    reveal = Some(chat.messages[i].id);
                }
                self.history.scroll_to(ListOffset {
                    item_ix: self.timeline.galleries.row(i),
                    offset_in_item: if self.timeline.galleries.row(i) == i
                        && chat.messages[i].id == position.message
                        && !self.folded_bot(chat, &chat.messages[i])
                    {
                        px(position.offset)
                    } else {
                        px(0.)
                    },
                });
            }
        } else if !adding {
            self.history.set_follow_mode(FollowMode::Tail);
        }
        if !adding || page.offline {
            self.status = Status::Ready {
                thread_offline: page.offline,
            };
        }
        let find_anchor =
            find_anchor.filter(|id| chat.messages.binary_search_by_key(id, |m| m.id).is_ok());
        if !searching
            && self.timeline.highlight.is_none()
            && let Some(msg) = jump.and_then(|i| chat.messages.get(i))
        {
            self.timeline.highlight = Some(msg.id);
        }
        self.update_hits(cx);
        self.find_hit = self.find_hit.or(find_anchor);
        if searching && let Some(id) = self.find_hit {
            self.reveal_bot_row(id, cx);
        }
        if let Some(id) = self.timeline.highlight.take()
            && self.panel.is_none()
        {
            if let Some(row) = reveal {
                self.reveal_bot_row(row, cx);
            } else {
                self.flash_hit(id, cx);
            }
        }
        self.sync_media(cx);
    }

    pub(super) fn jump_to_message(&mut self, id: &str, target: u32, cx: &mut Context<Self>) {
        let Some(chat) = self.chat(id) else {
            return;
        };
        if let Some(i) = chat.messages.iter().position(|m| m.id == target) {
            self.cancel_seek(cx);
            self.flash_hit(target, cx);
            if matches!(self.status, Status::Preview) {
                self.preview_scroll.scroll_to_item(i);
            }
            self.history.scroll_to(ListOffset {
                item_ix: self.timeline.galleries.row(i),
                offset_in_item: px(0.),
            });
            cx.notify();
        } else if self.has_composer()
            && self.selected.as_deref() == Some(id)
            && chat.messages.first().is_none_or(|m| target < m.id)
            && self.load_older(Some(Goal::Through(target)), cx)
        {
            self.timeline.highlight = Some(target);
        }
    }

    pub(super) fn step_cursor(&mut self, up: bool, cx: &mut Context<Self>) -> bool {
        if !self.showing_thread(cx) {
            return false;
        }
        let Some(chat) = self.active_chat(cx) else {
            return false;
        };
        if chat.messages.is_empty() {
            return false;
        }
        let len = chat.messages.len();
        let current = self
            .timeline
            .cursor
            .and_then(|id| chat.messages.binary_search_by_key(&id, |m| m.id).ok());
        let visible = |i: &usize| !self.timeline.hidden_bots.contains(&chat.messages[*i].id);
        let next = if up {
            (0..current.unwrap_or(len)).rev().find(visible)
        } else {
            (current.map_or(0, |i| i + 1)..len).find(visible)
        };
        let Some(next) = next.or(current) else {
            return false;
        };
        let target_id = chat.messages[next].id;
        self.timeline.cursor = Some(target_id);
        let row = self.timeline.galleries.row(next);
        if matches!(self.status, Status::Preview) {
            self.preview_scroll.scroll_to_item(next);
        }
        // Otherwise tail-following overrides the reveal on the next layout.
        self.history.pause_following_tail();
        self.history.scroll_to_reveal_item(row);
        cx.notify();
        true
    }

    pub(super) fn cursor_message(&self, cx: &App) -> Option<(&Conversation, usize)> {
        let id = self.timeline.cursor?;
        let chat = self.active_chat(cx)?;
        let index = chat.messages.binary_search_by_key(&id, |msg| msg.id).ok()?;
        Some((chat, index))
    }

    fn routine_bot(&self, msg: &crate::chat::Message) -> bool {
        msg.id != 0
            && msg.meta.text
            && !msg.meta.attachment
            && msg.attachment.is_none()
            && msg.meta.mentions.is_empty()
            && !msg.meta.channel_mention
            && msg.meta.reply_uid.is_none()
            && msg.meta.reply_to.is_none()
            && msg.meta.quote.is_none()
            && msg.meta.reactions.is_empty()
            && (msg.meta.bot
                || (!self.settings.bots.is_empty()
                    && self
                        .settings
                        .bots
                        .contains(&username(&msg.author).to_ascii_lowercase())))
    }

    fn can_fold_bot(&self, chat: &Conversation, msg: &crate::chat::Message) -> bool {
        self.settings
            .channels
            .get(&chat.id)
            .is_some_and(|c| c.compact_bots)
            && self.routine_bot(msg)
    }

    pub(super) fn toggle_people_only(&mut self, cx: &mut Context<Self>) {
        let Some(chat) = self.active_chat(cx) else {
            return;
        };
        self.timeline.people_only =
            (self.timeline.people_only.as_ref() != Some(&chat.id)).then(|| chat.id.clone());
        self.timeline.reset_bot_view();
        self.timeline.cursor = None;
        self.reads.cancel();
        self.history.remeasure();
        cx.notify();
    }

    pub(super) fn people_bar(&self, cx: &Context<Self>) -> Div {
        let count = self.timeline.hidden_bots.len();
        let theme = cx.theme();
        div()
            .flex()
            .items_center()
            .flex_shrink_0()
            .gap_2()
            .px_3()
            .py_1()
            .bg(theme.muted)
            .border_b_1()
            .border_color(theme.border)
            .child(super::panel_label("People only", cx))
            .child(
                super::metadata(cx)
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .child(format!("{count} hidden · Auto-read paused")),
            )
            .child(
                Button::new("show-all-posts")
                    .xsmall()
                    .ghost()
                    .label("Show all")
                    .tooltip("Show routine bot posts and resume normal read tracking")
                    .on_click(cx.listener(|s, _, _, cx| s.toggle_people_only(cx))),
            )
    }

    // An offset inside an expanded post is invalid once it folds again.
    pub(super) fn folded_bot(&self, chat: &Conversation, msg: &crate::chat::Message) -> bool {
        self.timeline.hidden_bots.contains(&msg.id)
            || (!self.timeline.expanded_bots.contains(&msg.id) && self.can_fold_bot(chat, msg))
    }

    pub(super) fn reveal_bot_row(&mut self, id: u32, cx: &mut Context<Self>) {
        if !self.timeline.expanded_bots.contains(&id)
            && let Some(chat) = self.active_chat(cx)
            && let Ok(i) = chat.messages.binary_search_by_key(&id, |m| m.id)
            && (self.can_fold_bot(chat, &chat.messages[i])
                || (self.timeline.people_only.as_ref() == Some(&chat.id)
                    && self.routine_bot(&chat.messages[i])))
        {
            self.timeline.expanded_bots.insert(id);
            if !matches!(self.status, Status::Preview) {
                self.history.remeasure_items(i..i + 1);
            }
            cx.notify();
        }
    }

    fn personal_review_button(
        &self,
        id: u32,
        target: u32,
        cx: &Context<Self>,
    ) -> impl IntoElement + Styled + use<> {
        let theme = cx.theme();
        status_chip("@YOU", Some(theme.warning), cx)
            .id("bot-personal")
            .test_support()
            .role(Role::Button)
            .aria_label("Jump to your review request")
            .py_1()
            .cursor_pointer()
            .hover(|el| el.bg(theme.warning.opacity(0.16)))
            .tooltip(|w, cx| {
                component::tooltip::Tooltip::new("Jump to your review request").build(w, cx)
            })
            .on_click(cx.listener(move |s, _, _, cx| s.jump_to_review(id, target, cx)))
    }

    fn jump_to_review(&mut self, id: u32, target: u32, cx: &mut Context<Self>) {
        let Some(chat) = self.active_chat(cx) else {
            return;
        };
        let Ok(index) = chat.messages.binary_search_by_key(&target, |m| m.id) else {
            return;
        };
        let Some(run) = self.timeline.bot_runs.get(&id) else {
            self.change_bot_view(id, true, cx);
            return;
        };
        if !run.contains(&index) {
            return;
        }
        if !self.timeline.listing_prs(chat, id) {
            self.toggle_bot_row(id, cx);
        }
        self.cancel_seek(cx);
        // Keep the compact list open. A normal message jump reveals the raw post.
        self.timeline.cursor = Some(target);
        if matches!(self.status, Status::Preview) {
            self.preview_scroll.scroll_to_item(index);
        } else {
            self.history.pause_following_tail();
            self.history.scroll_to(ListOffset {
                item_ix: index,
                offset_in_item: px(0.),
            });
        }
        cx.notify();
    }

    fn toggle_bot_row(&mut self, id: u32, cx: &mut Context<Self>) {
        self.change_bot_view(id, false, cx);
    }

    fn change_bot_view(&mut self, id: u32, originals: bool, cx: &mut Context<Self>) {
        let (chats, active) = self.visible(cx);
        let Some(&index) = chats.get(active) else {
            return;
        };
        self.layout_bots(Some(index));
        let chat = &self.chats[index];
        let Ok(i) = chat.messages.binary_search_by_key(&id, |m| m.id) else {
            return;
        };
        let range = self.timeline.bot_runs.get(&id).cloned().unwrap_or(i..i + 1);
        let ids: Vec<_> = chat.messages[range.clone()].iter().map(|m| m.id).collect();
        let chat_id = chat.id.clone();
        let collapse = self.timeline.expanded_bots.contains(&id);
        let listed = self.timeline.listing_prs(chat, id);
        let show_list = !originals
            && !collapse
            && !listed
            && ids.len() > 1
            && pulls::Summary::new(&chat.messages[range.clone()])
                .rows
                .values()
                .any(Option::is_some);
        if self
            .timeline
            .cursor
            .is_some_and(|cursor| ids.contains(&cursor))
        {
            self.timeline.cursor = Some(if originals { id } else { ids[0] });
        }
        if ids.len() > 1 && !originals {
            if matches!(self.status, Status::Preview) {
                self.preview_scroll.scroll_to_item(range.start);
            } else {
                self.history.pause_following_tail();
                if show_list {
                    self.history.scroll_to(ListOffset {
                        item_ix: range.start,
                        offset_in_item: px(0.),
                    });
                } else {
                    self.history.scroll_to_reveal_item(range.start);
                }
            }
        }
        for key in ids {
            self.timeline.listed_bots.remove(&key);
            if show_list {
                self.timeline.listed_bots.insert(key);
            } else if collapse || (listed && !originals) {
                self.timeline.expanded_bots.remove(&key);
            } else {
                self.timeline.expanded_bots.insert(key);
            }
        }
        if !matches!(self.status, Status::Preview) {
            self.history.remeasure_items(range);
        }
        if originals {
            self.jump_to_message(&chat_id, id, cx);
        }
        cx.notify();
    }

    pub(super) fn cursor_action(
        &mut self,
        key: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.showing_thread(cx) {
            return false;
        }
        let Some((chat, index)) = self.cursor_message(cx) else {
            if self.timeline.cursor.take().is_some() {
                cx.notify();
            }
            return false;
        };
        let msg = &chat.messages[index];
        let msg_id = msg.id;
        let chat_id = chat.id.clone();
        if self.collapsed_run(msg_id) {
            if key == "enter" && self.timeline.automation_group(msg_id).is_some() {
                self.toggle_automation(msg_id, cx);
                return true;
            }
            if matches!(key, "space" | "enter") {
                self.change_bot_view(
                    msg_id,
                    key == "enter" && self.timeline.listing_prs(chat, msg_id),
                    cx,
                );
                return true;
            }
            return false;
        }
        match key {
            "c" => {
                if msg.body.is_empty() {
                    return false;
                }
                cx.write_to_clipboard(ClipboardItem::new_string(msg.body.clone()));
                self.flash_action("COPIED", cx);
                true
            }
            "space" if self.can_fold_bot(chat, msg) => {
                self.toggle_bot_row(msg_id, cx);
                true
            }
            "s" if msg.can_react() && self.can_save_message() => {
                self.toggle_saved(&chat_id, msg_id, cx);
                true
            }
            "r" => self.reply_to(&chat_id, msg_id, window, cx),
            "e" => {
                if !self.can_react(&chat_id) || !msg.can_react() {
                    return false;
                }
                let anchor = self
                    .history
                    .bounds_for_item(self.timeline.galleries.row(index))
                    .map(|b| b.center())
                    .unwrap_or_else(|| point(px(360.), px(240.)));
                self.timeline.cursor = None;
                self.pick_emoji(
                    &chat_id,
                    super::reactions::Origin::Message(msg_id, anchor),
                    window,
                    cx,
                );
                true
            }
            "m" | "enter" => self.choose(&chat_id, msg_id, cx),
            _ => false,
        }
    }

    pub(super) fn timeline_minimap(
        &self,
        chat: &Conversation,
        cx: &Context<Self>,
    ) -> Option<AnyElement> {
        if !self.showing_thread(cx) {
            return None;
        }
        let len = chat.messages.len();
        if len <= 1 {
            return None;
        }
        let theme = cx.theme();
        let me = if matches!(self.status, Status::Preview) {
            Some("you")
        } else {
            self.username.as_deref()
        };
        let read = self.timeline.read_boundary(chat);
        let unread_idx = (read < chat.latest)
            .then(|| chat.messages.partition_point(|m| m.id <= read))
            .filter(|&i| i < len);
        let find_hits = self.find_hits();
        let mut markers: Vec<(usize, u32, Hsla, bool)> = Vec::new();
        if let Some(i) = unread_idx {
            markers.push((i, chat.messages[i].id, theme.info, false));
        }
        if let Some(me) = me {
            for (i, msg) in chat.messages.iter().enumerate() {
                if !msg.author.eq_ignore_ascii_case(me)
                    && super::content::has_self_mention(&msg.body, me)
                {
                    markers.push((i, msg.id, theme.primary, false));
                }
            }
        }
        for &i in find_hits {
            if let Some(msg) = chat.messages.get(i) {
                markers.push((i, msg.id, theme.warning, self.find_hit == Some(msg.id)));
            }
        }
        // Keep snap targets free of the cursor itself so clicking nearby doesn't snap back.
        let click_markers: Vec<(usize, u32)> =
            markers.iter().map(|&(i, id, _, _)| (i, id)).collect();
        if let Some(cursor_id) = self.timeline.cursor
            && let Some(i) = chat.messages.iter().position(|m| m.id == cursor_id)
        {
            markers.push((i, cursor_id, theme.foreground, true));
        }
        if markers.is_empty() {
            return None;
        }
        let border_color = theme.border.opacity(0.45);
        let chat_id = chat.id.clone();
        let bounds_cell = std::rc::Rc::new(std::cell::Cell::new(Bounds::<Pixels>::default()));
        let record_bounds = bounds_cell.clone();
        Some(
            div()
                .id("timeline-minimap")
                .test_support()
                .w(px(10.))
                .h_full()
                .flex_shrink_0()
                .cursor_pointer()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |s, event: &MouseDownEvent, window, cx| {
                        let bounds = bounds_cell.get();
                        let pad = px(6.);
                        let usable = (bounds.size.height - pad * 2.).max(px(1.));
                        let rel = ((event.position.y - bounds.top() - pad) / usable).clamp(0., 1.);
                        let snap = click_markers
                            .iter()
                            .min_by(|a, b| {
                                let ya = a.0 as f32 / (len - 1) as f32;
                                let yb = b.0 as f32 / (len - 1) as f32;
                                (ya - rel).abs().total_cmp(&(yb - rel).abs())
                            })
                            .filter(|m| {
                                let ym = m.0 as f32 / (len - 1) as f32;
                                (ym - rel).abs() * f32::from(usable) <= 10.
                            })
                            .map(|m| m.1);
                        let target = snap.or_else(|| {
                            let msgs = &s.chat(&chat_id)?.messages;
                            if msgs.is_empty() {
                                return None;
                            }
                            let idx = (rel * (msgs.len() - 1) as f32).round() as usize;
                            msgs.iter()
                                .enumerate()
                                .filter(|(_, m)| !s.timeline.hidden_bots.contains(&m.id))
                                .min_by_key(|(i, _)| i.abs_diff(idx))
                                .map(|(_, m)| m.id)
                        });
                        if let Some(target) = target {
                            if s.panel_is(PanelKind::Find) {
                                window.prevent_default();
                                s.show_panel(PanelKind::Find, window, cx);
                            } else if s.timeline.cursor.is_some() {
                                s.timeline.cursor = Some(target);
                            }
                            if !s.panel_is(PanelKind::Find) && s.collapsed_run(target) {
                                s.cancel_seek(cx);
                                let Some(chat) = s.chat(&chat_id) else { return };
                                let Ok(row) = chat.messages.binary_search_by_key(&target, |m| m.id)
                                else {
                                    return;
                                };
                                if matches!(s.status, Status::Preview) {
                                    s.preview_scroll.scroll_to_item(row);
                                }
                                s.history.scroll_to(ListOffset {
                                    item_ix: row,
                                    offset_in_item: px(0.),
                                });
                                cx.notify();
                            } else {
                                s.jump_to_message(&chat_id, target, cx);
                            }
                        }
                    }),
                )
                .child(
                    canvas(
                        move |bounds, _, _| {
                            record_bounds.set(bounds);
                            bounds
                        },
                        move |bounds, _, window, _| {
                            window.paint_quad(fill(
                                Bounds::new(bounds.origin, size(px(1.), bounds.size.height)),
                                border_color,
                            ));
                            let pad = px(6.);
                            let usable = (bounds.size.height - pad * 2.).max(px(1.));
                            for &(idx, _, color, active) in &markers {
                                let frac = idx as f32 / (len - 1) as f32;
                                let h = px(if active { 3. } else { 2. });
                                let w = if active {
                                    (bounds.size.width - px(2.)).max(px(4.))
                                } else {
                                    (bounds.size.width - px(4.)).max(px(3.))
                                };
                                let x = bounds.left() + (bounds.size.width - w) * 0.5;
                                let y = bounds.top() + pad + usable * frac - h * 0.5;
                                window
                                    .paint_quad(fill(Bounds::new(point(x, y), size(w, h)), color));
                            }
                        },
                    )
                    .size_full(),
                )
                .into_any_element(),
        )
    }

    fn can_fill_compact_history(&self) -> bool {
        self.timeline.compact_pages > 0
            && !self.timeline.loading_older
            && !self.timeline.older_error
            && self.timeline.next.is_some()
            && self.timeline.people_only.is_none()
            && self.has_composer()
            && !self.inbox_offline
            && matches!(
                self.status,
                Status::Ready {
                    thread_offline: false
                }
            )
            && self.panel.is_none()
            && self.lightbox.is_none()
    }

    pub(super) fn fill_compact_history(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.can_fill_compact_history() {
            return;
        }
        // An ordinary first page finishes the initial fill immediately.
        if self.timeline.bot_runs.is_empty() {
            if self.showing_thread(cx) {
                self.timeline.compact_pages = 0;
            }
            return;
        }
        let selected = self.selected.clone();
        let next = self.timeline.next.clone();
        cx.on_next_frame(window, move |s, _, cx| {
            if s.selected != selected
                || s.timeline.next != next
                || s.timeline.bot_runs.is_empty()
                || !s.can_fill_compact_history()
            {
                return;
            }
            let Some(chat) = s
                .active_chat(cx)
                .filter(|c| Some(&c.id) == selected.as_ref())
            else {
                return;
            };
            // Older can add zero rows to a scrollable thread when all new
            // posts join the top group or repeat PRs already in its list.
            let swallowed = s.timeline.previous_first.is_some_and(|id| {
                s.collapsed_run(id)
                    && s.timeline.bot_runs[&id].start == 0
                    && chat.messages.first().is_some_and(|m| m.id < id)
                    && !chat
                        .messages
                        .iter()
                        .take_while(|m| m.id < id)
                        .any(|m| s.timeline.pr_rows.contains_key(&m.id))
            });
            let fits = s.history.viewport_bounds().size.height > px(0.)
                && s.history.max_offset_for_scrollbar().y == px(0.);
            if !fits && !swallowed {
                s.timeline.compact_pages = 0;
            } else if s.load_older(None, cx) {
                s.timeline.compact_pages -= 1;
            }
        });
    }

    pub(super) fn finish_prepend(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some((index, bottom)) = self.timeline.seam.take() {
            let history = self.history.clone();
            cx.on_next_frame(window, move |_, _, cx| {
                if history.logical_scroll_top().item_ix == index
                    && let Some(row) = history.bounds_for_item(index)
                {
                    history.scroll_by(row.bottom() - bottom);
                    cx.notify();
                }
            });
        }
    }

    pub(super) fn message_badge(
        &self,
        name: &str,
        (ink, tint): (u32, u32),
        cx: &Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme();
        let compact = self.settings.compact;
        let size = px(if compact { 24. } else { 28. });
        let badge = div()
            .w(size)
            .flex_shrink_0()
            .h(size)
            .rounded(theme.radius)
            .bg(rgb(tint))
            .flex()
            .items_center()
            .justify_center()
            .font_family(theme.mono_font_family.clone())
            .text_size(px(if compact { 10. } else { 12. }))
            .font_weight(FontWeight::BOLD)
            .text_color(rgb(ink));
        self.sender_badge(badge, name, identity::initials(name), ink, cx)
    }

    pub(super) fn message(
        &self,
        chat: &Conversation,
        index: usize,
        icons_only: bool,
        cx: &Context<Self>,
    ) -> AnyElement {
        let draft = self.drafts.get(&chat.id);
        let outgoing = |i: usize| {
            draft?
                .timeline_rows()
                .nth(i.checked_sub(chat.messages.len())?)
        };
        let at = |i| {
            chat.messages
                .get(i)
                .or_else(|| outgoing(i).map(|row| &row.message))
        };
        let Some(msg) = at(index) else {
            return div().into_any_element();
        };
        let local = outgoing(index);
        let range = self.timeline.galleries.range(index);
        if range.start != index || self.timeline.hidden_bots.contains(&msg.id) {
            return div().h(px(0.)).into_any_element();
        }
        let gallery = range.len() > 1;
        let run = self.timeline.bot_runs.get(&msg.id);
        let rollup = self.collapsed_run(msg.id);
        let listed = rollup && self.timeline.listing_prs(chat, msg.id);
        let end = run
            .filter(|_| rollup && !listed)
            .map_or(range.end, |r| r.end);
        let last = if end > index + 1 {
            &chat.messages[end - 1]
        } else {
            msg
        };
        let theme = cx.theme();
        let prev = (0..index)
            .rev()
            .filter_map(at)
            .find(|m| !self.timeline.hidden_bots.contains(&m.id));
        let day = !msg.day.is_empty() && prev.is_none_or(|m| m.day != msg.day);
        let read = self.timeline.read_boundary(chat);
        let unread = read < last.id
            && read < chat.latest
            && prev.map_or(
                self.timeline.next.is_none()
                    || chat
                        .messages
                        .first()
                        .is_some_and(|m| m.id <= read.saturating_add(1)),
                |m| m.id <= read,
            );
        let foldable = local.is_none() && !gallery && self.can_fold_bot(chat, msg);
        let folded = foldable && !self.timeline.expanded_bots.contains(&msg.id);
        let grouped = !day
            && !unread
            && !foldable
            && prev.is_some_and(|m| msg.grouped_with(m) && !self.can_fold_bot(chat, m));
        let compact = self.settings.compact;
        let size = px(if compact { 24. } else { 28. });
        let is_cursor = local.is_none()
            && chat.messages[range.clone()]
                .iter()
                .any(|m| self.timeline.cursor == Some(m.id));
        // Reserve the same space beside the text through hover and local echo
        // confirmation. Gallery actions belong to the individual photos.
        let line_height = self.prose_line_height();
        let strip_height = (self.has_composer() && !gallery && !rollup)
            .then_some(rems(line_height.0.max(if compact { 1.5 } else { 1.625 })));
        let mut gutter = if grouped {
            div()
                .id("message-time")
                .test_support()
                .w(size)
                .flex_shrink_0()
                .h(strip_height.unwrap_or(line_height))
                .flex()
                .items_center()
                .justify_end()
                .when(!is_cursor, |el| {
                    el.opacity(0.).group_hover("message-row", |s| s.opacity(1.))
                })
                .font_family(theme.mono_font_family.clone())
                .text_size(px(if compact { 8. } else { 9. }))
                .whitespace_nowrap()
                .text_color(theme.muted_foreground)
                .child(msg.time.clone())
                .into_any_element()
        } else {
            div().w(size).flex_shrink_0().into_any_element()
        };
        let mut actions = strip_height.map(|height| {
            div()
                .flex()
                .justify_end()
                .items_center()
                .flex_shrink_0()
                .w(rems(if icons_only { 5. } else { 8. }))
                .h(height)
                .when(local.is_none() && msg.can_react(), |slot| {
                    slot.when(!is_cursor, |slot| {
                        slot.invisible().group_hover("message-row", |s| s.visible())
                    })
                    .child(self.message_actions(chat, msg, icons_only, cx))
                })
                .when(local.is_some_and(|row| row.slow()), |slot| {
                    slot.child(
                        div()
                            .id("sending")
                            .test_support()
                            .aria_label("Sending…")
                            .child(gpui_kit::component::spinner::Spinner::new().xsmall()),
                    )
                })
        });
        let mut body = div().min_w_0().flex_1();
        if !gallery {
            body = body.children(self.reaction_highlight(chat, msg, cx));
        }
        if !grouped && !folded {
            let name = identity::username(&msg.author);
            let account = if matches!(self.status, Status::Preview) {
                Some("you")
            } else {
                self.username.as_deref()
            };
            let (ink, tint) = if local.is_some() {
                identity::OWN[usize::from(theme.mode.is_dark())]
            } else {
                self.timeline.senders[&chat.id]
                    .palette
                    .colors(name, account, theme.mode.is_dark())
            };
            gutter = self.message_badge(name, (ink, tint), cx);
            let is_me = account.is_some_and(|me| me.eq_ignore_ascii_case(name));
            let in_bot_list =
                !name.is_empty() && self.settings.bots.contains(&name.to_ascii_lowercase());
            let is_bot = msg.meta.bot || in_bot_list;
            let can_toggle_bot =
                !name.is_empty() && name != "Keybase" && !is_me && (!msg.meta.bot || in_bot_list);
            let target_user = name.to_owned();
            let sender_el = div()
                .id(("sender-name", msg.id as usize))
                .test_support()
                .min_w_0()
                .font_weight(FontWeight::BOLD)
                .text_color(rgb(ink))
                .when(can_toggle_bot, |el| {
                    el.on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |s, e: &MouseDownEvent, window, cx| {
                            cx.stop_propagation();
                            let view = cx.weak_entity();
                            let user = target_user.clone();
                            s.open_context_menu(
                                e.position,
                                move |menu, _, _| {
                                    menu.item(Inbox::bot_menu_item(user, in_bot_list, view))
                                },
                                window,
                                cx,
                            );
                        }),
                    )
                })
                .child(msg.author.clone());
            body = body.child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(sender_el)
                    .when(foldable, |row| {
                        let id = msg.id;
                        row.child(
                            Button::new("collapse-bot")
                                .ghost()
                                .xsmall()
                                .compact()
                                .icon(IconName::ChevronDown)
                                .accessibility_label(if run.is_some() {
                                    "Collapse bot updates"
                                } else {
                                    "Collapse bot post"
                                })
                                .tooltip(if run.is_some() {
                                    "Collapse bot updates · Space"
                                } else {
                                    "Collapse bot post · Space"
                                })
                                .on_click(cx.listener(move |s, _, _, cx| s.toggle_bot_row(id, cx))),
                        )
                    })
                    .when(is_bot, |row| {
                        row.child(Inbox::bot_badge(
                            Some(("sender-bot-badge", msg.id as usize).into()),
                            true,
                            cx,
                        ))
                    })
                    .child(div().flex_1())
                    .child(
                        super::metadata(cx)
                            .id("message-time")
                            .test_support()
                            .flex_shrink_0()
                            .child(msg.time.clone()),
                    ),
            );
        }
        if let Some(quote) = &msg.meta.quote {
            let reply_to = msg.meta.reply_to;
            let chat_id = chat.id.clone();
            body = body.child(
                div()
                    .id("message-quote")
                    .test_support()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .truncate()
                    .pl_2()
                    .border_l_2()
                    .border_color(theme.border)
                    .when_some(reply_to, |row, target| {
                        row.cursor_pointer()
                            .hover(|s| s.text_color(theme.foreground))
                            .on_click(cx.listener(move |s, _, _, cx| {
                                s.jump_to_message(&chat_id, target, cx)
                            }))
                    })
                    .child(quote.clone()),
            );
        }
        let react = |area: Stateful<Div>| {
            let chat_id = chat.id.clone();
            let id = msg.id;
            area.on_mouse_down(
                MouseButton::Right,
                cx.listener(move |s, e: &MouseDownEvent, w, cx| {
                    cx.stop_propagation();
                    s.pick_emoji(&chat_id, reactions::Origin::Message(id, e.position), w, cx);
                }),
            )
        };
        let body = if listed && run.is_some_and(|r| r.start != index) {
            gutter = div().into_any_element();
            body.child(self.pr_row(msg, icons_only, cx))
                .into_any_element()
        } else if folded
            && !rollup
            && let Some(update) = pulls::Update::single(msg)
        {
            gutter = div().into_any_element();
            body.child(
                self.pr_entry(msg, Some(&update), icons_only, cx)
                    .id("compact-post")
                    .when(self.has_composer(), react)
                    .test_support(),
            )
            .into_any_element()
        } else if folded {
            let id = msg.id;
            let last = run.map_or(msg, |r| &chat.messages[r.end - 1]);
            let mut label = String::new();
            let mut badges = Vec::new();
            let mut outcomes = Vec::new();
            let me = self.username.as_deref().unwrap_or_default();
            let mut review = None;
            if let Some(run) = run {
                let mut badge = |name: &'static str, text: String, color| {
                    label.push_str(&text);
                    label.push_str(" · ");
                    badges.push(
                        status_chip(text.clone(), color, cx)
                            .id(name)
                            .test_support()
                            .aria_label(text),
                    );
                };
                badge(
                    "bot-updates",
                    format!("{} updates", run.len()),
                    Some(theme.info),
                );
                let digest = pulls::Summary::new(&chat.messages[run.clone()]);
                review = digest.review_target(me);
                let count = digest.linked;
                outcomes = digest.outcomes();
                if count > 0 {
                    badge(
                        "bot-prs",
                        format!("{count} PR{}", if count == 1 { "" } else { "s" }),
                        None,
                    );
                }
            }
            if review.is_some() {
                label.push_str("@YOU · ");
            }
            let has_updates = !outcomes.is_empty();
            let summary = if has_updates {
                outcomes.join(" · ")
            } else {
                crate::actions::attention_preview(&last.body)
            };
            label.push_str(&summary);
            let action = if listed {
                "Collapse update list"
            } else if has_updates {
                "Show update list"
            } else if rollup {
                "Expand bot updates"
            } else {
                "Expand bot post"
            };
            gutter = div().into_any_element();
            let header = div()
                .min_w_0()
                .flex_1()
                .id(if rollup { "bot-rollup" } else { "compact-post" })
                .when(self.has_composer() && !rollup, react)
                .test_support()
                .role(Role::Button)
                .aria_label(format!(
                    "{action} · {} · {} · {label}",
                    last.time, msg.author
                ))
                .cursor_pointer()
                .flex()
                .items_center()
                .gap_1p5()
                .when(rollup && icons_only, |row| row.flex_wrap())
                .when(rollup, |row| {
                    row.border_1()
                        .border_color(theme.border)
                        .bg(theme.muted.opacity(0.45))
                        .rounded(theme.radius)
                        .px_1p5()
                        .py_1()
                        .hover(|row| row.border_color(theme.info))
                })
                .tooltip(move |w, cx| {
                    component::tooltip::Tooltip::new(format!("{action} · Space\n{label}"))
                        .max_w(rems(28.))
                        .build(w, cx)
                })
                .on_click(cx.listener(move |s, _, _, cx| s.toggle_bot_row(id, cx)))
                .child(
                    Icon::new(if listed {
                        IconName::ChevronDown
                    } else {
                        IconName::ChevronRight
                    })
                    .xsmall(),
                )
                .child(super::metadata(cx).flex_shrink_0().child(last.time.clone()))
                .child(
                    div()
                        .min_w_0()
                        .max_w(relative(0.27))
                        .font_weight(FontWeight::MEDIUM)
                        .when(rollup, |name| {
                            name.text_xs().font_weight(FontWeight::SEMIBOLD)
                        })
                        .truncate()
                        .child(msg.author.clone()),
                )
                .when(!badges.is_empty(), |row| {
                    row.child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1p5()
                            .flex_wrap()
                            .min_w_0()
                            .children(badges),
                    )
                })
                .child(
                    div()
                        .min_w_0()
                        .flex_1()
                        .when(rollup, |text| text.text_color(theme.muted_foreground))
                        .id("bot-summary")
                        .test_support()
                        .aria_label(summary.clone())
                        .map(|text| {
                            if !has_updates {
                                return text.truncate().child(summary);
                            }
                            // Keep each count with its label. Only the first flex line
                            // is visible. The header tooltip includes every outcome.
                            text.text_xs()
                                .flex()
                                .flex_wrap()
                                .h(rems(1.))
                                .line_height(rems(1.))
                                .overflow_hidden()
                                .children(outcomes.into_iter().enumerate().map(|(i, part)| {
                                    div()
                                        .id(("bot-outcome", i))
                                        .test_support()
                                        .flex_shrink_0()
                                        .max_w_full()
                                        .truncate()
                                        .child(if i == 0 { part } else { format!(" · {part}") })
                                }))
                        }),
                );
            body.flex()
                .flex_col()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_1()
                        .child(header)
                        .when_some(review, |row, target| {
                            row.child(self.personal_review_button(id, target, cx))
                        })
                        .when(listed, |row| {
                            row.child(
                                Button::new("show-bot-posts")
                                    .xsmall()
                                    .outline()
                                    .label("Posts")
                                    .tooltip("Expand all original messages")
                                    .on_click(cx.listener(move |s, _, _, cx| {
                                        s.change_bot_view(id, true, cx)
                                    })),
                            )
                        }),
                )
                .when(listed && self.timeline.pr_rows.contains_key(&id), |body| {
                    body.child(self.pr_row(msg, icons_only, cx))
                })
                .into_any_element()
        } else if gallery {
            body.child(self.gallery(chat, &chat.messages[range.clone()], cx))
                .into_any_element()
        } else {
            body.child(
                div()
                    .flex()
                    .gap_2()
                    .child(
                        div()
                            .id("reaction-target")
                            .when(msg.can_react() && self.has_composer(), react)
                            .test_support()
                            .min_w_0()
                            .flex_1()
                            .child(self.message_content(chat, msg, strip_height, cx)),
                    )
                    .children(actions.take()),
            )
            .child(self.media_row(chat, msg, cx))
            .children(self.message_footer(chat, msg, cx))
            .into_any_element()
        };
        let row_id = local.map_or_else(
            || ElementId::from(("message", msg.id as usize)),
            |row| row.element_id(),
        );
        div()
            .id(row_id)
            .when(
                self.has_composer()
                    && self.settings.mark_read
                    && end == chat.messages.len()
                    && chat.read < chat.latest,
                |row| row.child(self.read_marker(chat, cx)),
            )
            .test_support()
            .w_full()
            .px(px(if compact { 12. } else { 16. }))
            .text_size(self.settings.message_size())
            .when(day, |v| {
                let rule = || div().flex_1().h(px(1.)).bg(theme.border);
                v.child(
                    div()
                        .flex()
                        .items_center()
                        .gap_3()
                        .mt_2()
                        .child(rule())
                        .child(super::panel_label(&msg.day, cx))
                        .child(rule()),
                )
            })
            .when(unread, |v| {
                let rule = || div().flex_1().h(px(1.)).bg(theme.info.opacity(0.45));
                let text_color = super::Inbox::readable_accent(theme.info, theme.is_dark());
                v.child(
                    div()
                        .id("unread")
                        .test_support()
                        .flex()
                        .items_center()
                        .gap_2()
                        .mt_2()
                        .mb_1()
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(rule())
                        .child(
                            div()
                                .px_2()
                                .py_0p5()
                                .rounded(theme.radius)
                                .border_1()
                                .border_color(theme.info.opacity(0.45))
                                .bg(theme.info.opacity(0.14))
                                .font_family(theme.mono_font_family.clone())
                                .text_size(px(10.))
                                .text_color(text_color)
                                .child(if chat.read < last.id {
                                    "UNREAD"
                                } else {
                                    "NEW SINCE LAST VISIT"
                                }),
                        )
                        .child(rule()),
                )
            })
            .child({
                let is_hit = self.find_hit == Some(msg.id);
                let in_find = self.panel_is(PanelKind::Find);
                let flash_color = theme.primary;
                let seq = self.highlight_seq;
                let is_target = !gallery && self.is_action_target(chat, msg);
                let row = div()
                    .relative()
                    .group("message-row")
                    .when(is_target, |row| row.bg(theme.primary.opacity(0.07)))
                    .flex()
                    .items_start()
                    .when(folded, |row| row.items_center())
                    .gap(px(if compact { 8. } else { 12. }))
                    .rounded(theme.radius)
                    .px_1()
                    .mx(px(-4.))
                    .pt(px(if grouped || folded {
                        1.
                    } else if compact {
                        4.
                    } else {
                        6.
                    }))
                    .pb(px(if compact { 1. } else { 2. }))
                    .when(is_cursor, |r| {
                        r.bg(theme.list_active).child(
                            div()
                                .id("cursor-rail")
                                .test_support()
                                .absolute()
                                .left_0()
                                .top_0p5()
                                .bottom_0p5()
                                .w(px(2.))
                                .bg(theme.primary),
                        )
                    })
                    .when(!is_cursor && is_hit && in_find, |r| r.bg(theme.accent))
                    .when(!is_cursor && !(is_hit && in_find), |r| {
                        r.hover(|s| s.bg(theme.list_hover.opacity(0.45)))
                    })
                    .child(gutter)
                    .child(body)
                    .children(actions);
                if is_hit && !in_find && self.flash_active {
                    row.with_animation(
                        ("jump-flash", seq),
                        Animation::new(std::time::Duration::from_millis(950))
                            .with_easing(|t| 1. - (1. - t).powi(2)),
                        move |r, delta| r.bg(flash_color.opacity(0.28 * (1. - delta))),
                    )
                    .into_any_element()
                } else {
                    row.into_any_element()
                }
            })
            .into_any_element()
    }

    pub(super) fn message_list(
        &self,
        chat: &Conversation,
        icons_only: bool,
        cx: &Context<Self>,
    ) -> AnyElement {
        let container = div()
            .id((ElementId::from("history"), chat.id.clone()))
            .test_support()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .h_full();
        if matches!(self.status, Status::Preview) {
            return container
                .track_scroll(&self.preview_scroll)
                .overflow_y_scroll()
                .children((0..chat.messages.len()).map(|i| self.message(chat, i, icons_only, cx)))
                .into_any_element();
        }
        if self.selected.as_ref() != Some(&chat.id) {
            return container.into_any_element();
        }
        // Only the visual list includes the draft's local suffix. Keep the
        // confirmed prefix intact for read tracking, paging and scroll anchors.
        let confirmed = chat.messages.len();
        let local = self
            .drafts
            .get(&chat.id)
            .map_or(0, |draft| draft.timeline_rows().count());
        let count = self.history.item_count();
        if count >= confirmed && count != confirmed + local {
            self.history.splice(confirmed..count, local);
        }
        let this = cx.entity();
        let id = chat.id.clone();
        let index = self.chats.iter().position(|c| c.id == id).unwrap();
        container
            .child(
                list(self.history.clone(), move |i, _, cx| {
                    this.update(cx, |inbox, cx| {
                        match inbox.chats.get(index).filter(|c| c.id == id) {
                            Some(chat) => inbox.message(chat, i, icons_only, cx),
                            None => div().into_any_element(),
                        }
                    })
                })
                .size_full(),
            )
            .into_any_element()
    }
}

impl Inbox {
    pub(super) fn save_session(&mut self) {
        if !cfg!(test) && self.backend.is_some() && self.selected.is_some() {
            self.remember_position();
            let position = self
                .selected
                .as_ref()
                .and_then(|id| self.timeline.positions.get(id).copied());
            Session {
                chat: self.selected.clone(),
                position,
            }
            .save();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Inbox, Session, Status, ThreadPage};
    use crate::{
        chat::{Goal, Message},
        init, preview,
    };
    use gpui_kit::{
        AppContext, ListOffset, TestAppContext, base::Root, px, size, test::TestWindowExt,
    };

    #[test]
    fn hidden_prefix_does_not_block_older_history() {
        let mut chat = preview::conversations().remove(0);
        chat.messages = page(1..=10).messages;
        let mut timeline = super::Timeline::default();
        timeline.hidden_bots.extend(1..=6);
        assert!(timeline.near_top(&chat, 6));
        assert!(timeline.near_top(&chat, 9));
        assert!(!timeline.near_top(&chat, 10));
    }

    #[gpui_kit::test]
    fn compact_history_uses_measured_room_and_a_bounded_budget(cx: &mut TestAppContext) {
        cx.update(init);
        for (case, fetch) in [
            ("short", true),
            ("scrollable", false),
            ("absorbed", true),
            ("unread", false),
            ("visible older", false),
            ("budget spent", false),
            ("offline", false),
            ("reconnected", true),
            ("seek", false),
            ("people", false),
            ("error", false),
            ("switched", false),
        ] {
            let mut entity = None;
            let handle = cx.open_window(size(px(940.), px(620.)), |w, cx| {
                let v = cx.new(|cx| {
                    let mut s = Inbox::new(preview::conversations(), w, cx);
                    s.backend = Some(crate::backend::Backend("unused".into()));
                    s.settings.mark_read = false;
                    s.selected = Some("api".into());
                    s.settings.update_channel("api", |c| c.compact_bots = true);
                    s.chats[0].messages.clear();
                    s.chats[0].read = if case == "unread" { 100 } else { 140 };
                    s.chats[0].latest = 140;
                    s.reset_history(cx);
                    let mut rows = page(101..=140);
                    let bots =
                        if matches!(case, "scrollable" | "absorbed" | "unread" | "visible older") {
                            2
                        } else {
                            40
                        };
                    for m in &mut rows.messages[..bots] {
                        m.meta.text = true;
                        m.meta.bot = true;
                    }
                    if case == "reconnected" {
                        let mut cached = page(120..=135);
                        cached.offline = true;
                        s.accept_history(cached, cx);
                    }
                    rows.offline = case == "offline";
                    s.accept_history(rows, cx);
                    match case {
                        "budget spent" => s.timeline.compact_pages = 0,
                        "error" => s.timeline.older_error = true,
                        "people" => s.toggle_people_only(cx),
                        "absorbed" | "unread" | "visible older" | "seek" => {
                            let mut older = page(61..=100);
                            for m in &mut older.messages {
                                m.meta.text = true;
                                m.meta.bot = true;
                            }
                            if case == "visible older" {
                                older.messages[0].meta.bot = false;
                            }
                            s.timeline.loading_older = true;
                            if case == "seek" {
                                s.timeline.seek = Some(Goal::Through(80));
                            }
                            s.accept_history(older, cx);
                            assert_eq!(s.history_query().count, 160);
                        }
                        _ => (),
                    }
                    s
                });
                entity = Some(v.clone());
                Root::new(v, w, cx)
            });
            let v = entity.unwrap();
            cx.update_window(handle.into(), |_, w, cx| {
                w.render_frame(cx);
                if case == "switched" {
                    v.update(cx, |s, _| s.selected = Some("different".into()));
                }
                w.simulate_next_frame(cx);
                let s = v.read(cx);
                assert_eq!(s.timeline.loading_older, fetch, "{case}");
                if fetch {
                    assert_eq!(s.timeline.compact_pages, 2);
                    assert_eq!(s.history_query().next, s.timeline.next);
                }
            })
            .unwrap();
        }
    }

    #[gpui_kit::test]
    fn older_duplicate_prs_survive_a_queued_refresh(cx: &mut TestAppContext) {
        cx.update(init);
        for (distinct, scrolled) in [(false, false), (true, false), (false, true)] {
            let mut entity = None;
            let handle = cx.open_window(size(px(940.), px(520.)), |w, cx| {
                let v = cx.new(|cx| {
                    let mut s = Inbox::new(preview::conversations(), w, cx);
                    s.backend = Some(crate::backend::Backend("unused".into()));
                    s.settings.mark_read = false;
                    s.selected = Some("api".into());
                    s.settings.update_channel("api", |c| c.compact_bots = true);
                    s.chats[0].messages.clear();
                    s.reset_history(cx);
                    let posts = |range| {
                        let mut rows = page(range);
                        rows.events = 40;
                        for m in rows.messages.iter_mut().filter(|m| m.id <= 42) {
                            m.meta.text = true;
                            m.meta.bot = true;
                            let n = if distinct && m.id < 41 {2} else {1};
                            m.body = format!("app#{n} updated by jay: New version https://github.com/team/app/pull/{n}");
                        }
                        rows
                    };
                    s.accept_history(posts(41..=65), cx);
                    s.timeline.listed_bots.insert(41);
                    s.timeline.loading_older = true;
                    s.accept_history(posts(38..=40), cx);
                    assert_eq!(s.history_query().count, 160);
                    let mut refresh = posts(38..=66);
                    if scrolled {
                        s.history.pause_following_tail();
                        refresh.events = 360;
                    }
                    s.accept_history(refresh, cx);
                    s
                });
                entity = Some(v.clone());
                Root::new(v, w, cx)
            });
            let v = entity.unwrap();
            cx.update_window(handle.into(), |_, w, cx| {
                w.render_frame(cx);
                assert!(v.read(cx).history.max_offset_for_scrollbar().y > px(0.));
                w.simulate_next_frame(cx);
                assert_eq!(v.read(cx).timeline.loading_older, !distinct);
                if !distinct {
                    assert_eq!(v.read(cx).timeline.compact_pages, 2);
                }
            })
            .unwrap();
        }
    }

    #[gpui_kit::test]
    fn people_only_skips_a_hidden_prefix_in_the_virtual_list(cx: &mut TestAppContext) {
        cx.update(init);
        let handle = cx.open_window(size(px(940.), px(620.)), |w, cx| {
            let v = cx.new(|cx| {
                let mut inbox = Inbox::new(preview::conversations(), w, cx);
                inbox.selected = Some("api".into());
                inbox.chats[0].messages.clear();
                inbox.reset_history(cx);
                let mut rows = page(1..=100);
                for msg in &mut rows.messages[..10] {
                    msg.meta.bot = true;
                    msg.meta.text = true;
                }
                inbox.accept_history(rows, cx);
                inbox.toggle_people_only(cx);
                inbox
            });
            Root::new(v, w, cx)
        });
        cx.update_window(handle.into(), |_, w, cx| {
            w.render_frame(cx);
            w.press("j", cx);
            w.render_frame(cx);
            assert!(w.find(("message", 11usize)).visible());
            assert!(w.within(("message", 11usize)).find("cursor-rail").visible());
            assert!(w.try_find(("message", 10usize)).is_none());
            w.click("show-all-posts", cx);
            w.press("j", cx);
            assert!(w.find(("message", 1usize)).visible());
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn people_only_keeps_context_and_skips_hidden_rows(cx: &mut TestAppContext) {
        cx.update(init);
        let mut entity = None;
        let handle = cx.open_window(size(px(1100.), px(720.)), |w, cx| {
            let v = cx.new(|cx| {
                let mut chats = preview::conversations();
                let chat = &mut chats[0];
                chat.read = 1;
                let rows = &mut chat.messages;
                rows[0].meta.bot = true;
                rows[1].meta.reply_to = Some(1);
                rows[2].author = "buildbot".into();
                rows[3].meta.bot = true;
                rows[4].meta.bot = true; // replies to the current user
                let mut inbox = Inbox::new(chats, w, cx);
                inbox.settings.bots.insert("buildbot".into());
                inbox.toggle_saved("api", 4, cx);
                inbox
            });
            entity = Some(v.clone());
            Root::new(v, w, cx)
        });
        let v = entity.unwrap();
        cx.update_window(handle.into(), |_, w, cx| {
            w.render_frame(cx);
            w.click("toggle-details", cx);
            w.click("detail-people-only", cx);
            assert_eq!(w.find("detail-people-only").checked(), Some(true));
            for i in 1usize..=5 {
                assert_eq!(w.try_find(("message", i)).is_some(), i != 3);
            }
            v.update(cx, |s, cx| {
                s.timeline.cursor = Some(2);
                assert!(s.step_cursor(false, cx));
                assert_eq!(s.timeline.cursor, Some(4));
                assert!(s.step_cursor(true, cx));
                assert_eq!(s.timeline.cursor, Some(2));
                s.jump_to_message("api", 3, cx);
            });
            w.render_frame(cx);
            assert!(w.find(("message", 3usize)).visible());
            w.click("show-all-posts", cx);
            assert_eq!(w.find("detail-people-only").checked(), Some(false));
            w.click("detail-people-only", cx);
            w.press("ctrl-tab", cx);
            assert!(w.try_find("show-all-posts").is_none());
            assert_eq!(v.read(cx).chats[0].read, 1);
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn consecutive_dependency_prs_expand_in_place(cx: &mut TestAppContext) {
        cx.update(init);
        let mut entity = None;
        let handle = cx.open_window(size(px(1000.), px(700.)), |w, cx| {
            let v = cx.new(|cx| {
                let mut s = Inbox::new(preview::conversations(), w, cx);
                s.selected = Some("api".into());
                s.backend = Some(crate::backend::Backend("unused".into()));
                s.settings.mark_read = false;
                s.settings.update_channel("api", |c| c.compact_bots = true);
                s.chats[0].messages.clear();
                s.reset_history(cx);
                let mut rows = page(1..=8);
                for m in &mut rows.messages {
                    let n = m.id;
                    let actor = match n {
                        2 | 7 | 8 => "kai",
                        3 => "review requested from jo by dependabot[bot]",
                        5 => "renovate[bot]",
                        _ => "dependabot[bot]",
                    };
                    let event = if n == 3 {
                        actor.to_owned()
                    } else {
                        format!("opened by {actor}")
                    };
                    m.meta.bot = true;
                    m.meta.text = true;
                    let title = if n > 6 {
                        "Auto-update api to abc1234"
                    } else {
                        "Bump tools"
                    };
                    m.body =
                        format!("app#{n} {event}: {title}\nhttps://github.com/team/app/pull/{n}");
                }
                s.accept_history(rows, cx);
                s
            });
            entity = Some(v.clone());
            Root::new(v, w, cx)
        });
        let v = entity.unwrap();
        cx.update_window(handle.into(), |_, w, cx| {
            w.render_frame(cx);
            w.click("bot-rollup", cx);
            for id in 1usize..=3 {
                assert!(w.within(("message", id)).find("pr-title").visible());
            }
            assert!(w.try_find(("message", 4usize)).is_none());
            assert_eq!(
                w.within(("message", 6usize))
                    .find("automation-group")
                    .label(),
                Some("Expand 3 dependency PRs")
            );
            w.within(("message", 6usize)).click("automation-group", cx);
            for id in 4usize..=6 {
                assert!(w.within(("message", id)).find("pr-title").visible());
            }
            v.update(cx, |s, cx| {
                s.timeline.cursor = Some(4);
                assert!(s.cursor_action("enter", w, cx));
                assert_eq!(s.timeline.cursor, Some(6));
            });
            w.render_frame(cx);
            assert!(w.try_find(("message", 4usize)).is_none());
            assert!(w.try_find(("message", 7usize)).is_none());
            let auto = w.within(("message", 8usize));
            assert_eq!(
                auto.find("automation-group").label(),
                Some("Expand 2 auto-update PRs")
            );
            w.within(("message", 8usize)).click("automation-group", cx);
            assert!(w.within(("message", 7usize)).find("pr-title").visible());
            w.click("show-bot-posts", cx);
            assert!(
                w.within(("message", 4usize))
                    .find("reaction-target")
                    .visible()
            );
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn review_jump_reveals_an_offscreen_row_in_a_long_group(cx: &mut TestAppContext) {
        cx.update(init);
        let handle = cx.open_window(size(px(980.), px(520.)), |w, cx| {
            let view = cx.new(|cx| {
                let mut s = Inbox::new(preview::conversations(), w, cx);
                s.selected = Some("api".into());
                s.backend = Some(crate::backend::Backend("unused".into()));
                s.username = Some("jo".into());
                s.settings.mark_read = false;
                s.settings.update_channel("api", |c| c.compact_bots = true);
                s.chats[0].messages.clear();
                s.reset_history(cx);
                let mut rows = page(1..=60);
                for m in &mut rows.messages {
                    let n = m.id;
                    let action = if n == 32 || n == 51 {
                        "review requested from jo"
                    } else {
                        "opened"
                    };
                    m.meta.bot = true;
                    m.meta.text = true;
                    m.body = format!(
                        "app#{n} {action} by kai: Check this\nhttps://github.com/team/app/pull/{n}"
                    );
                }
                s.accept_history(rows, cx);
                s
            });
            Root::new(view, w, cx)
        });
        cx.update_window(handle.into(), |_, w, cx| {
            w.render_frame(cx);
            w.click("bot-personal", cx);
            w.render_frame(cx);
            let row = w.within(("message", 32usize));
            assert!(row.find("cursor-rail").visible());
            assert!(row.find("review-you").visible());
            let latest = w.find("latest").bounds();
            assert!(latest.bottom() <= w.find("thread").bounds().bottom());
            assert!(latest.right() <= w.find("toggle-details").bounds().left());
        })
        .unwrap();
        cx.simulate_window_resize(handle.into(), size(px(720.), px(520.)));
        cx.update_window(handle.into(), |_, w, cx| {
            w.render_frame(cx);
            assert!(w.find("latest").bounds().size.width <= px(32.));
            w.click("toggle-details", cx);
            w.render_frame(cx);
            let latest = w.find("latest").bounds();
            assert!(latest.left() >= w.find("detail-pane").bounds().left());
            assert!(latest.right() <= w.find("close-details").bounds().left());
            w.click("latest", cx);
            w.render_frame(cx);
            assert!(w.try_find("latest").is_none());
            assert!(w.find(("message", 60usize)).visible());
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn a_personal_review_stays_visible_when_combined_or_filtered(cx: &mut TestAppContext) {
        cx.update(init);
        let mut entity = None;
        let handle = cx.open_window(size(px(388.), px(520.)), |w, cx| {
            let v = cx.new(|cx| {
                let mut chats = preview::conversations();
                let mut rows = page(1..=2);
                for (msg, name) in rows.messages.iter_mut().zip(["jo", "sam"]) {
                    msg.meta.text = true;
                    msg.meta.bot = true;
                    msg.body = format!("? long-private-project-name#123456 review requested from {name} by kai: Cache files\nhttps://github.com/team/long-private-project-name/pull/123456");
                }
                chats[0].messages = rows.messages;
                let mut s = Inbox::new(chats, w, cx);
                s.sidebar_collapsed = true;
                s.username = Some("Jo".into());
                s.settings.update_channel("api", |c| c.compact_bots = true);
                s
            });
            entity = Some(v.clone());
            Root::new(v, w, cx)
        });
        cx.update_window(handle.into(), |_, w, cx| {
            gpui_kit::component::Theme::update(cx, |theme| theme.font_size = px(12.8));
            w.render_frame(cx);
            assert!(w.find("bot-rollup").label().unwrap().contains("@YOU"));
            assert!(
                w.find("bot-rollup").bounds().right() <= w.find("bot-personal").bounds().left()
            );
            entity.as_ref().unwrap().update(cx, |s, _| {
                s.timeline.seek = Some(Goal::Through(1));
                s.timeline.highlight = Some(1);
            });
            for _ in 0..2 {
                w.click("bot-personal", cx);
                assert!(entity.as_ref().unwrap().read(cx).timeline.seek.is_none());
                assert!(
                    entity
                        .as_ref()
                        .unwrap()
                        .read(cx)
                        .timeline
                        .highlight
                        .is_none()
                );
                assert_eq!(entity.as_ref().unwrap().read(cx).timeline.cursor, Some(2));
                assert!(w.within(("message", 2usize)).find("cursor-rail").visible());
            }
            assert!(
                w.find("bot-personal").bounds().right() < w.find("show-bot-posts").bounds().left()
            );
            let row = w.within(("message", 2usize));
            assert!(row.find("review-you").visible());
            let number = row.find("pr-number").bounds();
            let link = row.find("open-pull").bounds();
            assert!(
                number.right() <= link.right(),
                "{number:?} outside {link:?}"
            );
            assert!(link.right() < row.find("pr-title").bounds().left());
            assert!(w.within(("message", 1usize)).try_find("pr-title").is_none());
        })
        .unwrap();
        cx.simulate_window_resize(handle.into(), size(px(282.), px(520.)));
        cx.update_window(handle.into(), |_, w, cx| {
            w.render_frame(cx);
            assert!(
                w.find("bot-personal").bounds().right() < w.find("show-bot-posts").bounds().left()
            );
            entity.unwrap().update(cx, |s, cx| s.toggle_people_only(cx));
            w.render_frame(cx);
            assert!(w.find(("message", 1usize)).visible());
            assert!(w.try_find(("message", 2usize)).is_none());
            w.click("bot-personal", cx);
            assert!(
                w.within(("message", 1usize))
                    .find("reaction-target")
                    .visible()
            );
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn pr_list_keeps_latest_events_and_reaches_the_originals(cx: &mut TestAppContext) {
        fn posts(end: u32) -> ThreadPage {
            let mut rows = page(1..=end);
            for (msg, text) in rows.messages.iter_mut().zip([
                "○ app#9 opened by jun: Draft\nhttps://github.com/team/app/pull/9",
                "○ build-and-release-private-service#12345 reopened by jun: Cache files\nhttps://github.com/team/build-and-release-private-service/pull/12345",
                "✓ app#9 merged by mo: Build: cache targets\nhttps://github.com/team/app/pull/9",
                "○ UX-12 opened: Update menu https://linear.app/demo/issue/UX-12/update-menu",
                "deployment started",
                "✓ build-and-release-private-service#12345 merged by jun: Faster cache https://github.com/team/build-and-release-private-service/pull/12345",
            ]) {
                msg.meta.bot = true;
                msg.meta.text = true;
                msg.body = text.into();
            }
            rows
        }
        cx.update(init);
        let mut entity = None;
        let handle = cx.open_window(size(px(1024.), px(700.)), |w, cx| {
            let v = cx.new(|cx| {
                let mut s = Inbox::new(preview::conversations(), w, cx);
                s.selected = Some("api".into());
                s.backend = Some(crate::backend::Backend("unused".into()));
                s.settings.mark_read = false;
                s.settings.update_channel("api", |c| c.compact_bots = true);
                s.chats[0].messages.clear();
                s.reset_history(cx);
                s.accept_history(posts(5), cx);
                s
            });
            entity = Some(v.clone());
            Root::new(v, w, cx)
        });
        let v = entity.unwrap();
        cx.update_window(handle.into(), |_, w, cx| {
            w.render_frame(cx);
            assert!(
                w.find("bot-rollup")
                    .label()
                    .unwrap()
                    .contains("1 merged · 1 reopened · 1 issue · 1 other")
            );
            assert_eq!(
                w.find("bot-summary").label(),
                Some("1 merged · 1 reopened · 1 issue · 1 other")
            );
            let summary = w.find("bot-summary").bounds();
            let last = w.find(("bot-outcome", 3usize)).bounds();
            assert_eq!(last.top(), summary.top());
            assert!(last.right() <= summary.right());
            w.click("toggle-details", cx);
            w.render_frame(cx);
            let narrow = w.find("bot-summary").bounds();
            assert!(narrow.size.width < summary.size.width);
            let first = w.find(("bot-outcome", 0usize)).bounds();
            assert_eq!(first.top(), narrow.top());
            assert!(first.size.width > px(0.) && first.right() <= narrow.right());
            assert!(w.find(("bot-outcome", 3usize)).bounds().top() >= narrow.bottom());
            assert_eq!(narrow.size.height, summary.size.height);
            w.click("toggle-details", cx);
            w.click("bot-rollup", cx);
            assert!(w.find("show-bot-posts").visible());
            assert!(w.try_find("message-reply").is_none());
            assert!(w.within(("message", 1usize)).try_find("pr-title").is_none());
            for column in ["open-pull", "pr-title"] {
                let mut left = |id: usize| w.within(("message", id)).find(column).bounds().left();
                assert_eq!(left(2), left(3), "{column}");
                assert_eq!(left(2), left(4), "{column}");
            }
            let long = w.within(("message", 2usize));
            let number = long.find("pr-number").bounds();
            let link = long.find("open-pull");
            assert!(
                link.label()
                    .unwrap()
                    .ends_with("build-and-release-private-service/pull/12345")
            );
            assert!(number.size.width >= px(30.));
            assert!(number.right() <= link.bounds().right());
            assert!(number.right() < long.find("pr-title").bounds().left());
            let row = w.within(("message", 3usize));
            assert!(row.find("pr-title").label().unwrap().contains("×2 updates"));
            assert!(
                row.find("pr-title")
                    .label()
                    .unwrap()
                    .contains("Build: cache targets")
            );
            assert!(
                row.find("open-pull")
                    .label()
                    .unwrap()
                    .ends_with("/app/pull/9")
            );
            assert!(
                w.within(("message", 5usize))
                    .find("pr-title")
                    .label()
                    .unwrap()
                    .contains("deployment started")
            );
            v.update(cx, |s, cx| {
                s.layout_bots(None);
                assert!(s.timeline.pr_rows.is_empty());
                s.layout_bots(Some(0));
                assert!(s.timeline.listing_prs(&s.chats[0], 1));
                s.timeline.cursor = Some(1);
                assert!(s.step_cursor(false, cx));
                assert_eq!(s.timeline.cursor, Some(2));
            });
            w.within(("message", 3usize)).click("pr-title", cx);
            assert_eq!(v.read(cx).timeline.cursor, Some(3));
            assert_eq!(v.read(cx).find_hit, Some(3));
            assert!(
                w.within(("message", 3usize))
                    .find("reaction-target")
                    .visible()
            );
            w.within(("message", 1usize)).click("collapse-bot", cx);
            v.update(cx, |s, cx| {
                s.timeline.cursor = Some(1);
                assert!(s.cursor_action("space", w, cx));
            });
            w.render_frame(cx);
            assert!(w.find("show-bot-posts").visible());
            v.update(cx, |s, cx| {
                s.timeline.cursor = Some(2);
                s.accept_history(posts(6), cx);
            });
            w.render_frame(cx);
            assert!(w.try_find(("message", 2usize)).is_none());
            assert!(
                w.within(("message", 6usize))
                    .find("pr-title")
                    .label()
                    .unwrap()
                    .contains("Faster cache")
            );
            v.update(cx, |s, cx| {
                assert_eq!(s.timeline.cursor, Some(3));
                assert!(s.step_cursor(true, cx));
                assert_eq!(s.timeline.cursor, Some(1));
                s.timeline.cursor = Some(6);
                assert!(s.cursor_action("enter", w, cx));
                assert_eq!(s.timeline.cursor, Some(6));
                assert_eq!(s.find_hit, Some(6));
            });
            w.render_frame(cx);
            w.within(("message", 1usize)).click("collapse-bot", cx);
            w.click("bot-rollup", cx);
            w.click("show-bot-posts", cx);
            assert!(w.try_find("bot-rollup").is_none());
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn bot_rollups_fit_both_counts_in_a_narrow_thread(cx: &mut TestAppContext) {
        cx.update(init);
        let handle = cx.open_window(size(px(896.), px(520.)), |w, cx| {
            let v = cx.new(|cx| {
                let mut chats = preview::conversations();
                let rows = &mut chats[0].messages;
                *rows = page(1..=55).messages;
                for m in rows.iter_mut() {
                    m.meta.text = true;
                    m.meta.bot = true;
                    m.author = "long_automation_account".into();
                    m.body = format!(
                        "○ app#{0} opened by june: A very long title with a link https://github.com/example/app/pull/{0}",
                        m.id % 35 + 1
                    );
                }
                rows[20].body = "? app#22 review requested from jo by june: Update files\nhttps://github.com/example/app/pull/22".into();
                let mut s = Inbox::new(chats, w, cx);
                s.username = Some("jo".into());
                s.settings.font_size = 22;
                s.settings.update_channel("api", |c| c.compact_bots = true);
                s
            });
            Root::new(v, w, cx)
        });
        cx.update_window(handle.into(), |_, w, cx| {
            w.render_frame(cx);
            w.click("toggle-details", cx);
            w.render_frame(cx);
            let row = w.find("bot-rollup").bounds();
            assert!(row.right() <= w.find("detail-pane").bounds().left());
            let updates = w.find("bot-updates");
            let prs = w.find("bot-prs");
            assert_eq!(updates.label(), Some("55 updates"));
            assert_eq!(prs.label(), Some("35 PRs"));
            assert!(updates.bounds().right() < prs.bounds().left());
            assert!(prs.bounds().right() <= row.right());
            w.click("bot-rollup", cx);
            let posts = w.find("show-bot-posts").bounds();
            assert!(w.find("bot-prs").bounds().right() <= posts.left());
            assert!(w.find("bot-personal").bounds().right() <= posts.left());
            let edge = w.find("detail-pane").bounds().left();
            assert!(posts.right() <= edge);
            let row = w.within(("message", 21usize));
            let link = row.find("open-pull").bounds();
            let title = row.find("pr-title").bounds();
            assert!(link.size.width < title.size.width / 2.);
            assert!(link.bottom() <= title.top());
            assert!(row.find("review-you").bounds().size.width < title.size.width / 2.);
            assert!(title.right() <= edge && link.right() <= edge);
            gpui_kit::component::Theme::update(cx, |theme| theme.font_size = px(12.8));
            w.render_frame(cx);
            assert!(
                w.find("bot-personal").bounds().right() <= w.find("show-bot-posts").bounds().left()
            );
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn bot_rollups_expand_without_targeting_the_first_post(cx: &mut TestAppContext) {
        cx.update(init);
        let mut entity = None;
        let handle = cx.open_window(size(px(940.), px(720.)), |w, cx| {
            let v = cx.new(|cx| {
                let mut s = Inbox::new(preview::conversations(), w, cx);
                s.selected = Some("api".into());
                s.backend = Some(crate::backend::Backend("unused".into()));
                s.settings.mark_read = false;
                s.settings.update_channel("api", |c| c.compact_bots = true);
                s.chats[0].messages.clear();
                s.reset_history(cx);
                let mut rows = page(1..=4);
                for msg in &mut rows.messages {
                    msg.meta.bot = true;
                    msg.meta.text = true;
                    msg.body = format!("https://github.com/acme/test/pull/{}", msg.id % 2 + 1);
                }
                s.accept_history(rows, cx);
                s
            });
            entity = Some(v.clone());
            Root::new(v, w, cx)
        });
        let v = entity.unwrap();
        cx.update_window(handle.into(), |_, w, cx| {
            w.render_frame(cx);
            let label = w.find("bot-rollup");
            assert!(label.label().unwrap().contains("4 updates · 2 PRs"));
            assert_eq!(w.find("bot-updates").label(), Some("4 updates"));
            assert_eq!(w.find("bot-prs").label(), Some("2 PRs"));
            assert!(w.find("bot-prs").bounds().right() <= label.bounds().right());
            assert!(w.try_find("message-reply").is_none());
            assert!(w.try_find(("message", 2usize)).is_none());
            v.update(cx, |s, cx| {
                s.timeline.cursor = Some(1);
                assert!(!s.cursor_action("r", w, cx));
                assert!(!s.cursor_action("s", w, cx));
            });
            w.click("bot-rollup", cx);
            for i in 1usize..=4 {
                assert!(
                    w.within(("message", i))
                        .find("message-reply")
                        .bounds()
                        .size
                        .width
                        > px(0.)
                );
            }
            w.within(("message", 3usize)).click("collapse-bot", cx);
            assert!(w.find("bot-rollup").visible());
            v.update(cx, |s, cx| {
                s.timeline.cursor = Some(1);
                assert!(s.cursor_action("space", w, cx));
            });
            w.render_frame(cx);
            assert!(w.try_find("bot-rollup").is_none());
            v.update(cx, |s, cx| {
                assert!(s.cursor_action("space", w, cx));
            });
            w.render_frame(cx);
            v.update(cx, |s, cx| s.jump_to_message("api", 3, cx));
            w.render_frame(cx);
            assert!(
                w.within(("message", 3usize))
                    .find("reaction-target")
                    .visible()
            );
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn rollups_respect_unread_day_sender_and_conversation_boundaries(cx: &mut TestAppContext) {
        cx.update(init);
        cx.open_window(size(px(940.), px(620.)), |w, cx| {
            let v = cx.new(|cx| {
                let mut s = Inbox::new(preview::conversations(), w, cx);
                s.settings.update_channel("api", |c| c.compact_bots = true);
                let chat = &mut s.chats[0];
                chat.read = 2;
                chat.latest = 12;
                chat.messages = page(1..=12).messages;
                for msg in &mut chat.messages {
                    msg.meta.text = true;
                    msg.meta.bot = true;
                    if msg.id > 4 {
                        msg.day = "Tomorrow".into();
                    }
                    if msg.id > 6 {
                        msg.author = "buildbot".into();
                    }
                }
                chat.messages[8]
                    .meta
                    .reactions
                    .push((":wave:".into(), vec!["eli".into()]));
                chat.messages[11].meta.reply_to = Some(10);
                s.layout_bots(Some(0));
                for id in [1, 3, 5, 7] {
                    assert!(s.collapsed_run(id));
                    assert!(s.timeline.hidden_bots.contains(&(id + 1)));
                }
                assert_eq!(s.timeline.bot_runs.len(), 8);
                s
            });
            Root::new(v, w, cx)
        });
    }

    #[gpui_kit::test]
    fn single_updates_use_list_columns_and_open_the_original(cx: &mut TestAppContext) {
        cx.update(init);
        let mut entity = None;
        let handle = cx.open_window(size(px(1180.), px(700.)), |w, cx| {
            let view = cx.new(|cx| {
                let mut rows = page(1..=4);
                let msgs = &mut rows.messages;
                for (msg, (author, body)) in msgs.iter_mut().zip([
                    (
                        "relay",
                        "✓ app#9 merged by jun: Fix the menu\nhttps://github.com/team/app/pull/9",
                    ),
                    (
                        "tracker",
                        "○ UX-9 opened: Track the fix https://linear.app/demo/issue/UX-9/menu",
                    ),
                    ("relay", "Unrecognized update"),
                    (
                        "jun",
                        "✓ app#9 merged by jun: Fix the menu\nhttps://github.com/team/app/pull/9",
                    ),
                ]) {
                    msg.meta.text = true;
                    msg.meta.bot = author != "jun";
                    msg.author = author.into();
                    msg.body = body.into();
                }
                let mut s = Inbox::new(preview::conversations(), w, cx);
                s.selected = Some("api".into());
                s.backend = Some(crate::backend::Backend("unused".into()));
                s.settings.mark_read = false;
                s.reset_history(cx);
                s.accept_history(rows, cx);
                s.find_hit = Some(4);
                s.settings.update_channel("api", |c| c.compact_bots = true);
                s
            });
            entity = Some(view.clone());
            Root::new(view, w, cx)
        });
        cx.update_window(handle.into(), |_, w, cx| {
            w.render_frame(cx);
            assert!(w.try_find("bot-rollup").is_none());
            let git = w.within(("message", 1usize));
            assert!(
                git.find("open-pull")
                    .label()
                    .unwrap()
                    .ends_with("/app/pull/9")
            );
            let title = git.find("pr-title");
            assert!(title.label().unwrap().contains("Fix the menu"));
            assert!(title.label().unwrap().contains("Posted by relay"));
            let left = title.bounds().left();
            let linear = w.within(("message", 2usize));
            assert_eq!(linear.find("pr-title").bounds().left(), left);
            assert!(
                linear
                    .find("open-pull")
                    .label()
                    .unwrap()
                    .ends_with("/issue/UX-9")
            );
            assert!(w.within(("message", 3usize)).find("bot-summary").visible());
            assert!(
                w.within(("message", 4usize))
                    .try_find("compact-post")
                    .is_none()
            );
            w.within(("message", 1usize)).right_click("pr-title", cx);
            assert!(w.find("emoji-picker").visible());
            w.press("escape", cx);
            w.within(("message", 1usize)).click("pr-title", cx);
            assert_eq!(entity.as_ref().unwrap().read(cx).find_hit, Some(4));
            assert!(w.find("collapse-bot").visible());
            w.click("collapse-bot", cx);
            assert!(w.within(("message", 1usize)).find("pr-title").visible());
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn compact_bots_keep_people_and_attention_visible(cx: &mut TestAppContext) {
        cx.update(init);
        let mut entity = None;
        let handle = cx.open_window(size(px(1150.), px(732.)), |w, cx| {
            let v = cx.new(|cx| {
                let mut chats = preview::conversations();
                chats[0].read = 0;
                let msgs = &mut chats[0].messages;
                msgs[0].meta.bot = true;
                msgs[2].meta.bot = true;
                msgs[2]
                    .meta
                    .reactions
                    .push((":wave:".into(), vec!["eli".into()]));
                msgs[3].meta.bot = true;
                msgs[3].meta.mentions.push(vec![1]);
                msgs[4].meta.bot = true;
                Inbox::new(chats, w, cx)
            });
            entity = Some(v.clone());
            Root::new(v, w, cx)
        });
        let v = entity.unwrap();
        cx.update_window(handle.into(), |_, w, cx| {
            w.render_frame(cx);
            let original = w.find(("message", 1usize)).bounds().size.height;
            w.press(
                if cfg!(target_os = "macos") {
                    "cmd-."
                } else {
                    "ctrl-."
                },
                cx,
            );
            w.click("detail-compact-bots", cx);
            w.render_frame(cx);
            assert!(w.find("unread").visible());
            assert!(w.find(("message", 1usize)).bounds().size.height < original);
            assert!(w.within(("message", 1usize)).find("compact-post").visible());
            for i in 2usize..=5 {
                assert!(w.within(("message", i)).try_find("compact-post").is_none());
            }
            w.click("compact-post", cx);
            w.render_frame(cx);
            assert!(w.find("collapse-bot").visible());
            w.click("collapse-bot", cx);
            v.update(cx, |s, cx| {
                s.timeline.cursor = Some(1);
                s.focus.focus(w, cx);
            });
            w.press("space", cx);
            w.render_frame(cx);
            assert!(w.find("collapse-bot").visible());
            w.press("space", cx);
            v.update(cx, |s, cx| s.jump_to_message("api", 1, cx));
            w.render_frame(cx);
            assert!(w.find("collapse-bot").visible());
            w.click("detail-compact-bots", cx);
            assert!(!v.read(cx).settings.channels.contains_key("api"));
        })
        .unwrap();
    }
    fn page(range: std::ops::RangeInclusive<u32>) -> ThreadPage {
        let first = *range.start();
        let messages: Vec<_> = range
            .map(|id| Message {
                id,
                author: "maya".into(),
                time: "09:30".into(),
                day: "Today".into(),
                timestamp: i64::from(id) * 1000,
                body: format!("Message {id}"),
                ..Default::default()
            })
            .collect();
        ThreadPage {
            newest: messages.last().unwrap().id,
            events: messages.len(),
            messages,
            next: (first > 1).then(|| first.to_be_bytes().to_vec()),
            offline: false,
        }
    }

    #[gpui_kit::test]
    fn restoring_a_folded_anchor_discards_its_expanded_offset(cx: &mut TestAppContext) {
        cx.update(init);
        cx.open_window(size(px(920.), px(620.)), |w, cx| {
            let v = cx.new(|cx| Inbox::new(preview::conversations(), w, cx));
            v.update(cx, |s, cx| {
                s.selected = Some("api".into());
                s.chats[0].messages.clear();
                s.reset_history(cx);
                s.settings.update_channel("api", |c| c.compact_bots = true);
                s.timeline.positions.insert(
                    "api".into(),
                    super::Position {
                        message: 2,
                        offset: 280.,
                    },
                );
                let mut data = page(1..=100);
                data.messages[1].meta.text = true;
                data.messages[1].meta.bot = true;
                s.accept_history(data, cx);
                let top = s.history.logical_scroll_top();
                assert_eq!(top.item_ix, 1);
                assert_eq!(top.offset_in_item, px(0.));

                let first = &mut s.chats[0].messages[0];
                first.meta.text = true;
                first.meta.bot = true;
                s.timeline.cursor = Some(2);
                s.layout_bots(Some(0));
                assert_eq!(s.history.logical_scroll_top().item_ix, 0);
                assert_eq!(s.timeline.cursor, Some(1));
            });
            Root::new(v, w, cx)
        });
    }

    #[gpui_kit::test]
    fn catch_up_reveals_a_filtered_post_after_a_control_event(cx: &mut TestAppContext) {
        cx.update(init);
        cx.open_window(size(px(940.), px(620.)), |w, cx| {
            let v = cx.new(|cx| Inbox::new(preview::conversations(), w, cx));
            v.update(cx, |s, cx| {
                s.selected = Some("api".into());
                s.chats[0].messages.clear();
                s.chats[0].read = 1;
                s.reset_history(cx);
                s.toggle_people_only(cx);
                s.timeline.positions.insert(
                    "api".into(),
                    super::Position {
                        message: 2,
                        offset: 0.,
                    },
                );
                s.timeline.highlight = Some(2);
                let mut rows = page(1..=5);
                rows.messages.remove(1);
                rows.messages[1].meta.text = true;
                rows.messages[1].meta.bot = true;
                s.accept_history(rows, cx);
                assert!(s.timeline.expanded_bots.contains(&3));
                assert!(s.find_hit.is_none());
                assert_eq!(s.chats[0].read, 1);
            });
            Root::new(v, w, cx)
        });
    }

    #[gpui_kit::test]
    fn older_unread_jump_reveals_the_first_post_after_the_boundary(cx: &mut TestAppContext) {
        cx.update(init);
        cx.open_window(size(px(940.), px(620.)), |w, cx| {
            let v = cx.new(|cx| Inbox::new(preview::conversations(), w, cx));
            v.update(cx, |s, cx| {
                s.selected = Some("api".into());
                s.chats[0].messages.clear();
                s.chats[0].read = 2;
                s.reset_history(cx);
                s.accept_history(page(5..=8), cx);
                s.toggle_people_only(cx);
                s.timeline.loading_older = true;
                s.timeline.seek = Some(Goal::Through(2));
                let mut older = page(1..=4);
                older.messages[2].meta.text = true;
                older.messages[2].meta.bot = true;
                s.accept_history(older, cx);
                assert_eq!(s.find_hit, Some(3));
                assert!(s.timeline.expanded_bots.contains(&3));
                assert_eq!(s.chats[0].read, 2);
            });
            Root::new(v, w, cx)
        });
    }

    #[gpui_kit::test]
    fn older_search_expands_compact_posts_beyond_the_excerpt(cx: &mut TestAppContext) {
        cx.update(init);
        cx.open_window(size(px(940.), px(620.)), |w, cx| {
            let v = cx.new(|cx| Inbox::new(preview::conversations(), w, cx));
            v.update(cx, |s, cx| {
                s.selected = Some("api".into());
                s.settings.update_channel("api", |c| c.compact_bots = true);
                s.chats[0].messages.clear();
                s.accept_history(page(5..=8), cx);
                s.panel = Some(super::Panel::Find { hits: vec![] });
                s.tool_input
                    .update(cx, |i, cx| i.set_value("needle", w, cx));
                s.timeline.loading_older = true;
                s.timeline.seek = Some(Goal::Find("needle".into()));
                let mut older = page(1..=4);
                older.messages[1].body = format!("{}needle", "long ".repeat(130));
                older.messages[1].meta.text = true;
                older.messages[1].meta.bot = true;
                s.accept_history(older, cx);
                assert_eq!(s.find_hit, Some(2));
                assert!(s.timeline.expanded_bots.contains(&2));
            });
            Root::new(v, w, cx)
        });
    }

    #[gpui_kit::test]
    fn cursor_reveals_messages_above_the_tail(cx: &mut TestAppContext) {
        cx.update(init);
        let window = cx.open_window(size(px(940.), px(620.)), |window, cx| {
            let view = cx.new(|cx| {
                let mut inbox = Inbox::new(preview::conversations(), window, cx);
                inbox.selected = Some("api".into());
                inbox.chats[0].messages.clear();
                inbox.reset_history(cx);
                inbox.accept_history(page(1..=100), cx);
                inbox
            });
            Root::new(view, window, cx)
        });
        cx.update_window(window.into(), |_, w, cx| {
            w.render_frame(cx);
            assert!(w.find(("message", 100usize)).visible());
            w.press("j", cx);
            w.render_frame(cx);
            assert!(w.find(("message", 1usize)).visible());
            assert!(w.find("cursor-rail").visible());
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn prepend_refresh_and_offline_preserve_the_reading_position(cx: &mut TestAppContext) {
        cx.update(init);
        let mut entity = None;
        let window = cx.open_window(size(px(940.), px(620.)), |window, cx| {
            let view = cx.new(|cx| {
                let mut inbox = Inbox::new(preview::conversations(), window, cx);
                inbox.selected = Some("api".into());
                inbox.status = Status::Loading;
                inbox.chats[0].messages.clear();
                inbox.chats[0].read = 1002;
                inbox.chats[0].latest = 2000;
                inbox.reset_history(cx);
                inbox.accept_history(page(1001..=2000), cx);
                inbox
            });
            entity = Some(view.clone());
            Root::new(view, window, cx)
        });
        let entity = entity.unwrap();
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            assert!(window.find(("message", 2000usize)).visible());
            assert!(window.try_find(("message", 1001usize)).is_none());
            entity.update(cx, |inbox, cx| {
                assert!(inbox.history.is_following_tail());
                inbox.history.scroll_to(ListOffset {
                    item_ix: 0,
                    offset_in_item: px(4.),
                });
                cx.notify();
            });
        })
        .unwrap();
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            assert!(window.find("unread").visible());
            let marker = window.find(("message", 1003usize)).bounds().top();
            entity.update(cx, |inbox, cx| {
                assert!(matches!(
                    inbox.history_query().goal,
                    Some(Goal::Through(1001))
                ));
                inbox.timeline.loading_older = true;
                inbox.accept_history(page(961..=1000), cx);
                assert_eq!(inbox.history.item_count(), 1040);
                cx.notify();
            });
            window.render_frame(cx);
            window.simulate_next_frame(cx);
            window.render_frame(cx);
            assert_eq!(window.find(("message", 1003usize)).bounds().top(), marker);
            entity.update(cx, |inbox, cx| {
                inbox.accept_history(page(961..=2001), cx);
                let next = inbox.timeline.next.clone();
                let mut partial = page(1963..=2002);
                assert!(inbox.refresh_missed_view(&partial));
                partial.offline = true;
                assert!(!inbox.refresh_missed_view(&partial));
                inbox.accept_history(partial, cx);
                assert_eq!(inbox.chats[0].messages.len(), 1041);
                assert_eq!(inbox.timeline.next, next);
                inbox.timeline.loading_older = true;
                inbox.accept_history(
                    ThreadPage {
                        newest: 0,
                        events: 0,
                        messages: vec![],
                        next: None,
                        offline: true,
                    },
                    cx,
                );
                assert_eq!(inbox.timeline.next, next);
                assert!(inbox.timeline.older_error);
                assert_eq!(inbox.chats[0].messages.len(), 1041);
                assert!(matches!(
                    inbox.status,
                    Status::Ready {
                        thread_offline: true
                    }
                ));
                cx.notify();
            });
            window.render_frame(cx);
            assert_eq!(window.find(("message", 1003usize)).bounds().top(), marker);
            entity.update(cx, |inbox, cx| {
                inbox.remember_position();
                let pos = inbox.timeline.positions["api"];
                assert!(pos.message <= 1001);
                let session = Session {
                    chat: inbox.selected.clone(),
                    position: Some(pos),
                };
                inbox.timeline = super::Timeline::restore(session);
                inbox.chats[0].messages.clear();
                inbox.reset_history(cx);
                let mut cached = page(1843..=2002);
                cached.offline = true;
                inbox.accept_history(cached, cx);
                inbox.remember_position();
                assert_eq!(inbox.timeline.positions["api"].message, pos.message);
                assert!(matches!(inbox.history_query().goal, Some(Goal::Through(id)) if id == pos.message));
                inbox.accept_history(page(900..=2002), cx);
                cx.notify();
            });
            window.render_frame(cx);
            assert_eq!(window.find(("message", 1003usize)).bounds().top(), marker);
            entity.update(cx, |inbox, cx| inbox.jump_latest(cx));
            window.render_frame(cx);
            assert!(window.find(("message", 2002usize)).visible());
            assert!(entity.read(cx).history_query().goal.is_none());
            entity.update(cx, |inbox, cx| {
                inbox.panel = Some(super::Panel::open(super::PanelKind::Find));
                assert!(inbox.history_query().goal.is_none());
                inbox.history.scroll_to(ListOffset {
                    item_ix: 5,
                    offset_in_item: px(0.),
                });
                assert!(matches!(
                    inbox.history_query().goal,
                    Some(Goal::Through(905))
                ));
                inbox.timeline.cursor = Some(905);
                inbox.accept_history(page(900..=2003), cx);
                assert_eq!(inbox.timeline.cursor, Some(905));
                inbox.jump_latest(cx);
                inbox.timeline.cursor = Some(905);
                inbox.accept_history(page(1965..=2004), cx);
                assert_eq!(inbox.timeline.cursor, None);
                cx.notify();
            });
        })
        .unwrap();
    }

    #[test]
    fn new_unread_messages_take_priority_over_the_opening_divider() {
        let timeline = super::Timeline {
            opening_read: Some(10),
            ..Default::default()
        };
        let mut chat = preview::conversations().remove(0);
        chat.read = 20;
        chat.latest = 20;
        assert_eq!(timeline.read_boundary(&chat), 10);
        chat.latest = 21;
        assert_eq!(timeline.read_boundary(&chat), 20);
    }

    #[test]
    fn groups_only_close_messages_from_the_same_author_and_day() {
        let first = Message {
            author: "sam".into(),
            day: "Monday".into(),
            ..Default::default()
        };
        let mut next = Message {
            author: "sam".into(),
            day: "Monday".into(),
            timestamp: 299999,
            ..Default::default()
        };
        assert!(next.grouped_with(&first));
        next.timestamp = 300000;
        assert!(!next.grouped_with(&first));
        next.timestamp = 1000;
        next.day = "Tuesday".into();
        assert!(!next.grouped_with(&first));
        next.day = first.day.clone();
        next.author = "lee".into();
        assert!(!next.grouped_with(&first));
    }

    #[gpui_kit::test]
    fn clicking_quote_jumps_to_and_highlights_original_message(cx: &mut TestAppContext) {
        cx.update(init);
        let mut entity = None;
        let window = cx.open_window(size(px(940.), px(620.)), |window, cx| {
            let view = cx.new(|cx| {
                let mut chats = preview::conversations();
                chats[0].messages[4].meta.reply_to = Some(1);
                chats[0].messages[4].meta.quote = Some("maya  original".into());
                let mut inbox = Inbox::new(chats, window, cx);
                inbox.selected = Some("api".into());
                inbox
            });
            entity = Some(view.clone());
            Root::new(view, window, cx)
        });
        let entity = entity.unwrap();
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            window.click("message-quote", cx);
            assert_eq!(entity.read(cx).find_hit, Some(1));
            // A deleted message inside the loaded ID range must not start an older fetch.
            entity.update(cx, |inbox, cx| {
                inbox.backend = Some(crate::backend::Backend("unused".into()));
                inbox.timeline.next = Some(vec![1]);
                inbox.chats[0].messages.retain(|m| m.id != 2);
                inbox.jump_to_message("api", 2, cx);
                assert!(!inbox.timeline.loading_older);
                assert!(inbox.timeline.highlight.is_none());
            });
        })
        .unwrap();
    }
}
