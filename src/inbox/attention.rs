//! Unread activity for this account. Done hides an item without marking the chat read.
use super::*;
use crate::{
    chat::{Goal, HistoryQuery, Message, Page, Request},
    worker::Pending,
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, VecDeque};

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
enum Reason {
    Reply,
    Mention,
    Feed,
}

#[derive(Serialize, Deserialize)]
struct Hit {
    reason: Reason,
    time: i64,
    #[serde(skip)]
    summary: String,
    #[serde(skip)]
    author: String,
}

impl Hit {
    fn from_message(
        msg: &Message,
        me: &str,
        uid: &[u8],
        quiet: bool,
        bots: &BTreeSet<String>,
    ) -> Option<Self> {
        let sender = super::history::username(&msg.author);
        if (!msg.meta.text && !msg.meta.attachment) || sender.eq_ignore_ascii_case(me) {
            return None;
        }
        let reason = if msg.meta.reply_uid.as_deref() == Some(uid) {
            Reason::Reply
        } else if msg.meta.mentions.iter().any(|id| id == uid) {
            Reason::Mention
        } else if quiet && !msg.meta.bot && !bots.contains(&sender.to_ascii_lowercase()) {
            Reason::Feed
        } else {
            return None;
        };
        Some(Self {
            reason,
            author: msg.author.clone(),
            time: msg.timestamp,
            summary: crate::actions::excerpt(&msg.author, &msg.body),
        })
    }
}

#[derive(Default, Serialize, Deserialize)]
struct Progress {
    #[serde(default)]
    read: u32,
    through: u32,
    target: u32,
    quiet: bool,
    pending: BTreeMap<u32, Hit>,
    dismissed: BTreeSet<u32>,
    #[serde(skip)]
    walk: Option<Scan>,
}

impl Progress {
    fn observe(&mut self, read: u32, latest: u32, quiet: bool) -> bool {
        let scanning = self.through < self.target;
        let changed = self.read != read || self.quiet != quiet;
        // A manual mark-unread or a feed change needs a fresh scan. Advancing
        // past the scan's start also invalidates its saved and in-flight pages.
        if read < self.read || read > self.through || quiet != self.quiet {
            self.walk = None;
            self.through = read;
        }
        if changed {
            self.read = read;
            self.quiet = quiet;
            self.pending
                .retain(|id, hit| *id > read && (quiet || hit.reason != Reason::Feed));
            self.dismissed.retain(|id| *id > read);
        }
        self.target = latest.max(self.through);
        changed || scanning != (self.through < self.target)
    }

    fn finish(&mut self, through: u32, hits: Vec<(u32, Hit)>) -> Option<u32> {
        let mut max_new = None;
        for (id, hit) in hits {
            if !self.dismissed.contains(&id) && self.pending.insert(id, hit).is_none() {
                max_new = Some(max_new.map_or(id, |m: u32| m.max(id)));
            }
        }
        self.through = through;
        max_new
    }

    fn reclassify(&mut self, bots: &BTreeSet<String>) {
        self.walk = None;
        self.through = self.read;
        // Sender names live in memory only. Rebuild restored unread feed hits
        // from the service with the new list.
        self.pending
            .retain(|_, h| h.reason != Reason::Feed || !h.author.is_empty());
        self.exclude_bots(bots);
    }

    fn exclude_bots(&mut self, bots: &BTreeSet<String>) -> bool {
        let before = self.pending.len();
        self.pending.retain(|_, hit| {
            hit.reason != Reason::Feed
                || !bots.contains(&super::history::username(&hit.author).to_ascii_lowercase())
        });
        self.pending.len() != before
    }

    fn done(&mut self, id: u32) {
        self.pending.remove(&id);
        self.dismissed.insert(id);
    }
}

#[derive(PartialEq, Debug)]
enum Step {
    More,
    Complete(u32),
    Failed,
}

struct Scan {
    pages: crate::backend::Pages,
    start: u32,
    end: u32,
    quiet: bool,
    hits: Vec<(u32, Hit)>,
}

impl Scan {
    fn new(id: String, start: u32, end: u32, quiet: bool) -> Self {
        let request = Request::Thread(
            id,
            HistoryQuery {
                next: None,
                count: 160,
                goal: Some(Goal::Through(start + 1)),
            },
        );
        Self {
            pages: crate::backend::Pages::new(request),
            start,
            end,
            quiet,
            hits: Vec::new(),
        }
    }

