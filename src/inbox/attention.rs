//! Unread activity for this account. Done hides an item without marking the chat read.
use super::*;
mod catch_up;
use crate::{
    chat::{Goal, HistoryQuery, Message, Page, Request},
    worker::Pending,
};
use catch_up::Digest;
use gpui_kit::component::ElementExt;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, VecDeque};

pub(super) type AttentionItem = (std::cmp::Reverse<i64>, String, u32, String);

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
enum Reason {
    Reply,
    Mention,
    Review,
    Feed,
    Saved,
}

#[derive(Clone, Serialize, Deserialize)]
struct Hit {
    reason: Reason,
    time: i64,
    #[serde(skip)]
    summary: String,
    #[serde(skip)]
    author: String,
}

fn directed(msg: &Message, uid: &[u8]) -> Option<Reason> {
    if msg.meta.reply_uid.as_deref() == Some(uid) {
        Some(Reason::Reply)
    } else if msg.meta.mentions.iter().any(|id| id == uid) {
        Some(Reason::Mention)
    } else {
        None
    }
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
        let reason = directed(msg, uid).or_else(|| {
            if msg.meta.bot || bots.contains(&sender.to_ascii_lowercase()) {
                (msg.meta.text && history::review_for(msg, me)).then_some(Reason::Review)
            } else {
                quiet.then_some(Reason::Feed)
            }
        })?;
        Some(Self {
            reason,
            author: msg.author.clone(),
            time: msg.timestamp,
            summary: crate::actions::attention_preview(&msg.body),
        })
    }
}

#[derive(Default, Serialize, Deserialize)]
struct Progress {
    #[serde(default)]
    read: u32,
    through: u32,
    #[serde(default)]
    scanned_reviews: bool,
    target: u32,
    quiet: bool,
    pending: BTreeMap<u32, Hit>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    saved: BTreeMap<u32, Hit>,
    dismissed: BTreeSet<u32>,
    #[serde(skip)]
    walk: Option<Scan>,
    #[serde(skip)]
    digest: Option<Digest>,
    #[serde(skip)]
    restore: Option<Box<Scan>>,
    #[serde(skip)]
    revision: u64,
}

impl Progress {
    // Older indexes skipped review requests. Revisit only their unread
    // range, keeping saved and dismissed message IDs intact.
    fn restore_cursor(&mut self) {
        if !self.scanned_reviews {
            self.through = self.read;
        }
    }

