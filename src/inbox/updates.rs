use super::{Inbox, Status};
use crate::{
    backend::Backend,
    chat::{Change, Page, Request},
    timing::Sample,
    worker::Pending,
};
use gpui_kit::{AppContext, Context, Task};
use std::{
    collections::{BTreeSet, HashMap},
    time::Duration,
};

/// One active load and at most one trailing load, even during a burst.
#[derive(Default)]
struct Load {
    active: Option<Pending>,
    dirty: bool,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum LinkTone {
    Online,
    Syncing,
    Offline,
    Error,
    Preview,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) struct ConnectionState {
    pub label: &'static str,
    pub detail: &'static str,
    pub tone: LinkTone,
}

#[derive(Default)]
pub(super) struct Updates {
    // Only the selected conversation owns live messages. Keep a few previous
    // tails in memory while subscribed, and discard them on change hints.
    recent: std::collections::VecDeque<(String, u32, Vec<crate::chat::Message>)>,
    listener: Option<Pending>,
    listener_error: Option<&'static str>,
    account: Option<Pending>,
    registered: bool,
    received_inbox: bool,
    received_ranking: bool,
    list: Load,
    thread: Load,
    list_error: Option<&'static str>,
    notify_pending: BTreeSet<String>,
    notify_since: HashMap<String, u32>,
    notify_timer: Option<Task<()>>,
    #[cfg(test)]
    pub(super) last_notification: Option<String>,
}

impl Updates {
    pub(super) fn advance_notify_through(&mut self, chat_id: &str, through: u32) {
        let seen = self.notify_since.entry(chat_id.to_owned()).or_default();
        *seen = (*seen).max(through);
    }
}

impl Inbox {
    pub(super) fn identify(&mut self, cx: &mut Context<Self>) {
        let Some(Backend(path)) = self.backend.clone() else {
            return;
        };
        self.updates.received_ranking = false;
        self.updates.account = Some(Pending::start(
            cx,
            |tx| async move {
                let _ = tx.try_send(crate::rpc::account(&path).await);
            },
            |rx, cx| {
                cx.spawn(async move |this, cx| {
                    if let Ok(result) = rx.recv().await {
                        let _ = this.update(cx, |inbox, cx| {
                            inbox.updates.account = None;
                            match result {
                                Ok(account) => {
                                    // A live reaction update can overtake the bootstrap reply.
                                    if !inbox.updates.received_ranking {
                                        inbox.frequent_reactions = account.frequent;
                                    }
                                    inbox.set_username(Some(account.username));
                                    inbox.attention_account(account.uid, cx);
                                    cx.notify();
                                }
                                Err(crate::rpc::SIGNED_OUT) => {
                                    inbox.frequent_reactions.clear();
                                    inbox.set_username(None);
                                    inbox.attention_account(Vec::new(), cx);
                                    cx.notify();
                                }
                                // Keep existing identity on a transient refresh failure.
                                Err(_) => {}
                            }
                        });
                    }
                })
            },
        ));
    }

    // The account and inbox requests can finish in either order.
    fn set_username(&mut self, name: Option<String>) {
        if self.username != name {
            self.detail.reset_members();
            self.updates.recent.clear();
            if self.username.is_some() {
                self.navigation = Default::default();
                self.picker = None;
                self.emojis.reset_catalog();
            }
            self.username = name;
            self.reconcile_outgoing();
            self.sort_chats();
        }
    }

    fn on_change(&mut self, change: Change, cx: &mut Context<Self>) {
        self.updates.registered = true;
        self.updates.recent.retain(|(id, _, _)| !change.affects(id));
        let selected = self.selected.as_ref().is_some_and(|id| change.affects(id));
        if self.reads.observe(&change) {
            // Start the next snapshot after the echo or reconnect.
            self.updates.list = Load::default();
        }
        match change {
            Change::Reactions(_, frequent) => {
                self.updates.received_ranking = true;
                self.frequent_reactions = frequent;
            }
            Change::Posted(_) => {}
            _ => {
                self.attention.invalidate_digests(&change);
                if self.panel_is(super::PanelKind::CatchUp) {
                    cx.notify();
                }
                self.refresh_summaries(&change, cx);
            }
        }
        self.reload(selected, cx);
    }

    pub(super) fn connect(&mut self, cx: &mut Context<Self>) {
        // Start the first read after subscription so no change can fall between them.
        self.reads.failed.clear();
        self.detail.reset_members();
        self.picker = None;
        self.emojis.reset_catalog();
        self.identify(cx);
        self.timeline.loading_older = false;
        self.timeline.seek = None;
        self.updates.recent.clear();
        self.updates.list = Load::default();
        self.updates.thread = Load::default();
        if let Some(backend) = self.backend.clone()
            && self.updates.listener.is_none()
        {
            self.updates.listener_error = None;
            let (done_tx, done_rx) = async_channel::bounded(1);
            self.updates.listener = Some(Pending::start(
                cx,
                |events| async move {
                    let result = backend.listen(events).await;
                    let _ = done_tx.try_send(result);
                },
                |events, cx| {
                    cx.spawn(async move |this, cx| {
                        while let Ok(change) = events.recv().await {
                            let _ = this.update(cx, |inbox, cx| {
                                inbox.on_change(change, cx);
                            });
                        }
                        let error = done_rx.recv().await.ok().and_then(Result::err);
                        let _ = this.update(cx, |inbox, cx| {
                            inbox.updates.listener = None;
                            inbox.updates.listener_error = error;
                            if !inbox.updates.registered {
                                // Reads also work when the service rejects notifications.
                                inbox.reload(true, cx);
                            }
                            inbox.updates.registered = false;
                            inbox.updates.recent.clear();
                            cx.notify();
                        });
                    })
                },
            ));
            return;
        }
        self.reload(true, cx);
    }