    async fn step(
        &mut self,
        backend: &Backend,
        me: &str,
        uid: &[u8],
        bots: &BTreeSet<String>,
    ) -> Step {
        let Ok((Page::Thread(page), finished)) = self.pages.next(backend, &mut None).await else {
            return Step::Failed;
        };
        if page.offline {
            return Step::Failed;
        }
        for msg in page.messages {
            if msg.id > self.start
                && msg.id <= self.end
                && let Some(hit) = Hit::from_message(&msg, me, uid, self.quiet, bots)
            {
                self.hits.push((msg.id, hit));
            }
        }
        if !finished {
            return Step::More;
        }
        // Preserve hits below a deleted head, without advancing past what we saw.
        if page.newest <= self.start {
            return Step::Failed;
        }
        Step::Complete(self.end.min(page.newest))
    }
}

#[derive(Default)]
pub(super) struct Attention {
    uid: Vec<u8>,
    index: BTreeMap<String, Progress>,
    queue: VecDeque<String>,
    active: Option<Pending>,
    summaries: Option<Pending>,
    dirty_summaries: BTreeSet<String>,
    failed: BTreeSet<String>,
    read_only: bool,
    save_failed: bool,
    pub selected: Option<(String, u32)>,
    scroll: UniformListScrollHandle,
}

impl Attention {
    pub(super) fn observe<'a>(
        &mut self,
        chats: impl IntoIterator<Item = &'a Conversation>,
        settings: &Settings,
    ) {
        if self.uid.is_empty() {
            return;
        }
        let mut changed = false;
        for chat in chats {
            if chat.muted {
                self.queue.retain(|id| id != &chat.id);
                self.failed.remove(&chat.id);
                continue;
            }
            if chat.read >= chat.latest && !self.index.contains_key(&chat.id) {
                continue;
            }
            let p = self.index.entry(chat.id.clone()).or_default();
            changed |= p.observe(chat.read, chat.latest, settings.quiet.contains(&chat.id));
            if p.through >= p.target {
                self.failed.remove(&chat.id);
            } else if !self.queue.contains(&chat.id) {
                self.queue.push_back(chat.id.clone());
            }
        }
        if changed {
            self.save();
        }
    }

    fn apply_page(&mut self, id: String, walk: Scan, result: Step) -> Option<u32> {
        self.active = None;
        let p = self.index.get_mut(&id).unwrap();
        if p.quiet != walk.quiet || p.through != walk.start {
            return None;
        }
        match result {
            Step::More => {
                p.walk = Some(walk);
                if !self.queue.contains(&id) {
                    self.queue.push_back(id);
                }
                None
            }
            Step::Complete(through) => {
                let max_new = p.finish(through, walk.hits);
                self.failed.remove(&id);
                if p.target > walk.end && !self.queue.contains(&id) {
                    self.queue.push_back(id);
                }
                self.save();
                max_new
            }
            Step::Failed => {
                self.failed.insert(id);
                None
            }
        }
    }

    pub(super) fn count_for(&self, id: &str) -> usize {
        self.index.get(id).map_or(0, |p| p.pending.len())
    }

    pub(super) fn close_summaries(&mut self) {
        self.summaries = None;
        self.dirty_summaries.clear();
    }

    fn file(&self) -> String {
        format!("attention-{}.json", hex::encode(&self.uid))
    }

    fn save(&mut self) {
        if !self.read_only && !self.uid.is_empty() && !cfg!(test) {
            self.save_failed = crate::settings::save_state(&self.file(), &self.index).is_err();
        }
    }

    pub(super) fn count(&self, chats: &[Conversation]) -> usize {
        chats
            .iter()
            .filter(|c| !c.muted)
            .filter_map(|c| self.index.get(&c.id))
            .map(|p| p.pending.len())
            .sum()
    }

    #[cfg(test)]
    pub(super) fn uid(&self) -> &[u8] {
        &self.uid
    }
}

impl Inbox {
    pub(super) fn preview_attention(&mut self) {
        for c in &self.chats {
            for msg in &c.messages {
                if let Some(hit) = Hit::from_message(
                    msg,
                    "you",
                    &[1],
                    self.settings.quiet.contains(&c.id),
                    &self.settings.bots,
                ) {
                    self.attention
                        .index
                        .entry(c.id.clone())
                        .or_default()
                        .pending
                        .insert(msg.id, hit);
                }
            }
        }
    }

