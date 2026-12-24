//! A local to-do list. Read receipts and explicit dismissal have separate lifetimes.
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
}

impl Hit {
    fn from_message(
        msg: &Message,
        me: &str,
        uid: &[u8],
        quiet: bool,
        bots: &BTreeSet<String>,
    ) -> Option<Self> {
        if (!msg.meta.text && !msg.meta.attachment) || msg.author.eq_ignore_ascii_case(me) {
            return None;
        }
        let reason = if msg.meta.reply_uid.as_deref() == Some(uid) {
            Reason::Reply
        } else if msg.meta.mentions.iter().any(|id| id == uid) {
            Reason::Mention
        } else if quiet && !msg.meta.bot && !bots.contains(&msg.author.to_ascii_lowercase()) {
            Reason::Feed
        } else {
            return None;
        };
        Some(Self {
            reason,
            time: msg.timestamp,
            summary: crate::actions::excerpt(&msg.author, &msg.body),
        })
    }
}

#[derive(Default, Serialize, Deserialize)]
struct Progress {
    through: u32,
    target: u32,
    quiet: bool,
    pending: BTreeMap<u32, Hit>,
    dismissed: BTreeSet<u32>,
}

impl Progress {
    fn observe(&mut self, read: u32, latest: u32, quiet: bool) {
        // Capture the unread boundary before a dwell or another device moves it.
        if self.through == self.target {
            self.through = self.through.max(read);
        }
        if quiet != self.quiet {
            self.quiet = quiet;
            self.through = self.through.min(read);
            if !quiet {
                self.pending.retain(|_, hit| hit.reason != Reason::Feed);
            }
        }
        self.target = self.target.max(latest).max(self.through);
        self.dismissed.retain(|id| *id > read || *id > self.through);
    }

    fn finish(&mut self, through: u32, hits: Vec<(u32, Hit)>) {
        for (id, hit) in hits {
            if !self.dismissed.contains(&id) {
                self.pending.insert(id, hit);
            }
        }
        self.through = through;
    }

    fn done(&mut self, id: u32) {
        self.pending.remove(&id);
        self.dismissed.insert(id);
    }
}

struct Scan {
    id: String,
    start: u32,
    end: u32,
    quiet: bool,
    uid: Vec<u8>,
    me: String,
    bots: BTreeSet<String>,
}

impl Scan {
    async fn run(self, backend: Backend) -> Option<Vec<(u32, Hit)>> {
        let request = Request::Thread(
            self.id,
            HistoryQuery {
                next: None,
                count: 160,
                goal: Some(Goal::Through(self.start + 1)),
            },
        );
        let mut hits = Vec::new();
        let page = backend
            .request_pages(request, &mut None, |messages| {
                for msg in messages.drain(..) {
                    if msg.id > self.start
                        && msg.id <= self.end
                        && let Some(hit) =
                            Hit::from_message(&msg, &self.me, &self.uid, self.quiet, &self.bots)
                    {
                        hits.push((msg.id, hit));
                    }
                }
            })
            .await;
        match page {
            Ok(Page::Thread(p)) if !p.offline && p.newest >= self.end => Some(hits),
            _ => None,
        }
    }
}

#[derive(Default)]
pub(super) struct Attention {
    uid: Vec<u8>,
    index: BTreeMap<String, Progress>,
    before_login: HashMap<String, u32>,
    queue: VecDeque<String>,
    active: Option<Pending>,
    pub(super) summaries: Option<Pending>,
    failed: BTreeSet<String>,
    read_only: bool,
    save_failed: bool,
}

impl Attention {
    fn file(&self) -> String {
        format!("attention-{}.json", hex::encode(&self.uid))
    }

    fn save(&mut self) {
        if !self.read_only && !self.uid.is_empty() && !cfg!(test) {
            self.save_failed = crate::settings::save(&self.file(), &self.index).is_err();
        }
    }

    pub(super) fn count(&self, chats: &[Conversation]) -> usize {
        chats
            .iter()
            .filter_map(|c| self.index.get(&c.id))
            .map(|p| p.pending.len())
            .sum()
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
        if uid != self.attention.uid {
            let mut state = Attention {
                uid,
                before_login: std::mem::take(&mut self.attention.before_login),
                ..Default::default()
            };
            if !state.uid.is_empty() && !cfg!(test) {
                match crate::settings::load(&state.file()) {
                    Ok(index) => state.index = index,
                    Err(_) => state.read_only = true,
                }
            }
            self.attention = state;
            if self.panel == Some(Panel::Attention) {
                self.load_summaries(cx);
            }
        }
        self.scan_attention(cx);
    }