    pub(super) fn connection_state(&self) -> ConnectionState {
        if matches!(self.status, Status::Preview) {
            return ConnectionState {
                label: "PREVIEW",
                detail: "Offline preview · Sample chats",
                tone: LinkTone::Preview,
            };
        }
        if matches!(self.status, Status::Starting) {
            return ConnectionState {
                label: "STARTING",
                detail: "Starting service…",
                tone: LinkTone::Syncing,
            };
        }
        if self.backend.is_none() {
            return ConnectionState {
                label: "DISCONNECTED",
                detail: "Service unavailable",
                tone: LinkTone::Error,
            };
        }
        if self.updates.listener.is_none() {
            let detail = if self.updates.listener_error == Some(crate::rpc::SERVICE_STOPPED) {
                crate::rpc::SERVICE_STOPPED
            } else {
                "Updates stopped"
            };
            return ConnectionState {
                label: "DISCONNECTED",
                detail,
                tone: LinkTone::Error,
            };
        }
        if !self.updates.registered {
            return ConnectionState {
                label: "SYNCING",
                detail: "Connecting…",
                tone: LinkTone::Syncing,
            };
        }
        if self.updates.list_error.is_some() {
            return ConnectionState {
                label: "DEGRADED",
                detail: "Inbox refresh failed",
                tone: LinkTone::Error,
            };
        }
        if let Status::Failed(detail) = self.status {
            return ConnectionState {
                label: "DEGRADED",
                detail,
                tone: LinkTone::Error,
            };
        }
        if self.inbox_offline {
            return ConnectionState {
                label: "OFFLINE",
                detail: "Cached inbox",
                tone: LinkTone::Offline,
            };
        }
        if matches!(
            self.status,
            Status::Ready {
                thread_offline: true
            }
        ) {
            return ConnectionState {
                label: "OFFLINE",
                detail: "Cached thread",
                tone: LinkTone::Offline,
            };
        }
        if self
            .selected
            .as_ref()
            .is_some_and(|id| self.reads.failed.contains_key(id))
        {
            return ConnectionState {
                label: "DEGRADED",
                detail: "Read sync failed",
                tone: LinkTone::Error,
            };
        }
        if matches!(self.status, Status::Loading) {
            return ConnectionState {
                label: "SYNCING",
                detail: "Loading messages…",
                tone: LinkTone::Syncing,
            };
        }
        ConnectionState {
            label: "ONLINE",
            detail: "Live updates",
            tone: LinkTone::Online,
        }
    }

    pub(super) fn connection_label(&self) -> &'static str {
        self.connection_state().detail
    }

    // A snapshot requested before newConversationLocal can omit the new DM
    // and clear the selection. Replace it with a fresh snapshot if needed.
    pub(super) fn insert_dm(&mut self, chat: crate::chat::Conversation, cx: &mut Context<Self>) {
        self.chats.push(chat);
        self.sort_chats();
        if std::mem::take(&mut self.updates.list).active.is_some() {
            self.load(false, cx);
        }
    }

    pub(super) fn reload(&mut self, thread: bool, cx: &mut Context<Self>) {
        self.load(false, cx);
        if thread && self.selected.is_some() {
            self.load(true, cx);
        }
    }

    pub(super) fn leave_chat(&mut self, id: &str) {
        let Some(chat) = self.chats.iter_mut().find(|chat| chat.id == id) else {
            return;
        };
        let mut messages = std::mem::take(&mut chat.messages);
        // Returning before the refresh finishes can reuse the same provisional
        // rows, but only if no change invalidated their entry in the meantime.
        if matches!(self.status, Status::Loading) {
            if let Some((_, _, rows)) = self
                .updates
                .recent
                .iter_mut()
                .find(|(key, latest, _)| key == id && *latest == chat.latest)
                && rows.is_empty()
            {
                *rows = messages;
            }
            return;
        }
        if !self.updates.registered
            || self.updates.thread.active.is_some()
            || !matches!(
                self.status,
                Status::Ready {
                    thread_offline: false
                }
            )
            || messages.is_empty()
            || self.timeline.newest < chat.latest
            || self.inbox_offline
        {
            return;
        }
        let tail = messages.split_off(messages.len().saturating_sub(crate::chat::PAGE_SIZE));
        self.updates
            .recent
            .push_front((id.to_owned(), chat.latest, tail));
        self.updates.recent.truncate(4);
    }

    pub(super) fn switch_thread(&mut self, cx: &mut Context<Self>) {
        self.updates.thread = Load::default();
        self.reset_history(cx);
        self.status = Status::Loading;
        if let Some(id) = self.selected.as_ref()
            && !self.timeline.positions.contains_key(id)
            && let Some((_, latest, rows)) =
                self.updates.recent.iter_mut().find(|(key, _, _)| key == id)
            && !self.inbox_offline
            && let Some(chat) = self
                .chats
                .iter_mut()
                .find(|c| &c.id == id && c.latest == *latest)
        {
            // Leave the key in the cache so change events can invalidate it.
            let rows = std::mem::take(rows);
            self.history.reset(rows.len());
            self.timeline.galleries.layout(&rows);
            chat.messages = rows;
        }
        self.load(true, cx);
    }

    pub(super) fn cancel_seek(&mut self, cx: &mut Context<Self>) {
        self.timeline.highlight = None;
        if self.timeline.seek.take().is_some() {
            self.timeline.loading_older = false;
            if std::mem::take(&mut self.updates.thread).dirty {
                self.load(true, cx)
            }
            cx.notify();
        }
    }

    pub(super) fn older(&mut self, cx: &mut Context<Self>) {
        if self.load_older(None, cx) {
            self.timeline.start_fill();
        }
    }

    pub(super) fn load_older(
        &mut self,
        goal: Option<crate::chat::Goal>,
        cx: &mut Context<Self>,
    ) -> bool {
        // An explicit jump or search takes priority over plain paging.
        // Drop only the in-flight page, keeping any queued refresh.
        if goal.is_some() && self.timeline.loading_older && self.timeline.seek.is_none() {
            self.updates.thread.active = None;
        }
        if self.timeline.next.is_some()
            && self.updates.thread.active.is_none()
            && self.selected.is_some()
        {
            self.timeline.loading_older = true;
            self.timeline.seek = goal;
            self.timeline.older_error = false;
            self.load(true, cx);
            cx.notify();
            true
        } else {
            false
        }
    }