    fn items(&self, saved: bool) -> &BTreeMap<u32, Hit> {
        if saved { &self.saved } else { &self.pending }
    }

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
            self.digest = None;
            self.restore = None;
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
        self.scanned_reviews = true;
        max_new
    }

    fn reclassify(&mut self, bots: &BTreeSet<String>, removed: &BTreeSet<String>) {
        self.walk = None;
        self.through = self.read;
        // Restored hits have no sender. A new bot can invalidate a feed
        // hit, but only removing a bot can invalidate a review request.
        self.pending.retain(|_, h| match h.reason {
            Reason::Feed => !h.author.is_empty(),
            Reason::Review if !removed.is_empty() => {
                !h.author.is_empty()
                    && !removed.contains(&history::username(&h.author).to_ascii_lowercase())
            }
            _ => true,
        });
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
    digest: Digest,
    summary_only: bool,
    revision: u64,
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
            digest: Digest::default(),
            summary_only: false,
            revision: 0,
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
            if msg.id <= self.start || msg.id > self.end {
                continue;
            }
            self.digest.add(&msg, me, uid, bots);
            if !self.summary_only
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
    pub(super) viewing_saved: bool,
    pub(super) selected: Option<AttentionItem>,
    other_selection: Option<AttentionItem>,
    visible_selection: std::rc::Rc<std::cell::Cell<Option<usize>>>,
    scroll: UniformListScrollHandle,
    pub(super) catch_selection: Option<String>,
    catch_scroll: UniformListScrollHandle,
    catch_index: usize,
    restore_from: usize,
    pub(super) catch_failed: BTreeSet<String>,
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
            if p.read != chat.read {
                self.catch_failed.remove(&chat.id);
            }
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

    // Keybase reports edits and deletions without identifying the affected
    // post. Discard excerpts even if the read and latest IDs stay the same.
    pub(super) fn invalidate_digests(&mut self, change: &crate::chat::Change) {
        for (id, p) in &mut self.index {
            if change.affects(id) {
                p.revision += 1;
                // Retain only the previous counts for a stable sort during refresh.
                if let Some(d) = &mut p.digest {
                    d.invalidate();
                }
                self.catch_failed.remove(id);
                p.restore = None;
            }
        }
    }

    fn next_walk(&mut self, chats: &[Conversation], catch_up: bool) -> Option<(String, Scan)> {
        // A live mention should wait at most one page behind Catch up.
        while let Some(id) = self.queue.pop_front() {
            let p = self.index.get_mut(&id).unwrap();
            if p.through >= p.target || !chats.iter().any(|c| c.id == id && !c.muted) {
                continue;
            }
            let walk = p.walk.take().unwrap_or_else(|| {
                let mut walk = Scan::new(id.clone(), p.through, p.target, p.quiet);
                walk.revision = p.revision;
                walk
            });
            return Some((id, walk));
        }
        if !catch_up || self.uid.is_empty() {
            return None;
        }
        // Give each unmuted chat one page per turn, even when a busy
        // conversation keeps invalidating its own excerpt.
        let i = (0..chats.len())
            .map(|offset| (self.restore_from + offset) % chats.len())
            .find(|&i| {
                let c = &chats[i];
                !c.muted
                    && c.read < c.latest
                    && !self.catch_failed.contains(&c.id)
                    && self.index.get(&c.id).is_some_and(|p| {
                        p.digest.as_ref().is_none_or(|d| d.stale)
                            && p.read < p.through
                            && p.through >= p.target
                    })
            })?;
        self.restore_from = i + 1;
        let id = &chats[i].id;
        let p = self.index.get_mut(id).unwrap();
        let walk = p.restore.take().map(|w| *w).unwrap_or_else(|| {
            let mut walk = Scan::new(id.clone(), p.read, p.through, p.quiet);
            walk.summary_only = true;
            walk.revision = p.revision;
            walk
        });
        Some((id.clone(), walk))
    }

    fn apply_page(&mut self, id: String, walk: Scan, result: Step) -> Option<u32> {
        self.active = None;
        let p = self.index.get_mut(&id).unwrap();
        let start = if walk.summary_only { p.read } else { p.through };
        let current = p.revision == walk.revision;
        if p.quiet != walk.quiet || start != walk.start || (walk.summary_only && !current) {
            return None;
        }
        match result {
            Step::More => {
                if walk.summary_only {
                    p.restore = Some(Box::new(walk));
                } else {
                    if !self.queue.contains(&id) {
                        self.queue.push_back(id);
                    }
                    p.walk = Some(walk);
                }
                None
            }
            Step::Complete(through) => {
                if walk.summary_only {
                    // A restored cursor has no in-memory excerpt. Filling it must
                    // never advance Needs me or trigger historical notifications.
                    if through == walk.end {
                        p.digest = Some(walk.digest);
                    } else {
                        self.catch_failed.insert(id);
                    }
                    return None;
                }
                if current {
                    if p.read == walk.start {
                        p.digest = Some(walk.digest);
                    } else if let Some(digest) = p.digest.as_mut().filter(|d| !d.stale) {
                        digest.append(walk.digest);
                    } else if let Some(restore) = &mut p.restore {
                        // A live page can finish while older summaries are paused.
                        restore.digest.append(walk.digest);
                    }
                }
                let max_new = p.finish(through, walk.hits);
                self.failed.remove(&id);
                if p.target > walk.end && !self.queue.contains(&id) {
                    self.queue.push_back(id);
                }
                self.save();
                max_new
            }
            Step::Failed => {
                if walk.summary_only {
                    self.catch_failed.insert(id);
                } else {
                    self.failed.insert(id);
                }
                None
            }
        }
    }

    pub(super) fn is_saved(&self, id: &str, key: u32) -> bool {
        self.index
            .get(id)
            .is_some_and(|p| p.saved.contains_key(&key))
    }

    pub(super) fn saved_count(&self, chats: &[Conversation]) -> usize {
        chats
            .iter()
            .filter_map(|c| self.index.get(&c.id))
            .map(|p| p.saved.len())
            .sum()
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
                viewing_saved: self.attention.viewing_saved,
                uid,
                ..Default::default()
            };
            if !state.uid.is_empty() && !cfg!(test) {
                match crate::settings::load_state(&state.file()) {
                    Ok(index) => {
                        state.index = index;
                        for p in state.index.values_mut() {
                            p.restore_cursor();
                        }
                    }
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
        let catch_up = self.panel_is(PanelKind::CatchUp);
        let state = &mut self.attention;
        if state.active.is_some() || self.inbox_offline {
            return;
        }
        if let Some((id, mut walk)) = state.next_walk(&self.chats, catch_up) {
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
        }
    }

    fn apply_bots(&mut self, bots: std::collections::BTreeSet<String>, cx: &mut Context<Self>) {
        if self.settings.bots == bots {
            return;
        }
        let removed = self.settings.bots.difference(&bots).cloned().collect();
        self.settings.bots = bots;
        self.persist_settings(cx);
        self.history.remeasure();
        // Discard a walk using the old account list. Reclassify unread reviews and feed posts.
        self.attention.active = None;
        for c in &self.chats {
            if let Some(p) = self.attention.index.get_mut(&c.id) {
                p.digest = None;
                p.restore = None;
                p.walk = None;
                if p.read < p.target {
                    // Suppress old hits while preserving unscanned alerts.
                    self.updates.advance_notify_through(&c.id, p.through);
                    p.reclassify(&self.settings.bots, &removed);
                }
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
            let saved = self.attention.viewing_saved;
            if (!c.muted || saved)
                && change.affects(&c.id)
                && let Some(p) = self.attention.index.get_mut(&c.id)
                && !p.items(saved).is_empty()
            {
                let items = if saved { &mut p.saved } else { &mut p.pending };
                for hit in items.values_mut() {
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
                .items(self.attention.viewing_saved)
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
                                            if let Some(hit) = p.saved.get_mut(&key) {
                                                hit.summary.clone_from(&excerpt);
                                                hit.author.clone_from(&author);
                                            }
                                            if let Some(hit) = p.pending.get_mut(&key) {
                                                hit.summary = excerpt;
                                                hit.author = author;
                                            }
                                        }
                                        crate::rpc::Summary::Deleted(key) => {
                                            changed |= p.pending.remove(&key).is_some();
                                            changed |= p.saved.remove(&key).is_some();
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
        self.record_visit(window, cx);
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
        self.timeline.cursor = None;
        self.select_destination(id.clone(), window, cx);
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

    pub(super) fn can_save_message(&self) -> bool {
        matches!(self.status, Status::Preview)
            || (!self.attention.uid.is_empty() && !matches!(self.status, Status::Loading))
    }

    pub(super) fn toggle_saved(&mut self, id: &str, key: u32, cx: &mut Context<Self>) {
        if self.attention.uid.is_empty() && !matches!(self.status, Status::Preview) {
            return;
        }
        let removing = self.attention.is_saved(id, key);
        if removing {
            self.attention.index.get_mut(id).unwrap().saved.remove(&key);
        } else {
            let hit = if self.panel_is(PanelKind::Attention) {
                let Some(hit) = self
                    .attention
                    .index
                    .get(id)
                    .and_then(|p| p.pending.get(&key))
                else {
                    return;
                };
                Hit {
                    reason: Reason::Saved,
                    ..hit.clone()
                }
            } else {
                let Some(msg) = self
                    .chat(id)
                    .and_then(|c| c.messages.iter().find(|m| m.id == key && m.can_react()))
                else {
                    return;
                };
                Hit {
                    reason: Reason::Saved,
                    time: msg.timestamp,
                    author: msg.author.clone(),
                    summary: crate::actions::attention_preview(&msg.body),
                }
            };
            self.attention
                .index
                .entry(id.into())
                .or_default()
                .saved
                .insert(key, hit);
        }
        self.attention.save();
        if !self.panel_is(PanelKind::Attention) {
            self.flash_action(
                if self.attention.read_only || self.attention.save_failed {
                    "TEMPORARY ONLY"
                } else if removing {
                    "REMOVED"
                } else {
                    "SAVED"
                },
                cx,
            );
        }
        cx.notify();
    }

    pub(super) fn show_attention(&mut self, saved: bool, w: &mut Window, cx: &mut Context<Self>) {
        if self.attention.viewing_saved != saved {
            let state = &mut self.attention;
            state.close_summaries();
            state.viewing_saved = saved;
            std::mem::swap(&mut state.selected, &mut state.other_selection);
            state.visible_selection.set(None);
            if self.panel_is(PanelKind::Attention) {
                self.resume_attention();
                self.focus.focus(w, cx);
                self.load_summaries(cx);
                cx.notify();
                return;
            }
        }
        self.show_panel(PanelKind::Attention, w, cx);
    }

    pub(super) fn attention_items(&self) -> Vec<AttentionItem> {
        let mut items = Vec::new();
        for chat in &self.chats {
            if chat.muted && !self.attention.viewing_saved {
                continue;
            }
            if let Some(p) = self.attention.index.get(&chat.id) {
                for (&key, hit) in p.items(self.attention.viewing_saved) {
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

    pub(super) fn resume_attention(&self) {
        if let Some(row) = self.attention_selected_index(&self.attention_items()) {
            self.attention
                .scroll
                .scroll_to_item(row, ScrollStrategy::Nearest);
        }
    }

    fn attention_selected_index(&self, items: &[AttentionItem]) -> Option<usize> {
        let (_, id, msg, _) = self.attention.selected.as_ref()?;
        items
            .iter()
            .position(|(_, cid, k, _)| cid == id && k == msg)
    }

    pub(super) fn attention_key(
        &mut self,
        key: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if key == "v" {
            self.show_attention(!self.attention.viewing_saved, window, cx);
            return true;
        }
        let items = self.attention_items();
        let Some(current) = self.attention_selected_index(&items) else {
            return false;
        };
        let len = items.len();
        match key {
            // Scrolling with the mouse can leave the keyboard selection offscreen.
            // Reveal it before acting, even when a new hit moved it out of view.
            "enter" | "d" | "s" if self.attention.visible_selection.get() != Some(current) => {
                self.attention
                    .scroll
                    .scroll_to_item(current, ScrollStrategy::Nearest);
                cx.notify();
                true
            }
            "up" | "down" | "j" | "k" => {
                let next = if matches!(key, "up" | "k") {
                    (current + len - 1) % len
                } else {
                    (current + 1) % len
                };
                self.attention.selected = Some(items[next].clone());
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
            "s" => {
                let (_, id, msg, _) = &items[current];
                self.toggle_saved(id, *msg, cx);
                true
            }
            "d" if !self.attention.viewing_saved => {
                let (_, id, msg, _) = &items[current];
                self.dismiss_attention(id, *msg, cx);
                true
            }
            _ => false,
        }
    }

    fn dismiss_attention(&mut self, id: &str, key: u32, cx: &mut Context<Self>) {
        if let Some(progress) = self.attention.index.get_mut(id) {
            progress.done(key);
            self.attention.save();
            cx.notify();
        }
    }

    fn attention_row(
        &self,
        item: &AttentionItem,
        row_index: usize,
        selected: bool,
        cx: &Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        let (_, id, key, name) = item;
        let key = *key;
        let name = name.as_str();
        let saved = self.attention.is_saved(id, key);
        let hit = self
            .attention
            .index
            .get(id)?
            .items(self.attention.viewing_saved)
            .get(&key)?;
        let theme = cx.theme();
        let (reason, detail, color) = match hit.reason {
            Reason::Saved => ("SAVED", "Saved for later", theme.info),
            Reason::Mention => ("MENTION", "Mention", theme.info),
            Reason::Reply => ("REPLY", "Reply to you", theme.green),
            Reason::Review => ("REVIEW", "Review requested from you", theme.warning),
            Reason::Feed => ("FEED", "Person in a quiet feed", theme.muted_foreground),
        };
        let time = jiff::Timestamp::from_millisecond(hit.time)
            .map(|t| {
                if matches!(self.status, Status::Preview) {
                    t.strftime("%H:%M").to_string()
                } else {
                    let zone = jiff::tz::TimeZone::system();
                    let local = t.to_zoned_datetime(zone.clone());
                    let today = jiff::Timestamp::now().to_zoned_datetime(zone).date();
                    if local.date() == today {
                        local.strftime("%H:%M").to_string()
                    } else {
                        local.strftime("%b %d · %H:%M").to_string()
                    }
                }
            })
            .unwrap_or_default();
        let (title, team) = match name.split_once(" #") {
            Some((team, channel)) => (format!("#{channel}"), Some(team.to_owned())),
            None => (name.to_owned(), None),
        };
        // Refresh keeps the author for bot filtering while the preview is unavailable.
        let show_author = !hit.summary.is_empty()
            && !hit.author.is_empty()
            && !name.eq_ignore_ascii_case(&hit.author);
        let preview = if hit.summary.is_empty() {
            format!("Message #{key}")
        } else {
            hit.summary.clone()
        };
        let hint = if show_author {
            format!("{detail} · {name} · {} · {time}", hit.author)
        } else {
            format!("{detail} · {name} · {time}")
        };
        let label = format!("{hint} · {preview}");
        let tooltip = if hit.summary.is_empty() {
            hint
        } else {
            preview.clone()
        };
        let open = item.clone();
        let mark = id.to_owned();
        let done = id.to_owned();
        let heading = div()
            .flex()
            .items_center()
            .gap_2()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .items_baseline()
                    .gap_1p5()
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(title),
                    )
                    .when_some(team, |row, team| {
                        row.child(
                            div()
                                .max_w(relative(0.40))
                                .truncate()
                                .text_xs()
                                .text_color(theme.muted_foreground)
                                .child(team),
                        )
                    }),
            )
            .child(metadata(cx).flex_shrink_0().child(time));
        let excerpt = div()
            .flex()
            .items_center()
            .gap_1p5()
            .when(show_author, |row| {
                row.child(
                    div()
                        .flex_shrink_0()
                        .max_w(relative(0.35))
                        .truncate()
                        .font_weight(FontWeight::MEDIUM)
                        .child(hit.author.clone()),
                )
            })
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_color(theme.muted_foreground)
                    .child(preview),
            );
        let content = div()
            .id(SharedString::from(format!("open-{id}-{key}")))
            .test_support()
            .role(Role::Button)
            .aria_selected(selected)
            .aria_label(label)
            .flex_1()
            .min_w_0()
            .h_full()
            .flex()
            .items_center()
            .gap_2()
            .cursor_pointer()
            .tooltip(move |window, cx| {
                component::tooltip::Tooltip::new(tooltip.clone())
                    .max_w(rems(28.))
                    .build(window, cx)
            })
            .on_click(cx.listener(move |s, _, w, cx| {
                s.attention.selected = Some(open.clone());
                s.show_hit(open.1.clone(), key, w, cx);
            }))
            .child(
                metadata(cx)
                    .w(rems(3.75))
                    .flex_shrink_0()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(Self::readable_accent(color, theme.is_dark()))
                    .child(reason),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(heading)
                    .child(excerpt),
            );
        let save = Button::new(SharedString::from(format!("save-{id}-{key}")))
            .small()
            .icon(if saved {
                IconName::StarFill
            } else {
                IconName::Star
            })
            .accessibility_label(if saved {
                "Remove from saved"
            } else {
                "Save for later"
            })
            .tooltip(if saved {
                "Remove from saved · S"
            } else {
                "Save for later · S"
            })
            .on_click(cx.listener(move |s, _, w, cx| {
                s.toggle_saved(&mark, key, cx);
                s.focus.focus(w, cx);
            }));
        let save = if saved {
            accent_segment(save, cx)
        } else {
            segment(save)
        };
        let dismiss = (!self.attention.viewing_saved).then(|| {
            segment(Button::new(SharedString::from(format!("done-{id}-{key}"))).small())
                .icon(IconName::Check)
                .accessibility_label("Done")
                .tooltip("Done · D · Dismiss without marking the chat read")
                .on_click(cx.listener(move |s, _, w, cx| {
                    s.dismiss_attention(&done, key, cx);
                    s.focus.focus(w, cx);
                }))
        });
        Some(
            div()
                .w_full()
                .h(rems(if self.settings.compact { 2.875 } else { 3.375 }))
                .flex()
                .items_center()
                .gap_2()
                .pl_3()
                .pr_2()
                .border_b_1()
                .border_color(theme.border)
                .when(selected, |row| {
                    let visible = self.attention.visible_selection.clone();
                    row.on_prepaint(move |bounds, window, _| {
                        // A sliver of a clipped row is not enough to identify it.
                        if window.content_mask().bounds.contains(&bounds.center()) {
                            visible.set(Some(row_index));
                        }
                    })
                    .bg(theme.list_active)
                    .child(
                        div()
                            .absolute()
                            .left_0()
                            .top_0p5()
                            .bottom_0p5()
                            .w(px(2.))
                            .bg(theme.primary),
                    )
                })
                .when(!selected, |row| row.hover(|s| s.bg(theme.list_hover)))
                .child(content)
                .child(control_strip(cx, std::iter::once(save).chain(dismiss))),
        )
    }

    pub(super) fn attention_panel(
        &mut self,
        window: &Window,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let items = self.attention_items();
        // Bind the highlighted row by identity before a newer item can arrive.
        let selected = self.attention_selected_index(&items).or_else(|| {
            // Reading a chat may remove several rows at once. Resume at the
            // next hit in sort order, or the previous one at the end.
            let row = self
                .attention
                .selected
                .as_ref()
                .map_or(0, |old| items.partition_point(|item| item < old))
                .min(items.len().checked_sub(1)?);
            self.attention.selected = Some(items[row].clone());
            self.attention
                .scroll
                .scroll_to_item(row, ScrollStrategy::Nearest);
            Some(row)
        });
        if items.is_empty() {
            self.attention.selected = None;
        }
        let state = &self.attention;
        let saved = state.viewing_saved;
        let muted = cx.theme().muted_foreground;
        let mut body = div().flex_1().min_h_0().flex().flex_col().when(
            !self.settings.keybind_bar && !items.is_empty() && self.focus.is_focused(window),
            |body| {
                body.child(metadata(cx).px_3().py_1().child(if saved {
                    "↑↓ Move   Enter Open   S Remove"
                } else {
                    "↑↓ Move   Enter Open   S Save   D Done"
                }))
            },
        );
        if state.read_only || state.save_failed {
            body = body.child(
                div()
                    .px_3()
                    .py_1()
                    .text_color(cx.theme().danger)
                    .child("Could not save activity. Changes are temporary."),
            );
        }
        let empty = if saved {
            "No saved messages. Use Save for later in message actions or press S in Needs me."
        } else {
            "All caught up"
        };
        let status = if matches!(self.status, Status::Preview) {
            items.is_empty().then_some(empty)
        } else if self.chats.is_empty() {
            self.notice(None)
        } else if self.inbox_offline {
            Some("Offline · Showing saved activity")
        } else if state.uid.is_empty() {
            Some("Waiting for account details")
        } else if saved {
            items.is_empty().then_some(empty)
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
            body = body.child(div().px_3().py_2().text_sm().text_color(muted).child(text));
        }
        let title = if saved { "Saved" } else { "Needs me" };
        let other = if saved {
            format!("Needs me · {}", state.count(&self.chats))
        } else {
            format!("Saved · {}", state.saved_count(&self.chats))
        };
        let header = self
            .panel_title(
                "attention-header",
                &format!("{title} · {}", items.len()),
                window,
                cx,
            )
            .child(
                Button::new("show-catch-up")
                    .xsmall()
                    .ghost()
                    .label("Catch up")
                    .tooltip("Summarize unread posts by conversation")
                    .on_click(cx.listener(|s, _, w, cx| s.show_panel(PanelKind::CatchUp, w, cx))),
            )
            .child(
                Button::new("switch-attention")
                    .xsmall()
                    .ghost()
                    .label(other)
                    .tooltip("Switch between Needs me and Saved · V")
                    .on_click(cx.listener(move |s, _, w, cx| s.show_attention(!saved, w, cx))),
            )
            .child(self.close_button(cx));
        let shell = div().flex_1().min_w_0().flex().flex_col().child(header);
        if items.is_empty() {
            return shell.child(body);
        }
        let context = selected.and_then(|i| {
            let (_, id, key, name) = &items[i];
            let hit = state.index.get(id)?.items(saved).get(key)?;
            let (sender, text) = if hit.summary.is_empty() {
                (name.clone(), format!("Message #{key} · Open for context"))
            } else {
                let sender = if hit.author.is_empty() || name.eq_ignore_ascii_case(&hit.author) {
                    name.clone()
                } else {
                    format!("{} · {name}", hit.author)
                };
                (sender, hit.summary.clone())
            };
            Some(
                div()
                    .id(SharedString::from(format!("attention-context-{id}-{key}")))
                    .test_support()
                    .border_t_1()
                    .border_color(cx.theme().border)
                    .px_3()
                    .py_2()
                    .h(rems(5.5))
                    .flex_shrink_0()
                    .max_h(relative(0.32))
                    .overflow_y_scroll()
                    .child(metadata(cx).truncate().child(sender))
                    .child(div().text_sm().child(text)),
            )
        });
        shell.child(
            body.child(
                uniform_list(
                    "attention-list",
                    items.len(),
                    cx.processor(move |s, range: std::ops::Range<usize>, _, cx| {
                        s.attention.visible_selection.set(None);
                        let start = range.start;
                        items[range]
                            .iter()
                            .enumerate()
                            .filter_map(|(offset, item)| {
                                s.attention_row(
                                    item,
                                    start + offset,
                                    selected == Some(start + offset),
                                    cx,
                                )
                            })
                            .collect::<Vec<_>>()
                    }),
                )
                .track_scroll(&state.scroll)
                .flex_1()
                .min_h_0(),
            )
            .children(context),
        )
    }
}

#[cfg(test)]
mod tests;