    pub(super) fn attention_account(&mut self, uid: Vec<u8>, cx: &mut Context<Self>) {
        let changed = uid != self.attention.uid;
        if changed {
            let mut state = Attention {
                uid,
                ..Default::default()
            };
            if !state.uid.is_empty() && !cfg!(test) {
                match crate::settings::load_state(&state.file()) {
                    Ok(index) => state.index = index,
                    Err(_) => state.read_only = true,
                }
            }
            self.attention = state;
        }
        self.scan_attention(cx);
        if changed && self.panel_is(PanelKind::Attention) {
            self.load_summaries(cx);
        }
    }

    pub(super) fn scan_attention(&mut self, cx: &mut Context<Self>) {
        if self.inbox_offline || self.chats.is_empty() {
            return;
        }
        self.attention.observe(&self.chats, &self.settings);
        self.next_scan(cx);
    }

    // Process one page per chat, round-robin. The cursor stays in memory.
    pub(super) fn next_scan(&mut self, cx: &mut Context<Self>) {
        let state = &mut self.attention;
        if state.active.is_some() || self.inbox_offline {
            return;
        }
        while let Some(id) = state.queue.pop_front() {
            let p = state.index.get_mut(&id).unwrap();
            if p.through >= p.target || !self.chats.iter().any(|c| c.id == id && !c.muted) {
                continue;
            }
            let mut walk = p
                .walk
                .take()
                .unwrap_or_else(|| Scan::new(id.clone(), p.through, p.target, p.quiet));
            let uid = state.uid.clone();
            let me = self.username.clone().expect("identified account");
            let bots = self.settings.bots.clone();
            let backend = self.backend.clone().expect("live inbox");
            state.active = Some(Pending::start(
                cx,
                |tx| async move {
                    let result = walk.step(&backend, &me, &uid, &bots).await;
                    let _ = tx.try_send((walk, result));
                },
                |rx, cx| {
                    cx.spawn(async move |this, cx| {
                        if let Ok((walk, result)) = rx.recv().await {
                            let _ = this.update(cx, |inbox, cx| {
                                if !inbox.chat(&id).is_some_and(|c| !c.muted) {
                                    inbox.attention.active = None;
                                    inbox.attention.failed.remove(&id);
                                    inbox.next_scan(cx);
                                    cx.notify();
                                    return;
                                }
                                let refresh = inbox.panel_is(PanelKind::Attention)
                                    && !walk.hits.is_empty()
                                    && matches!(result, Step::Complete(_));
                                let max_new = inbox.attention.apply_page(id.clone(), walk, result);
                                if let Some(msg_id) = max_new
                                    && inbox.settings.notifications
                                    && inbox.settings.notify_needs_me_only
                                    && inbox.has_composer()
                                {
                                    inbox.notify_needs_me_hit(&id, msg_id, cx);
                                }
                                if refresh {
                                    inbox.refresh_summaries(&crate::chat::Change::Thread(id), cx);
                                }
                                inbox.next_scan(cx);
                                cx.notify();
                            });
                        }
                    })
                },
            ));
            break;
        }
    }

    fn apply_bots(&mut self, bots: std::collections::BTreeSet<String>, cx: &mut Context<Self>) {
        if self.settings.bots == bots {
            return;
        }
        let removed_bot = self.settings.bots.iter().any(|b| !bots.contains(b));
        self.settings.bots = bots;
        if removed_bot {
            // Avoid firing desktop notifications for historical bot posts when unmarking.
            for id in self.settings.quiet.clone() {
                self.advance_notify_baseline(&id);
            }
        }
        self.persist_settings(cx);
        // Discard a walk using the old account list. Reclassify unread feed posts.
        self.attention.active = None;
        for c in &self.chats {
            if let Some(p) = self.attention.index.get_mut(&c.id)
                && p.quiet
            {
                p.reclassify(&self.settings.bots);
            }
        }
        self.attention.save();
        self.scan_attention(cx);
    }