    fn load(&mut self, thread: bool, cx: &mut Context<Self>) {
        let request = if thread {
            Request::Thread(
                self.selected.clone().expect("a selected chat"),
                self.history_query(),
            )
        } else {
            Request::Inbox
        };
        let slot = if thread {
            &mut self.updates.thread
        } else {
            &mut self.updates.list
        };
        if slot.active.is_some() {
            slot.dirty = true;
            return;
        }
        let sample = Sample::start(&request);
        let backend = self.backend.clone().expect("live load");
        slot.active = Some(Pending::start(
            cx,
            |tx| async move {
                let _ = tx.try_send(backend.request(request, sample).await);
            },
            |rx, cx| {
                cx.spawn(async move |this, cx| {
                    if let Ok((result, sample)) = rx.recv().await {
                        let _ = this.update(cx, |inbox, cx| {
                            inbox.samples.extend(sample);
                            let slot = if thread {
                                &mut inbox.updates.thread
                            } else {
                                &mut inbox.updates.list
                            };
                            let dirty = std::mem::take(slot).dirty;
                            let missed = matches!(&result, Ok(Page::Thread(page))
                                if inbox.refresh_missed_view(page));
                            if !missed {
                                inbox.apply(result, thread, cx);
                            }
                            if dirty || missed {
                                inbox.load(thread, cx);
                            }
                            cx.notify();
                        });
                    }
                })
            },
        ));
    }

    fn watching_tail(&self, chat_id: &str, cx: &Context<Self>) -> bool {
        cx.active_window()
            .is_some_and(|w| w.window_id() == self.window_id)
            && matches!(self.panel, None | Some(super::Panel::Find { .. }))
            && self.lightbox.is_none()
            && self.showing_thread(cx)
            && self.history.is_following_tail()
            && self.selected.as_deref() == Some(chat_id)
    }

    pub(super) fn clear_pending_notifications(&mut self) {
        self.updates.notify_pending.clear();
        self.updates.notify_timer = None;
    }

    pub(super) fn advance_notify_baseline(&mut self, chat_id: &str) {
        if let Some(latest) = self.chat(chat_id).map(|c| c.latest) {
            self.updates.advance_notify_through(chat_id, latest);
        }
    }

    pub(super) fn advance_all_notify_baselines(&mut self) {
        for chat in &self.chats {
            self.updates.advance_notify_through(&chat.id, chat.latest);
        }
    }

    fn schedule_notify_flush(&mut self, cx: &mut Context<Self>) {
        if !self.updates.notify_pending.is_empty() && self.updates.notify_timer.is_none() {
            let delay = cx.background_executor().timer(Duration::from_secs(2));
            self.updates.notify_timer = Some(cx.spawn(async move |this, cx| {
                delay.await;
                let _ = this.update(cx, |inbox, cx| {
                    inbox.updates.notify_timer = None;
                    inbox.flush_notifications(cx);
                });
            }));
        }
    }

    pub(super) fn notify_needs_me_hit(
        &mut self,
        chat_id: &str,
        msg_id: u32,
        cx: &mut Context<Self>,
    ) {
        let baseline = self.updates.notify_since.get(chat_id).copied().unwrap_or(0);
        if msg_id <= baseline {
            return;
        }
        self.updates.notify_since.insert(chat_id.to_owned(), msg_id);
        self.queue_notification(chat_id, cx);
    }

    pub(super) fn queue_notification(&mut self, chat_id: &str, cx: &mut Context<Self>) {
        let Some(chat) = self.chat(chat_id) else {
            return;
        };
        if chat.muted || self.watching_tail(chat_id, cx) {
            return;
        }
        self.updates.notify_pending.insert(chat_id.to_owned());
        self.schedule_notify_flush(cx);
    }

    fn flush_notifications(&mut self, cx: &mut Context<Self>) {
        let ids = std::mem::take(&mut self.updates.notify_pending);
        if ids.is_empty() || !self.settings.notifications {
            return;
        }
        let names: Vec<String> = ids
            .into_iter()
            .filter_map(|id| {
                let chat = self.chat(&id)?;
                if chat.muted
                    || self.watching_tail(&id, cx)
                    || chat.read >= chat.latest
                    || (self.settings.notify_needs_me_only && self.attention.count_for(&id) == 0)
                    || (!self.settings.notify_needs_me_only && !self.settings.signals_unread(chat))
                {
                    return None;
                }
                Some(chat.display_name(self.username.as_deref()))
            })
            .collect();
        if names.is_empty() {
            return;
        }
        let body = if names.len() == 1 {
            format!("New messages in {}", names[0])
        } else {
            format!("{} chats have new unread messages", names.len())
        };
        #[cfg(test)]
        {
            self.updates.last_notification = Some(body);
            let _ = cx;
            return;
        }
        #[allow(unreachable_code)]
        cx.background_spawn(async move {
            if notify_rust::Notification::new()
                .summary("Keycap")
                .body(&body)
                .show()
                .is_err()
            {
                eprintln!("Could not show desktop notification");
            }
        })
        .detach();
    }

    fn notify_unread(&mut self, chats: &[crate::chat::Conversation], cx: &mut Context<Self>) {
        if self.settings.notify_needs_me_only {
            return;
        }
        let current: HashMap<_, _> = self
            .chats
            .iter()
            .map(|c| (c.id.clone(), c.latest))
            .collect();
        let ids: Vec<String> = chats
            .iter()
            .filter(|c| {
                !self.watching_tail(&c.id, cx)
                    && self.settings.signals_unread(c)
                    && current
                        .get(&c.id)
                        .is_none_or(|previous| c.latest > *previous)
            })
            .map(|c| c.id.clone())
            .collect();
        for id in ids {
            self.updates.notify_pending.insert(id);
        }
        self.schedule_notify_flush(cx);
    }