    pub(super) fn scan_attention(&mut self, cx: &mut Context<Self>) {
        if self.inbox_offline || self.chats.is_empty() {
            return;
        }
        let state = &mut self.attention;
        let mut changed = false;
        for c in &self.chats {
            // The first inbox can arrive before account identification.
            if state.uid.is_empty() {
                if c.read < c.latest {
                    state.before_login.entry(c.id.clone()).or_insert(c.read);
                }
                continue;
            }
            let read = state.before_login.remove(&c.id).unwrap_or(c.read);
            if read >= c.latest && !state.index.contains_key(&c.id) {
                continue;
            }
            let quiet = self.settings.quiet.contains(&c.id);
            let p = state.index.entry(c.id.clone()).or_insert_with(|| Progress {
                quiet,
                ..Default::default()
            });
            let before = (p.through, p.target, p.quiet, p.dismissed.len());
            p.observe(read, c.latest, quiet);
            changed |= before != (p.through, p.target, p.quiet, p.dismissed.len());
            if p.through < p.target && !state.queue.contains(&c.id) {
                state.queue.push_back(c.id.clone());
            }
        }
        if changed {
            state.save();
        }
        self.next_scan(cx);
    }

    // Only one background history walk at a time. A busy feed goes to the back
    // of the queue when its head advances during a scan.
    fn next_scan(&mut self, cx: &mut Context<Self>) {
        let state = &mut self.attention;
        if state.active.is_some() || self.inbox_offline {
            return;
        }
        while let Some(id) = state.queue.pop_front() {
            let p = &state.index[&id];
            if p.through >= p.target || !self.chats.iter().any(|c| c.id == id) {
                continue;
            }
            let (start, end, quiet) = (p.through, p.target, p.quiet);
            let walk = Scan {
                id: id.clone(),
                start,
                end,
                quiet,
                uid: state.uid.clone(),
                me: self.username.clone().expect("identified account"),
                bots: self.settings.bots.clone(),
            };
            let backend = self.backend.clone().expect("live inbox");
            state.active = Some(Pending::start(
                cx,
                |tx| async move {
                    let _ = tx.try_send(walk.run(backend).await);
                },
                |rx, cx| {
                    cx.spawn(async move |this, cx| {
                        if let Ok(result) = rx.recv().await {
                            let _ = this.update(cx, |inbox, cx| {
                                let state = &mut inbox.attention;
                                state.active = None;
                                let p = state.index.get_mut(&id).unwrap();
                                if p.quiet == quiet && p.through == start {
                                    if let Some(hits) = result {
                                        p.finish(end, hits);
                                        state.failed.remove(&id);
                                        state.save();
                                    } else {
                                        state.failed.insert(id);
                                    }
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

    pub(super) fn save_bots(&mut self, cx: &mut Context<Self>) {
        let bots = self
            .tool_input
            .read(cx)
            .value()
            .split(|c: char| c == ',' || c.is_whitespace())
            .map(|s| s.trim_start_matches('@').to_ascii_lowercase())
            .filter(|s| !s.is_empty())
            .collect();
        if self.settings.bots == bots {
            return;
        }
        self.settings.bots = bots;
        self.save_settings(cx);
        // Discard a walk using the old account list. Reclassify unread feed posts.
        self.attention.active = None;
        for c in &self.chats {
            if let Some(p) = self.attention.index.get_mut(&c.id)
                && p.quiet
            {
                p.through = p.through.min(c.read);
                p.pending
                    .retain(|id, hit| *id <= c.read || hit.reason != Reason::Feed);
            }
        }
        self.attention.save();
        self.scan_attention(cx);
    }
}

impl Inbox {
    pub(super) fn load_summaries(&mut self, cx: &mut Context<Self>) {
        let Some(Backend(path)) = self.backend.clone() else {
            return;
        };
        let mut batches = Vec::new();
        for c in &self.chats {
            if let Some(p) = self.attention.index.get_mut(&c.id) {
                let ids = p.pending.keys().copied().collect::<Vec<_>>();
                for chunk in ids.chunks(100) {
                    batches.push((c.id.clone(), chunk.to_vec()));
                }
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
                        && tx.send((id, ids, rows)).await.is_err()
                    {
                        break;
                    }
                }
            },
            |rx, cx| {
                cx.spawn(async move |this, cx| {
                    while let Ok((id, ids, rows)) = rx.recv().await {
                        let _ = this.update(cx, |inbox, cx| {
                            if let Some(p) = inbox.attention.index.get_mut(&id) {
                                for key in ids {
                                    if let Some(hit) = p.pending.get_mut(&key) {
                                        hit.summary.clear();
                                    }
                                }
                                for (key, text) in rows {
                                    if let Some(hit) = p.pending.get_mut(&key) {
                                        hit.summary = text;
                                    }
                                }
                                cx.notify();
                            }
                        });
                    }
                })
            },
        ));
    }

    fn show_hit(&mut self, id: String, key: u32, window: &mut Window, cx: &mut Context<Self>) {
        let Some(chat) = self.chats.iter().find(|c| c.id == id) else {
            return;
        };
        let loaded = chat.messages.iter().position(|m| m.id == key);
        let same = self.selected.as_ref() == Some(&id);
        self.timeline.positions.insert(
            id.clone(),
            crate::settings::Position {
                message: key,
                offset: 0.,
            },
        );
        self.select(id.clone(), window, cx);
        if matches!(self.status, Status::Preview) || same && loaded.is_some() {
            if let Some(i) = loaded {
                self.find_hit = Some(key);
                self.preview_scroll.scroll_to_item(i);
                self.history.scroll_to(ListOffset {
                    item_ix: self.timeline.galleries.row(i),
                    offset_in_item: px(0.),
                });
            }
        } else {
            if same {
                self.chats
                    .iter_mut()
                    .find(|c| c.id == id)
                    .unwrap()
                    .messages
                    .clear();
                self.switch_thread(cx);
            }
            self.timeline.highlight = Some(key);
        }
        cx.notify();
    }

    pub(super) fn attention_panel(&self, cx: &Context<Self>) -> impl IntoElement {
        let state = &self.attention;
        let mut items = Vec::new();
        for chat in &self.chats {
            if let Some(p) = state.index.get(&chat.id) {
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
        let muted = cx.theme().muted_foreground;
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
                    .child(
                        div()
                            .font_weight(FontWeight::BOLD)
                            .child(format!("Needs me · {}", items.len())),
                    )
                    .child(self.close_button(cx)),
            )
            .child(div().text_sm().text_color(muted).child(
                "Mentions, replies to you and people in quiet feeds. Done clears only this list.",
            ));
        if state.read_only || state.save_failed {
            panel = panel.child(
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
        } else if !state.failed.is_empty() {
            Some("Some chats could not be checked. Refresh to try again.")
        } else if items.is_empty() {
            Some("All caught up")
        } else {
            None
        };
        if let Some(text) = status {
            panel = panel.child(div().text_sm().text_color(muted).child(text));
        }
        if items.is_empty() {
            return panel;
        }
        panel.child(
            uniform_list(
                "attention-list",
                items.len(),
                cx.processor(move |s, range: std::ops::Range<usize>, _, cx| {
                    items[range]
                        .iter()
                        .filter_map(|(_, id, key, name)| {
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
                            Some(
                                div()
                                    .h(px(96.))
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
                                        Button::new(SharedString::from(format!("open-{id}-{key}")))
                                            .small()
                                            .label("View")
                                            .on_click(cx.listener(move |s, _, w, cx| {
                                                s.show_hit(open.clone(), key, w, cx)
                                            })),
                                    )
                                    .child(
                                        Button::new(SharedString::from(format!("done-{id}-{key}")))
                                            .ghost()
                                            .small()
                                            .label("Done")
                                            .on_click(cx.listener(move |s, _, _, cx| {
                                                if let Some(p) = s.attention.index.get_mut(&id) {
                                                    p.done(key);
                                                    s.attention.save();
                                                    cx.notify();
                                                }
                                            })),
                                    ),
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
mod tests;