    pub(super) fn toggle_bot(
        &mut self,
        username: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let key = username.trim().trim_start_matches('@').to_ascii_lowercase();
        if key.is_empty()
            || self
                .username
                .as_deref()
                .is_some_and(|me| me.eq_ignore_ascii_case(&key))
        {
            return;
        }
        let mut bots = self.settings.bots.clone();
        let marking = !bots.remove(&key);
        if marking {
            bots.insert(key.clone());
        }
        self.apply_bots(bots, cx);
        if self.panel_is(PanelKind::Feeds) {
            // Apply only this menu action to the draft. Other edits still need Save.
            let mut draft = parse_bots(&self.tool_input.read(cx).value());
            let changed = if marking {
                draft.insert(key)
            } else {
                draft.remove(&key)
            };
            if changed {
                let value = draft.into_iter().collect::<Vec<_>>().join(", ");
                self.tool_input
                    .update(cx, |input, cx| input.set_value(value, window, cx));
            }
        }
    }

    pub(super) fn save_bots(&mut self, cx: &mut Context<Self>) {
        let bots = parse_bots(&self.tool_input.read(cx).value());
        self.apply_bots(bots, cx);
    }
}

fn parse_bots(raw: &str) -> BTreeSet<String> {
    raw.split(|c: char| c == ',' || c.is_whitespace())
        .map(|s| s.trim_start_matches('@').to_ascii_lowercase())
        .filter(|s| !s.is_empty())
        .collect()
}

impl Inbox {
    pub(super) fn load_summaries(&mut self, cx: &mut Context<Self>) {
        self.refresh_summaries(&crate::chat::Change::Resync, cx);
    }

    pub(super) fn refresh_summaries(
        &mut self,
        change: &crate::chat::Change,
        cx: &mut Context<Self>,
    ) {
        if !self.panel_is(PanelKind::Attention) || !self.has_composer() {
            return;
        }
        for c in &self.chats {
            if !c.muted
                && change.affects(&c.id)
                && let Some(p) = self.attention.index.get_mut(&c.id)
                && !p.pending.is_empty()
            {
                for hit in p.pending.values_mut() {
                    hit.summary.clear();
                }
                self.attention.dirty_summaries.insert(c.id.clone());
            }
        }
        self.fetch_summaries(cx);
        cx.notify();
    }

    fn fetch_summaries(&mut self, cx: &mut Context<Self>) {
        if self.attention.summaries.is_some() {
            return;
        }
        let Some(Backend(path)) = self.backend.clone() else {
            return;
        };
        let mut batches = Vec::new();
        for id in std::mem::take(&mut self.attention.dirty_summaries) {
            let ids = self.attention.index[&id]
                .pending
                .keys()
                .copied()
                .collect::<Vec<_>>();
            for chunk in ids.chunks(100) {
                batches.push((id.clone(), chunk.to_vec()));
            }
        }
        if batches.is_empty() {
            return;
        }
        self.attention.summaries = Some(Pending::start(
            cx,
            |tx| async move {
                for (id, ids) in batches {
                    if let Ok(rows) = crate::rpc::summaries(&path, &id, &ids).await
                        && tx.send((id, rows)).await.is_err()
                    {
                        break;
                    }
                }
            },
            |rx, cx| {
                cx.spawn(async move |this, cx| {
                    while let Ok((id, rows)) = rx.recv().await {
                        let _ = this.update(cx, |inbox, cx| {
                            if !inbox.attention.dirty_summaries.contains(&id)
                                && let Some(p) = inbox.attention.index.get_mut(&id)
                            {
                                let mut changed = false;
                                for row in rows {
                                    match row {
                                        crate::rpc::Summary::Text {
                                            id: key,
                                            author,
                                            excerpt,
                                        } => {
                                            if let Some(hit) = p.pending.get_mut(&key) {
                                                hit.summary = excerpt;
                                                hit.author = author;
                                            }
                                        }
                                        crate::rpc::Summary::Deleted(key) => {
                                            changed |= p.pending.remove(&key).is_some();
                                        }
                                    }
                                }
                                if p.exclude_bots(&inbox.settings.bots) || changed {
                                    inbox.attention.save();
                                }
                                cx.notify();
                            }
                        });
                    }
                    let _ = this.update(cx, |inbox, cx| {
                        inbox.attention.summaries = None;
                        inbox.fetch_summaries(cx);
                    });
                })
            },
        ));
    }