    fn apply(&mut self, result: Result<Page, &'static str>, thread: bool, cx: &mut Context<Self>) {
        if thread {
            self.updates
                .recent
                .retain(|(id, _, _)| Some(id) != self.selected.as_ref());
        }
        // Replace provisional rows even for an empty offline page or error.
        if thread
            && matches!(self.status, Status::Loading)
            && (result.is_err() || matches!(&result, Ok(Page::Thread(p)) if p.offline))
            && let Some(chat) = self
                .chats
                .iter_mut()
                .find(|c| Some(&c.id) == self.selected.as_ref())
            && !chat.messages.is_empty()
        {
            chat.messages.clear();
            self.history.reset(0);
            self.timeline.galleries = Default::default();
            self.update_hits(cx);
            self.timeline.cursor = None;
        }
        match result {
            Ok(Page::Inbox(mut chats, offline)) => {
                if offline && chats.is_empty() {
                    self.inbox_offline = true;
                    if self.chats.is_empty() {
                        self.status = Status::Failed("Offline · Refresh to load the inbox");
                    }
                    return;
                }
                self.reads.reconcile(&mut chats, offline);
                let initial = !self.updates.received_inbox;
                self.updates.received_inbox = true;
                self.updates.list_error = None;
                if initial {
                    for chat in &chats {
                        self.updates
                            .notify_since
                            .insert(chat.id.clone(), chat.latest);
                    }
                } else {
                    // Advance notification baselines for muted chats so unmuting later
                    // does not fire stale Needs-me notifications for old messages.
                    for chat in &chats {
                        if chat.muted {
                            let entry = self
                                .updates
                                .notify_since
                                .entry(chat.id.clone())
                                .or_insert(0);
                            *entry = (*entry).max(chat.latest);
                        }
                    }
                    if !offline && self.settings.notifications && self.has_composer() {
                        self.notify_unread(&chats, cx);
                    }
                }
                if self.inbox_offline && !offline {
                    self.reads.failed.clear();
                }
                self.inbox_offline = offline;
                self.detail
                    .members_loaded
                    .retain(|id| chats.iter().any(|c| c.id == *id));
                // Preserve fetched team channel participants across inbox refreshes
                // (Keybase omits team participants in getInboxAndUnboxUILocal).
                let old_participants: HashMap<String, Vec<crate::chat::Participant>> = self
                    .chats
                    .iter_mut()
                    .filter(|c| !c.participants.is_empty())
                    .map(|c| (c.id.clone(), std::mem::take(&mut c.participants)))
                    .collect();
                for chat in &mut chats {
                    if chat.participants.is_empty()
                        && let Some(prev) = old_participants.get(&chat.id)
                    {
                        chat.participants = prev.clone();
                    }
                }
                if let Some(id) = &self.selected {
                    if let Some(new) = chats.iter_mut().find(|chat| chat.id == *id) {
                        let old = self.chats.iter_mut().find(|chat| chat.id == *id).unwrap();
                        if old.read != new.read {
                            self.history.remeasure();
                        }
                        new.messages = std::mem::take(&mut old.messages);
                    } else {
                        self.picker = None;
                        self.selected = None;
                        self.updates.thread = Load::default();
                        self.reset_history(cx);
                    }
                }
                self.updates.recent.retain(|(id, latest, _)| {
                    !offline && chats.iter().any(|c| &c.id == id && c.latest == *latest)
                });
                self.chats = chats;
                self.sort_chats();
                self.scan_attention(cx);
                if initial && self.panel_is(super::PanelKind::Attention) {
                    self.load_summaries(cx);
                }
                // A search started during startup stays local until the user opens a match.
                if initial
                    && self.search.read(cx).value().trim().is_empty()
                    && let Some(first) = self
                        .chats
                        .iter()
                        .find(|c| {
                            !self.settings.collapsed(c) && !self.settings.quiet.contains(&c.id)
                        })
                        .or_else(|| self.chats.first())
                {
                    let id = self
                        .timeline
                        .last
                        .take()
                        .filter(|id| self.chats.iter().any(|c| &c.id == id))
                        .unwrap_or_else(|| first.id.clone());
                    self.expand_if_collapsed(&id, cx);
                    self.open(id, cx);
                } else if self.selected.is_none() {
                    self.status = Status::Ready {
                        thread_offline: false,
                    };
                }
            }
            Ok(Page::Thread(page)) => self.accept_history(page, cx),
            Err(_) if thread && self.timeline.loading_older => {
                self.timeline.loading_older = false;
                self.timeline.older_error = true;
                self.timeline.seek = None;
                self.timeline.highlight = None;
            }
            Ok(Page::Sent(_)) => unreachable!("a read cannot send"),
            Err(error) if !thread && !self.chats.is_empty() => {
                self.updates.list_error = Some(error)
            }
            Err(error) => self.status = Status::Failed(error),
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        chat::Page,
        inbox::{Inbox, Status},
        init, preview,
    };
    use gpui_kit::{AppContext, TestAppContext, base::Root, px, size, test::TestWindowExt};

    #[gpui_kit::test]
    fn compact_fill_stops_after_three_extra_pages_and_older_rearms_it(cx: &mut TestAppContext) {
        use crate::chat::{Message, ThreadPage};
        let page = |first: u32, count: u32| ThreadPage {
            messages: (first..first + count)
                .map(|id| {
                    let mut msg = Message {
                        id,
                        author: "builder".into(),
                        body: "Update".into(),
                        ..Default::default()
                    };
                    msg.meta.bot = true;
                    msg.meta.text = true;
                    msg
                })
                .collect(),
            newest: first + count - 1,
            events: count as usize,
            next: Some(first.to_be_bytes().to_vec()),
            offline: false,
        };
        cx.update(init);
        let mut entity = None;
        let handle = cx.open_window(size(px(940.), px(620.)), |w, cx| {
            let v = cx.new(|cx| {
                let mut s = Inbox::new(preview::conversations(), w, cx);
                s.backend = Some(crate::backend::Backend("unused".into()));
                s.settings.mark_read = false;
                s.selected = Some("api".into());
                s.settings.update_channel("api", |c| c.compact_bots = true);
                s.chats[0].messages.clear();
                s.reset_history(cx);
                s.accept_history(page(401, 40), cx);
                s
            });
            entity = Some(v.clone());
            Root::new(v, w, cx)
        });
        let v = entity.unwrap();
        cx.update_window(handle.into(), |_, w, cx| {
            for first in [361, 321, 281, 241] {
                w.render_frame(cx);
                w.simulate_next_frame(cx);
                v.update(cx, |s, cx| {
                    if first == 241 {
                        assert!(!s.timeline.loading_older);
                        s.older(cx);
                    }
                    assert!(s.timeline.loading_older);
                    s.updates.thread = Default::default();
                    s.apply(Ok(Page::Thread(page(first, 40))), true, cx);
                    cx.notify();
                });
            }
            w.render_frame(cx);
            w.simulate_next_frame(cx);
            v.update(cx, |s, cx| {
                assert!(s.timeline.loading_older);
                s.updates.thread = Default::default();
                s.apply(Err("unavailable"), true, cx);
                assert!(s.timeline.older_error);
                assert_eq!(s.history_query().count, 200);
                s.older(cx);
                s.updates.thread = Default::default();
                s.apply(Err("unavailable"), true, cx);
                assert_eq!(s.history_query().count, 200);
            });
            // A live burst pushes the last scrollable rows off the tail.
            v.update(cx, |s, cx| {
                let mut mixed = page(241, 200);
                for m in &mut mixed.messages {
                    m.meta.bot = false;
                }
                s.apply(Ok(Page::Thread(mixed)), true, cx);
                cx.notify();
            });
            w.render_frame(cx);
            w.simulate_next_frame(cx);
            assert!(!v.read(cx).timeline.loading_older);
            for (first, count, fill) in [(281, 200, true), (282, 320, false)] {
                v.update(cx, |s, cx| {
                    s.apply(Ok(Page::Thread(page(first, count))), true, cx);
                    cx.notify();
                });
                w.render_frame(cx);
                w.simulate_next_frame(cx);
                v.update(cx, |s, cx| {
                    assert_eq!(s.timeline.loading_older, fill);
                    if fill {
                        s.updates.thread = Default::default();
                        s.apply(Ok(Page::Thread(page(241, 40))), true, cx);
                        cx.notify();
                    }
                });
                w.render_frame(cx);
                w.simulate_next_frame(cx);
                assert!(!v.read(cx).timeline.loading_older);
            }
            v.update(cx, |s, cx| {
                s.older(cx);
                s.updates.thread = Default::default();
                s.apply(Ok(Page::Thread(page(242, 40))), true, cx);
                assert_eq!(s.history_query().count, 320);
                cx.notify();
            });
            w.render_frame(cx);
            w.simulate_next_frame(cx);
            v.update(cx, |s, cx| {
                assert!(s.timeline.loading_older);
                s.jump_to_message("api", 100, cx);
                assert!(matches!(
                    s.history_query().goal,
                    Some(crate::chat::Goal::Through(100))
                ));
            });
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn direct_labels_follow_the_account_and_drive_sort_and_search(cx: &mut TestAppContext) {
        cx.update(init);
        let mut entity = None;
        let window = cx.open_window(size(px(940.), px(620.)), |window, cx| {
            let view = cx.new(|cx| {
                let mut chats = preview::conversations();
                chats[1].name = "alex,zoe".into();
                chats[3].name = "bea, Alex, alexa".into();
                let mut notes = preview::conversations().remove(1);
                notes.name = "alex".into();
                notes.id = "notes".into();
                chats.push(notes);
                let mut inbox = Inbox::new(chats, window, cx);
                inbox.settings.order = crate::settings::ChatOrder::Alphabetical;
                inbox.settings.grouping = crate::settings::Grouping::DmsFirst;
                inbox.selected = Some("dm-1".into());
                inbox.status = Status::Ready {
                    thread_offline: false,
                };
                inbox
            });
            entity = Some(view.clone());
            Root::new(view, window, cx)
        });
        let view = entity.unwrap();
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            window.click("search", cx);
            window.input("alex", cx);
            assert_eq!(window.find("thread").label(), Some("alex,zoe"));
            view.update(cx, |inbox, cx| {
                inbox.set_username(Some("alex".into()));
                assert_eq!(inbox.chats[0].id, "dm-2");
                assert_eq!(inbox.chats[1].id, "notes");
                assert_eq!(inbox.chats[2].name, "alex,zoe");
                cx.notify();
            });
            window.render_frame(cx);
            assert_eq!(window.find("thread").label(), Some("bea, alexa"));
            assert_eq!(view.read(cx).selected.as_deref(), Some("dm-1"));
            window.press("escape", cx);
            assert_eq!(window.find("dm-1").label(), Some("zoe"));
            assert_eq!(window.find("thread").label(), Some("zoe"));
            assert_eq!(window.find("dm-2").label(), Some("bea, alexa"));
            assert_eq!(window.find("api").label(), Some("forge #api"));
            window.click("search", cx);
            window.input("notes", cx);
            assert_eq!(window.find("thread").label(), Some("Notes to Self"));
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn new_member_dm_supersedes_an_older_inbox_snapshot(cx: &mut TestAppContext) {
        cx.update(init);
        cx.open_window(size(px(940.), px(620.)), |window, cx| {
            let view = cx.new(|cx| {
                let mut chats = preview::conversations();
                let mut dm = chats.pop().unwrap();
                dm.messages.clear();
                let mut inbox = Inbox::new(chats, window, cx);
                inbox.backend = Some(super::Backend("unused".into()));
                inbox.reload(false, cx);
                inbox.reload(false, cx);
                assert!(inbox.updates.list.dirty);
                inbox.insert_dm(dm, cx);
                assert!(inbox.chat("dm-2").is_some());
                assert!(inbox.updates.list.active.is_some());
                assert!(!inbox.updates.list.dirty);
                inbox
            });
            Root::new(view, window, cx)
        });
    }

    #[gpui_kit::test]
    fn unread_echo_supersedes_an_in_flight_inbox_load(cx: &mut TestAppContext) {
        cx.update(init);
        cx.open_window(size(px(940.), px(620.)), |window, cx| {
            let view = cx.new(|cx| {
                let mut inbox = Inbox::new(preview::conversations(), window, cx);
                inbox.backend = Some(super::Backend("unused".into()));
                inbox.selected = Some("api".into());
                inbox.chats[0].read = 5;
                inbox.mark_chat_unread(cx);
                inbox.reload(false, cx);
                assert!(inbox.updates.list.active.is_some());
                // Other updates coalesce behind the running request.
                inbox.on_change(super::Change::Read("other".into(), 4), cx);
                assert!(inbox.updates.list.dirty);
                // Only a snapshot started after this echo may retire the overlay.
                inbox.on_change(super::Change::Read("api".into(), 4), cx);
                assert!(inbox.updates.list.active.is_some());
                assert!(!inbox.updates.list.dirty);
                assert!(inbox.updates.thread.active.is_none());
                inbox
            });
            Root::new(view, window, cx)
        });
    }

    #[gpui_kit::test]
    fn startup_loads_the_first_thread_and_refresh_keeps_it(cx: &mut TestAppContext) {
        cx.update(init);
        cx.open_window(size(px(940.), px(620.)), |window, cx| {
            let view = cx.new(|cx| {
                let mut inbox = Inbox::new(Vec::new(), window, cx);
                inbox.backend = Some(super::Backend("unused".into()));
                inbox.status = Status::Loading;
                let mut chats = preview::conversations();
                for chat in &mut chats {
                    chat.messages.clear();
                }
                inbox.apply(Ok(Page::Inbox(chats, false)), false, cx);
                assert_eq!(inbox.selected.as_deref(), Some("api"));
                assert!(matches!(inbox.status, Status::Loading));
                assert!(inbox.updates.thread.active.is_some());

                let mut refreshed = preview::conversations();
                refreshed.reverse();
                inbox.apply(Ok(Page::Inbox(refreshed, false)), false, cx);
                assert_eq!(inbox.selected.as_deref(), Some("api"));
                assert!(!inbox.updates.thread.dirty);
                inbox
            });
            Root::new(view, window, cx)
        });
    }

    #[gpui_kit::test]
    fn startup_search_waits_for_an_explicit_selection(cx: &mut TestAppContext) {
        cx.update(init);
        cx.open_window(size(px(940.), px(620.)), |window, cx| {
            let view = cx.new(|cx| {
                let mut inbox = Inbox::new(Vec::new(), window, cx);
                inbox.status = Status::Loading;
                inbox
                    .search
                    .update(cx, |input, cx| input.set_value("builds", window, cx));
                inbox.apply(Ok(Page::Inbox(preview::conversations(), false)), false, cx);
                assert!(inbox.selected.is_none());
                assert!(inbox.updates.thread.active.is_none());
                assert_eq!(inbox.active_chat(cx).unwrap().id, "builds");
                inbox
            });
            Root::new(view, window, cx)
        });
    }

    #[gpui_kit::test]
    fn refreshed_list_keeps_messages_with_their_id_until_the_chat_disappears(
        cx: &mut TestAppContext,
    ) {
        cx.update(init);
        cx.open_window(size(px(940.), px(620.)), |window, cx| {
            let view = cx.new(|cx| {
                let mut inbox = Inbox::new(preview::conversations(), window, cx);
                inbox.updates.received_inbox = true;
                inbox.selected = Some("api".into());
                inbox.status = Status::Ready {
                    thread_offline: false,
                };
                let original = inbox.chats[0].messages.len();
                let mut list = preview::conversations();
                for row in &mut list {
                    row.messages.clear();
                }
                list[0].activity = 0;
                list.reverse();
                inbox.apply(Ok(Page::Inbox(list, false)), false, cx);
                assert_eq!(inbox.chats[1].id, "api");
                assert_eq!(inbox.chats[1].messages.len(), original);
                assert!(inbox.chats[0].messages.is_empty());
                inbox.apply(Ok(Page::Inbox(Vec::new(), false)), false, cx);
                assert!(inbox.selected.is_none());

                // An empty inbox followed by a failed refresh is still past startup.
                inbox.apply(Err("Unavailable"), false, cx);
                inbox.apply(Ok(Page::Inbox(preview::conversations(), false)), false, cx);
                assert!(inbox.selected.is_none());
                assert!(inbox.updates.thread.active.is_none());
                inbox
            });
            Root::new(view, window, cx)
        });
    }

    #[gpui_kit::test]
    fn transient_identify_failure_preserves_identity_and_reconnect_clears_read_errors(
        cx: &mut TestAppContext,
    ) {
        cx.update(init);
        let mut entity = None;
        let handle = cx.open_window(size(px(940.), px(620.)), |window, cx| {
            let view = cx.new(|cx| {
                let mut inbox = Inbox::new(Vec::new(), window, cx);
                inbox.backend = Some(crate::backend::Backend("unused".into()));
                inbox.status = Status::Loading;
                inbox.username = Some("sam".into());
                inbox.frequent_reactions = vec![":+1:".into()];
                inbox.attention_account(vec![1], cx);
                inbox.settings.sections.push(crate::settings::Section {
                    name: "Team".into(),
                    chats: ["builds".into()].into(),
                    collapsed: true,
                });
                inbox.timeline.last = Some("builds".into());
                // Restoring a session inside a collapsed section expands it.
                inbox.apply(Ok(Page::Inbox(preview::conversations(), true)), false, cx);
                assert_eq!(inbox.selected.as_deref(), Some("builds"));
                assert!(!inbox.settings.sections[0].collapsed);
                assert!(inbox.inbox_offline);

                // Offline -> online clears failed read sync markers.
                inbox.reads.failed.insert("builds".into(), 5);
                inbox.apply(Ok(Page::Inbox(preview::conversations(), false)), false, cx);
                assert!(inbox.reads.failed.is_empty());

                // Revisiting a chat clears its failed read marker.
                inbox.reads.failed.insert("api".into(), 4);
                inbox.open("api".into(), cx);
                assert!(!inbox.reads.failed.contains_key("api"));

                // Calling identify against a missing socket must not wipe existing identity.
                inbox.identify(cx);
                inbox
            });
            entity = Some(view.clone());
            Root::new(view, window, cx)
        });
        cx.run_until_parked();
        cx.update_window(handle.into(), |_, _, cx| {
            let inbox = entity.unwrap().read(cx);
            assert_eq!(inbox.username.as_deref(), Some("sam"));
            assert_eq!(inbox.frequent_reactions, [":+1:"]);
            assert!(inbox.updates.account.is_none());
            assert_eq!(inbox.attention.uid(), [1]);
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn notifications_coalesce_bursts_and_respect_needs_me_only_mode(cx: &mut TestAppContext) {
        use std::time::Duration;
        cx.update(init);
        let mut entity = None;
        let handle = cx.open_window(size(px(940.), px(620.)), |window, cx| {
            let view = cx.new(|cx| {
                let mut inbox = Inbox::new(preview::conversations(), window, cx);
                inbox.backend = Some(crate::backend::Backend("unused".into()));
                inbox.status = Status::Ready {
                    thread_offline: false,
                };
                inbox.selected = Some("api".into());
                inbox.username = Some("you".into());
                inbox.settings.notifications = true;
                inbox.updates.received_inbox = true;
                inbox
            });
            entity = Some(view.clone());
            Root::new(view, window, cx)
        });
        let view = entity.unwrap();
        cx.update_window(handle.into(), |_, _, cx| {
            // Burst of two chats within 2s coalesces into a single desktop notification.
            view.update(cx, |inbox, cx| {
                for c in &mut inbox.chats {
                    inbox.updates.notify_since.insert(c.id.clone(), c.latest);
                }
                let mut next = preview::conversations();
                next[1].read = 4;
                next[1].latest = 6;
                inbox.apply(Ok(Page::Inbox(next, false)), false, cx);
                let mut next2 = preview::conversations();
                next2[1].read = 4;
                next2[1].latest = 6;
                next2[2].read = 4;
                next2[2].latest = 6;
                inbox.apply(Ok(Page::Inbox(next2, false)), false, cx);
                assert!(inbox.updates.last_notification.is_none());
            });
        })
        .unwrap();
        cx.executor().advance_clock(Duration::from_secs(2));
        cx.run_until_parked();
        cx.update_window(handle.into(), |_, _, cx| {
            assert_eq!(
                view.read(cx).updates.last_notification.as_deref(),
                Some("2 chats have new unread messages")
            );
            // In "Notify only for Needs me" mode, generic unread refreshes and backfill
            // hits <= baseline do not notify, while a live Needs me hit > baseline does.
            view.update(cx, |inbox, cx| {
                inbox.updates.last_notification = None;
                inbox.settings.notify_needs_me_only = true;
                inbox.attention_account(vec![1], cx);
                let builds = inbox.chats.iter_mut().find(|c| c.id == "builds").unwrap();
                builds.read = 4;
                builds.latest = 7;
                inbox.notify_needs_me_hit("builds", 5, cx);
                assert!(inbox.updates.notify_pending.is_empty());
                let builds = inbox.chats.iter_mut().find(|c| c.id == "builds").unwrap();
                builds.messages.push(crate::chat::Message {
                    id: 7,
                    author: "eli".into(),
                    body: "ping".into(),
                    meta: crate::actions::Meta {
                        text: true,
                        mentions: vec![vec![1]],
                        ..Default::default()
                    },
                    ..Default::default()
                });
                inbox.preview_attention();
                inbox.notify_needs_me_hit("builds", 7, cx);
            });
        })
        .unwrap();
        cx.executor().advance_clock(Duration::from_secs(2));
        cx.run_until_parked();
        cx.update_window(handle.into(), |_, _, cx| {
            assert_eq!(
                view.read(cx).updates.last_notification.as_deref(),
                Some("New messages in forge #builds")
            );
            // Messages arriving while a chat is muted advance notify_since so unmuting
            // does not notify for old mentions.
            view.update(cx, |inbox, cx| {
                inbox.updates.last_notification = None;
                let mut muted_inbox = preview::conversations();
                let builds = muted_inbox.iter_mut().find(|c| c.id == "builds").unwrap();
                builds.muted = true;
                builds.read = 4;
                builds.latest = 12;
                inbox.apply(Ok(Page::Inbox(muted_inbox, false)), false, cx);
                assert_eq!(inbox.updates.notify_since.get("builds").copied(), Some(12));
                // Unmuting and discovering a mention at message 11 must not notify.
                let mut unmuted_inbox = preview::conversations();
                let builds = unmuted_inbox.iter_mut().find(|c| c.id == "builds").unwrap();
                builds.muted = false;
                builds.read = 4;
                builds.latest = 12;
                inbox.apply(Ok(Page::Inbox(unmuted_inbox, false)), false, cx);
                inbox.notify_needs_me_hit("builds", 11, cx);
                assert!(inbox.updates.notify_pending.is_empty());
            });
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn connection_state_unifies_label_tone_and_detail_across_states(cx: &mut TestAppContext) {
        cx.update(init);
        let mut entity = None;
        let handle = cx.open_window(size(px(940.), px(620.)), |window, cx| {
            let view = cx.new(|cx| Inbox::new(preview::conversations(), window, cx));
            entity = Some(view.clone());
            Root::new(view, window, cx)
        });
        let view = entity.unwrap();
        cx.update_window(handle.into(), |_, _, cx| {
            view.update(cx, |inbox, cx| {
                // Preview
                let s = inbox.connection_state();
                assert_eq!((s.label, s.tone), ("PREVIEW", super::LinkTone::Preview));
                assert_eq!(inbox.connection_label(), s.detail);

                // Starting
                inbox.status = Status::Starting;
                let s = inbox.connection_state();
                assert_eq!((s.label, s.tone), ("STARTING", super::LinkTone::Syncing));

                // Service unavailable
                inbox.status = Status::Failed("Helper failed");
                let s = inbox.connection_state();
                assert_eq!((s.label, s.tone), ("DISCONNECTED", super::LinkTone::Error));
                assert_eq!(s.detail, "Service unavailable");

                // Backend attached, listener stopped
                inbox.backend = Some(crate::backend::Backend("unused".into()));
                inbox.status = Status::Ready {
                    thread_offline: false,
                };
                let s = inbox.connection_state();
                assert_eq!((s.label, s.tone), ("DISCONNECTED", super::LinkTone::Error));
                assert_eq!(s.detail, "Updates stopped");

                // Listener running, not yet registered
                inbox.updates.listener = Some(crate::worker::Pending::start(
                    cx,
                    |_: async_channel::Sender<()>| async {},
                    |_, cx| cx.spawn(async move |_, _| {}),
                ));
                let s = inbox.connection_state();
                assert_eq!((s.label, s.tone), ("SYNCING", super::LinkTone::Syncing));
                assert_eq!(s.detail, "Connecting…");

                // Registered + failed thread load -> DEGRADED with exact error detail
                inbox.updates.registered = true;
                inbox.status = Status::Failed("Thread read failed");
                let s = inbox.connection_state();
                assert_eq!((s.label, s.tone), ("DEGRADED", super::LinkTone::Error));
                assert_eq!(s.detail, "Thread read failed");

                // Cached thread -> OFFLINE
                inbox.status = Status::Ready {
                    thread_offline: true,
                };
                let s = inbox.connection_state();
                assert_eq!((s.label, s.tone), ("OFFLINE", super::LinkTone::Offline));
                assert_eq!(s.detail, "Cached thread");

                // Loading messages -> SYNCING
                inbox.status = Status::Loading;
                let s = inbox.connection_state();
                assert_eq!((s.label, s.tone), ("SYNCING", super::LinkTone::Syncing));
                assert_eq!(s.detail, "Loading messages…");

                // Healthy live session -> ONLINE
                inbox.status = Status::Ready {
                    thread_offline: false,
                };
                let s = inbox.connection_state();
                assert_eq!((s.label, s.tone), ("ONLINE", super::LinkTone::Online));
                assert_eq!(s.detail, "Live updates");
            });
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn filtered_browsing_leaves_find_and_waits_for_enter(cx: &mut TestAppContext) {
        cx.update(init);
        let mut entity = None;
        let handle = cx.open_window(size(px(940.), px(620.)), |w, cx| {
            let v = cx.new(|cx| {
                let mut chats = preview::conversations();
                for c in &mut chats[1..] {
                    c.messages.clear();
                }
                let mut s = Inbox::new(chats, w, cx);
                s.selected = Some("api".into());
                s.backend = Some(crate::backend::Backend("unused".into()));
                s.status = Status::Ready {
                    thread_offline: false,
                };
                s.history.reset(s.chats[0].messages.len());
                s
            });
            entity = Some(v.clone());
            Root::new(v, w, cx)
        });
        let v = entity.unwrap();
        cx.update_window(handle.into(), |_, w, cx| {
            w.render_frame(cx);
            w.click("search", cx);
            w.input("forge", cx);
        })
        .unwrap();
        cx.update_window(handle.into(), |_, w, cx| {
            w.press(
                if cfg!(target_os = "macos") {
                    "cmd-f"
                } else {
                    "ctrl-f"
                },
                cx,
            );
            w.input("421", cx);
        })
        .unwrap();
        cx.update_window(handle.into(), |_, w, cx| {
            assert_eq!(v.read(cx).find_hit, Some(5));
            w.click("search", cx);
            w.press("down", cx);
            assert!(v.read(cx).panel.is_none());
            assert_eq!(v.read(cx).active_chat(cx).unwrap().id, "builds");
            w.press(
                if cfg!(target_os = "macos") {
                    "cmd-g"
                } else {
                    "ctrl-g"
                },
                cx,
            );
            let s = v.read(cx);
            assert_eq!(s.selected.as_deref(), Some("api"));
            assert!(s.updates.thread.active.is_none());
            assert!(s.find_hit.is_none());
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn live_changes_invalidate_borrowed_rows_and_refresh_replaces_them(cx: &mut TestAppContext) {
        cx.update(init);
        cx.open_window(size(px(940.), px(620.)), |w, cx| {
            let v = cx.new(|cx| {
                let mut s = Inbox::new(preview::conversations(), w, cx);
                s.backend = Some(crate::backend::Backend("unused".into()));
                s.selected = Some("api".into());
                s.status = Status::Ready {
                    thread_offline: false,
                };
                s.updates.registered = true;
                s.timeline.newest = s.chats[0].latest;
                s.history.reset(s.chats[0].messages.len());
                s.history.set_follow_mode(gpui_kit::FollowMode::Tail);
                s
            });
            v.update(cx, |s, cx| {
                let round_trip = |s: &mut Inbox, cx: &mut gpui_kit::Context<Inbox>| {
                    s.open("builds".into(), cx);
                    s.open("api".into(), cx);
                };
                round_trip(s, cx);
                assert_eq!(s.history.item_count(), 5);
                s.on_change(crate::chat::Change::Thread("api".into()), cx);
                round_trip(s, cx);
                assert_eq!(s.history.item_count(), 0);
                let mut fresh = preview::conversations().remove(0).messages;
                fresh[0].body = "Fresh".into();
                s.updates.thread = Default::default();
                s.apply(
                    Ok(Page::Thread(crate::chat::ThreadPage {
                        messages: fresh,
                        newest: 5,
                        events: 5,
                        next: None,
                        offline: false,
                    })),
                    true,
                    cx,
                );
                round_trip(s, cx);
                assert_eq!(s.chats[0].messages[0].body, "Fresh");
                s.apply(
                    Ok(Page::Thread(crate::chat::ThreadPage {
                        messages: vec![],
                        newest: 6,
                        events: 1,
                        next: None,
                        offline: false,
                    })),
                    true,
                    cx,
                );
                assert!(s.chats[0].messages.is_empty());
                assert!(s.updates.recent.is_empty());
            });
            Root::new(v, w, cx)
        });
    }

    #[gpui_kit::test]
    fn warm_switch_paints_before_service_reply(cx: &mut gpui_kit::TestAppContext) {
        use gpui_kit::{AppContext, base::Root, px, size, test::TestWindowExt};
        cx.update(crate::init);
        let mut view = None;
        let handle = cx.open_window(size(px(980.), px(700.)), |w, cx| {
            let v = cx.new(|cx| {
                let mut s = super::Inbox::new(crate::preview::conversations(), w, cx);
                s.selected = Some("api".into());
                s.backend = Some(crate::backend::Backend("unused".into()));
                s.updates.registered = true;
                s.timeline.newest = s.chat("api").unwrap().latest;
                s.status = super::Status::Ready {
                    thread_offline: false,
                };
                s.history.reset(s.chat("api").unwrap().messages.len());
                s
            });
            view = Some(v.clone());
            Root::new(v, w, cx)
        });
        let v = view.unwrap();
        cx.update_window(handle.into(), |_, w, cx| {
            w.render_frame(cx);
            v.update(cx, |s, cx| s.select("builds".into(), w, cx));
            let start = std::time::Instant::now();
            v.update(cx, |s, cx| s.select("api".into(), w, cx));
            w.render_frame(cx);
            let s = v.read(cx);
            eprintln!(
                "switch frame {:?}, rows {}",
                start.elapsed(),
                s.history.item_count()
            );
            assert!(matches!(s.status, super::Status::Loading));
            assert_eq!(s.history.item_count(), 5);
            v.update(cx, |s, cx| {
                // A second round trip before the service responds is warm too.
                s.select("builds".into(), w, cx);
                s.select("api".into(), w, cx);
                assert_eq!(s.history.item_count(), 5);
            });
            v.update(cx, |s, cx| {
                s.panel = Some(super::super::Panel::Find { hits: vec![0] });
                s.find_hit = Some(s.chat("api").unwrap().messages[0].id);
                s.apply(Err("offline"), true, cx);
                assert!(s.find_hit.is_none());
                assert!(s.chat("api").unwrap().messages.is_empty());
                assert_eq!(s.history.item_count(), 0);
                assert!(s.updates.recent.is_empty());
            });
        })
        .unwrap();
    }
}