    pub(super) fn show_hit(
        &mut self,
        id: String,
        key: u32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(chat) = self.chat(&id) else {
            return;
        };
        let loaded = chat.messages.iter().position(|m| m.id == key);
        let same = self.selected.as_ref() == Some(&id);
        let needs_reload = matches!(self.status, Status::Failed(_))
            || (!matches!(self.status, Status::Preview) && !(same && loaded.is_some()));
        let already_switched = same && matches!(self.status, Status::Failed(_));
        if same && needs_reload {
            self.chats
                .iter_mut()
                .find(|c| c.id == id)
                .unwrap()
                .messages
                .clear();
        }
        self.timeline.positions.insert(
            id.clone(),
            crate::settings::Position {
                message: key,
                offset: 0.,
            },
        );
        self.select(id.clone(), window, cx);
        if !needs_reload {
            if let Some(i) = loaded {
                self.flash_hit(key, cx);
                self.preview_scroll.scroll_to_item(i);
                self.history.scroll_to(ListOffset {
                    item_ix: self.timeline.galleries.row(i),
                    offset_in_item: px(0.),
                });
            }
        } else {
            if same && !already_switched {
                self.switch_thread(cx);
            }
            self.timeline.highlight = Some(key);
        }
        cx.notify();
    }

    pub(super) fn attention_items(&self) -> Vec<(std::cmp::Reverse<i64>, String, u32, String)> {
        let mut items = Vec::new();
        for chat in &self.chats {
            if chat.muted {
                continue;
            }
            if let Some(p) = self.attention.index.get(&chat.id) {
                for (&key, hit) in &p.pending {
                    items.push((
                        std::cmp::Reverse(hit.time),
                        chat.id.clone(),
                        key,
                        chat.display_name(self.username.as_deref()),
                    ));
                }
            }
        }
        items.sort();
        items
    }

    fn attention_selected_index(
        &self,
        items: &[(std::cmp::Reverse<i64>, String, u32, String)],
    ) -> Option<usize> {
        if items.is_empty() {
            return None;
        }
        self.attention
            .selected
            .as_ref()
            .and_then(|(id, msg)| {
                items
                    .iter()
                    .position(|(_, cid, k, _)| cid == id && k == msg)
            })
            .or(Some(0))
    }

    pub(super) fn attention_key(
        &mut self,
        key: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let items = self.attention_items();
        let Some(current) = self.attention_selected_index(&items) else {
            return false;
        };
        let len = items.len();
        match key {
            "up" | "down" => {
                let next = if key == "up" {
                    (current + len - 1) % len
                } else {
                    (current + 1) % len
                };
                self.attention.selected = Some((items[next].1.clone(), items[next].2));
                self.attention
                    .scroll
                    .scroll_to_item(next, ScrollStrategy::Nearest);
                cx.notify();
                true
            }
            "enter" => {
                let (_, id, msg, _) = &items[current];
                self.show_hit(id.clone(), *msg, window, cx);
                true
            }
            "d" => {
                let next = items
                    .get(current + 1)
                    .or_else(|| current.checked_sub(1).and_then(|i| items.get(i)))
                    .map(|(_, cid, k, _)| (cid.clone(), *k));
                let (_, id, msg, _) = &items[current];
                if let Some(p) = self.attention.index.get_mut(id) {
                    p.done(*msg);
                    self.attention.save();
                    self.attention.selected = next;
                    cx.notify();
                }
                true
            }
            _ => false,
        }
    }

    pub(super) fn attention_panel(&self, cx: &Context<Self>) -> impl IntoElement {
        let state = &self.attention;
        let items = self.attention_items();
        let selected = self.attention_selected_index(&items);
        let muted = cx.theme().muted_foreground;
        let mut body = div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .p_4()
            .gap_2()
            .child(div().text_sm().text_color(muted).child(
                "Unread mentions, replies and messages from people in quiet feeds. ↑/↓ select, Enter opens, d marks done without marking read.",
            ));
        if state.read_only || state.save_failed {
            body = body.child(
                div()
                    .text_color(cx.theme().danger)
                    .child("Could not save Needs me. Changes are temporary."),
            );
        }
        let status = if matches!(self.status, Status::Preview) {
            Some("Sample activity")
        } else if self.chats.is_empty() {
            self.notice(None)
        } else if self.inbox_offline {
            Some("Offline · Showing saved activity")
        } else if state.uid.is_empty() {
            Some("Waiting for account details")
        } else if state.active.is_some() {
            Some("Checking unread messages…")
        } else if self
            .chats
            .iter()
            .any(|c| !c.muted && state.failed.contains(&c.id))
        {
            Some("Some chats could not be checked. Refresh to try again.")
        } else if items.is_empty() {
            Some("All caught up")
        } else {
            None
        };
        if let Some(text) = status {
            body = body.child(div().text_sm().text_color(muted).child(text));
        }
        let header = super::top_rail(cx)
            .child(
                self.titlebar_drag(
                    div()
                        .id("attention-header")
                        .h_full()
                        .flex()
                        .items_center()
                        .flex_1()
                        .min_w_0(),
                    cx,
                )
                .child(super::panel_label(
                    &format!("Needs me · {}", items.len()),
                    cx,
                )),
            )
            .child(self.close_button(cx));
        let shell = div().flex_1().min_w_0().flex().flex_col().child(header);
        if items.is_empty() {
            return shell.child(body);
        }
        shell.child(
            body.child(
                uniform_list(
                    "attention-list",
                    items.len(),
                    cx.processor(move |s, range: std::ops::Range<usize>, _, cx| {
                        let start = range.start;
                        items[range]
                            .iter()
                            .enumerate()
                            .filter_map(|(offset, (_, id, key, name))| {
                                let row_index = start + offset;
                                let hit = s.attention.index.get(id)?.pending.get(key)?;
                                let reason = match hit.reason {
                                    Reason::Mention => "Mention",
                                    Reason::Reply => "Reply to you",
                                    Reason::Feed => "Person in a quiet feed",
                                };
                                let id = id.clone();
                                let open = id.clone();
                                let key = *key;
                                let preview = if hit.summary.is_empty() {
                                    format!("Message #{key}")
                                } else {
                                    hit.summary.clone()
                                };
                                let time = if matches!(s.status, Status::Preview) {
                                    "Today".to_owned()
                                } else {
                                    jiff::Timestamp::from_millisecond(hit.time)
                                        .map(|t| {
                                            t.to_zoned_datetime(jiff::tz::TimeZone::system())
                                                .strftime("%b %d · %H:%M")
                                                .to_string()
                                        })
                                        .unwrap_or_default()
                                };
                                let is_selected = selected == Some(row_index);
                                Some(
                                    div()
                                        .id(("attention-item", row_index))
                                        .test_support()
                                        .aria_selected(is_selected)
                                        .h(px(96.))
                                        .px_2()
                                        .rounded(cx.theme().radius)
                                        .when(is_selected, |row| row.bg(cx.theme().accent))
                                        .flex()
                                        .items_center()
                                        .gap_2()
                                        .border_b_1()
                                        .border_color(cx.theme().border)
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .flex()
                                                .flex_col()
                                                .gap_1()
                                                .child(
                                                    div()
                                                        .text_xs()
                                                        .text_color(muted)
                                                        .truncate()
                                                        .child(format!("{reason} · {time}")),
                                                )
                                                .child(
                                                    div()
                                                        .truncate()
                                                        .font_weight(FontWeight::SEMIBOLD)
                                                        .child(name.clone()),
                                                )
                                                .child(div().truncate().child(preview)),
                                        )
                                        .child(
                                            Button::new(SharedString::from(format!(
                                                "open-{id}-{key}"
                                            )))
                                            .small()
                                            .label("View")
                                            .on_click(cx.listener(move |s, _, w, cx| {
                                                s.show_hit(open.clone(), key, w, cx)
                                            })),
                                        )
                                        .child(
                                            Button::new(SharedString::from(format!(
                                                "done-{id}-{key}"
                                            )))
                                            .ghost()
                                            .small()
                                            .label("Done")
                                            .on_click(cx.listener(move |s, _, w, cx| {
                                                if let Some(p) = s.attention.index.get_mut(&id) {
                                                    p.done(key);
                                                    s.attention.save();
                                                    s.focus.focus(w, cx);
                                                    cx.notify();
                                                }
                                            })),
                                        ),
                                )
                            })
                            .collect::<Vec<_>>()
                    }),
                )
                .track_scroll(&state.scroll)
                .flex_1()
                .min_h_0(),
            ),
        )
    }
}

#[cfg(test)]
mod tests;
