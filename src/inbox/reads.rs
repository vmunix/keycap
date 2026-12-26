use super::*;
use crate::worker::Pending;
use std::time::Duration;

#[derive(Default)]
pub(super) struct Reads {
    dwell: Option<(u32, Task<()>)>,
    pending: HashMap<String, Pending>,
    accepted: HashMap<String, u32>,
    // (target_read, old_latest) while awaiting server confirmation of forceUnread.
    accepted_unread: HashMap<String, (u32, u32)>,
    pub failed: HashMap<String, u32>,
    // Suppress automatic mark-read for the current visit after manual Mark as unread.
    pub suppressed: Option<String>,
}

impl Reads {
    pub fn cancel(&mut self) {
        self.dwell = None;
    }

    // Keybase accepts a local read/unread before the inbox echoes the server cursor.
    // Retire each overlay on online confirmation so later updates win.
    pub fn reconcile(&mut self, chats: &mut [Conversation], offline: bool) {
        for chat in chats {
            if let Some(&seen) = self.accepted.get(&chat.id) {
                if !offline && chat.read >= seen {
                    self.accepted.remove(&chat.id);
                } else {
                    chat.read = chat.read.max(seen);
                }
            }
            if let Some(&(target, old_latest)) = self.accepted_unread.get(&chat.id) {
                if !offline && (chat.read <= target || chat.read > old_latest) {
                    self.accepted_unread.remove(&chat.id);
                } else {
                    chat.read = chat.read.min(target);
                }
            }
            if self.failed.get(&chat.id).is_some_and(|&id| chat.read >= id) {
                self.failed.remove(&chat.id);
            }
        }
    }
}

impl Inbox {
    fn read_target(&self, window: &Window, cx: &App) -> Option<u32> {
        if !self.settings.mark_read
            || !self.has_composer()
            || self.inbox_offline
            || !matches!(
                self.status,
                Status::Ready {
                    thread_offline: false
                }
            )
            || self.panel.is_some()
            || !self.search.read(cx).value().trim().is_empty()
            || !window.is_window_active()
            || !window.is_visible()
            || !self.history.is_following_tail()
        {
            return None;
        }
        let id = self.selected.as_ref()?;
        if self.reads.suppressed.as_deref() == Some(id.as_str()) {
            return None;
        }
        let chat = self.chats.iter().find(|c| &c.id == id)?;
        // A busy channel can advance several times during one dwell. Finish
        // through the painted ID, then let the next dwell cover new arrivals.
        let through = self.reads.dwell.as_ref().map_or(chat.latest, |(id, _)| *id);
        // Keybase skips non-forced mark-read while its cached server cursor is still
        // at old_latest. Wait until forceUnread is confirmed or a newer message arrives.
        if self
            .reads
            .accepted_unread
            .get(id)
            .is_some_and(|&(_, old_latest)| through <= old_latest)
        {
            return None;
        }
        (chat.read < through
            && through <= chat.latest
            && through <= self.timeline.newest
            && !chat.messages.is_empty()
            && !self.reads.pending.contains_key(id)
            && self.reads.failed.get(id) != Some(&through))
        .then_some(through)
    }

    pub(super) fn check_dwell(&mut self, window: &Window, cx: &App) {
        if let Some((target, _)) = &self.reads.dwell
            && self.read_target(window, cx) != Some(*target)
        {
            self.reads.cancel();
        }
    }

    // The virtual list also builds rows outside the viewport. Start the timer
    // only when the bottom edge of the last row has actually been painted.
    pub(super) fn read_marker(
        &self,
        chat: &Conversation,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let this = cx.weak_entity();
        let id = chat.id.clone();
        let latest = chat.latest;
        canvas(
            |_, _, _| (),
            move |bounds, _, window, cx| {
                let visible = bounds.intersects(&window.content_mask().bounds);
                window.defer(cx, move |window, cx| {
                    let _ = this.update(cx, |inbox, cx| {
                        if inbox.selected.as_ref() != Some(&id) {
                            return;
                        }
                        if !visible {
                            inbox.reads.cancel();
                        } else if inbox.reads.dwell.is_none()
                            && inbox.read_target(window, cx) == Some(latest)
                        {
                            let delay = cx.background_executor().timer(Duration::from_secs(1));
                            let task = cx.spawn_in(window, async move |this, cx| {
                                delay.await;
                                let _ = this.update_in(cx, |s, w, cx| {
                                    let ready = s.selected.as_ref() == Some(&id)
                                        && s.read_target(w, cx) == Some(latest);
                                    s.reads.cancel();
                                    if ready {
                                        s.push_read(id, latest, false, cx);
                                    }
                                });
                            });
                            inbox.reads.dwell = Some((latest, task));
                        }
                    });
                });
            },
        )
        .absolute()
        .bottom_0()
        .size(px(1.))
    }

    pub(super) fn mark_chat_read(&mut self, cx: &mut Context<Self>) {
        if !self.has_composer() {
            return;
        }
        let Some(id) = self.selected.clone() else {
            return;
        };
        let Some(chat) = self.chats.iter().find(|c| c.id == id) else {
            return;
        };
        if chat.read >= chat.latest
            || self.reads.pending.contains_key(&id)
            || self
                .reads
                .accepted_unread
                .get(&id)
                .is_some_and(|&(_, old_latest)| chat.latest <= old_latest)
        {
            return;
        }
        if self.reads.suppressed.as_deref() == Some(id.as_str()) {
            self.reads.suppressed = None;
        }
        self.reads.cancel();
        self.push_read(id, chat.latest, false, cx);
    }

    pub(super) fn mark_chat_unread(&mut self, cx: &mut Context<Self>) {
        if !self.has_composer() {
            return;
        }
        let Some(id) = self.selected.clone() else {
            return;
        };
        let Some(chat) = self.chats.iter().find(|c| c.id == id) else {
            return;
        };
        // Keybase's own client avoids forcing unread to message ID 0.
        if chat.latest <= 1 {
            return;
        }
        self.reads.suppressed = Some(id.clone());
        self.reads.cancel();
        if chat.read < chat.latest || self.reads.pending.contains_key(&id) {
            return;
        }
        let target = chat.latest.saturating_sub(1);
        self.push_read(id, target, true, cx);
    }

    fn push_read(&mut self, id: String, through: u32, force_unread: bool, cx: &mut Context<Self>) {
        let backend = self.backend.clone().expect("live thread");
        let target = id.clone();
        let key = id.clone();
        let pending = Pending::start(
            cx,
            |tx| async move {
                let _ = tx.try_send(backend.mark_read(&target, through, force_unread).await);
            },
            |rx, cx| {
                cx.spawn(async move |this, cx| {
                    if let Ok(result) = rx.recv().await {
                        let _ = this.update(cx, |s, cx| {
                            s.finish_read(id, through, force_unread, result.is_ok(), cx);
                        });
                    }
                })
            },
        );
        self.reads.pending.insert(key, pending);
    }

    fn finish_read(
        &mut self,
        id: String,
        through: u32,
        force_unread: bool,
        accepted: bool,
        cx: &mut Context<Self>,
    ) {
        self.reads.pending.remove(&id);
        self.reads.failed.remove(&id);
        if let Some(chat) = self.chats.iter_mut().find(|c| c.id == id)
            && (force_unread || chat.read < through)
        {
            let latest = chat.latest;
            if accepted {
                chat.read = through;
                self.attention.observe([&*chat], &self.settings);
                self.next_scan(cx);
                if self.selected.as_ref() == Some(&id) {
                    self.history.remeasure();
                }
                if force_unread {
                    self.reads.accepted.remove(&id);
                    self.reads.accepted_unread.insert(id, (through, latest));
                } else {
                    self.reads.accepted_unread.remove(&id);
                    self.reads.accepted.insert(id, through);
                }
                self.sort_chats();
            } else if force_unread {
                if self.reads.suppressed.as_deref() == Some(id.as_str()) {
                    self.reads.suppressed = None;
                }
                // Keep the failure visible across refreshes while chat.read == chat.latest.
                self.reads.failed.insert(id, u32::MAX);
            } else {
                self.reads.failed.insert(id, through);
            }
        }
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::Reads;
    #[test]
    fn stale_inbox_cannot_resurrect_dots_or_hide_new_messages() {
        let mut reads = Reads::default();
        let mut chats = crate::preview::conversations();
        let id = chats[0].id.clone();
        chats[0].read = 3;
        chats[0].latest = 6;
        reads.accepted.insert(id.clone(), 5);
        reads.reconcile(&mut chats, false);
        assert_eq!(chats[0].read, 5);
        reads.reconcile(&mut chats, true);
        assert!(reads.accepted.contains_key(&id));
        reads.reconcile(&mut chats, false);
        assert!(!reads.accepted.contains_key(&id));
        chats[0].read = 2;
        reads.reconcile(&mut chats, false);
        assert_eq!(chats[0].read, 2);
    }

    #[gpui_kit::test]
    fn only_an_accepted_read_clears_needs_me_before_the_inbox_echo(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        use gpui_kit::{AppContext, base::Root, px, size};
        cx.update(crate::init);
        cx.open_window(size(px(940.), px(620.)), |window, cx| {
            let view = cx.new(|cx| {
                let mut s = super::Inbox::new(crate::preview::conversations(), window, cx);
                s.attention_account(vec![1], cx);
                s.chats[0].read = 2;
                s.preview_attention();
                assert_eq!(s.attention.count(&s.chats), 2);
                s.finish_read("api".into(), 5, false, false, cx);
                assert_eq!(s.attention.count(&s.chats), 2);
                s.finish_read("api".into(), 5, false, true, cx);
                assert_eq!(s.attention.count(&s.chats), 1);
                assert_eq!(s.reads.accepted["api"], 5);
                s
            });
            Root::new(view, window, cx)
        });
    }

    #[gpui_kit::test]
    fn painted_tail_waits_a_second_and_cancels_in_find(cx: &mut gpui_kit::TestAppContext) {
        use super::{Backend, Duration, Inbox, Panel, Status};
        use gpui_kit::{AppContext, base::Root, px, size, test::TestWindowExt};
        cx.update(crate::init);
        let mut view = None;
        let handle = cx.open_window(size(px(940.), px(620.)), |window, cx| {
            let entity = cx.new(|cx| {
                let mut chats = crate::preview::conversations();
                chats.truncate(1);
                chats[0].id = "dead".into();
                chats[0].read = 1;
                let mut s = Inbox::new(chats, window, cx);
                s.backend = Some(Backend("unused".into()));
                s.selected = Some("dead".into());
                s.status = Status::Ready {
                    thread_offline: false,
                };
                s.reset_history(cx);
                s.history.reset(5);
                s.timeline.newest = 5;
                s
            });
            view = Some(entity.clone());
            Root::new(entity, window, cx)
        });
        let view = view.unwrap();
        cx.update_window(handle.into(), |_, w, _| w.activate_window())
            .unwrap();
        cx.run_until_parked();
        let paint = |cx: &mut gpui_kit::TestAppContext| {
            cx.update_window(handle.into(), |_, window, cx| window.render_frame(cx))
                .unwrap();
            cx.run_until_parked();
        };
        paint(cx);
        cx.executor().advance_clock(Duration::from_millis(900));
        view.update(cx, |s, cx| {
            assert!(s.reads.dwell.is_some());
            assert!(s.reads.pending.is_empty() && s.reads.failed.is_empty());
            s.panel = Some(Panel::Find);
            cx.notify();
        });
        paint(cx);
        cx.executor().advance_clock(Duration::from_millis(200));
        view.update(cx, |s, cx| {
            assert!(s.reads.dwell.is_none());
            assert!(s.reads.failed.is_empty());
            s.panel = None;
            cx.notify();
        });
        paint(cx);
        cx.executor().advance_clock(Duration::from_millis(700));
        view.update(cx, |s, cx| {
            s.chats[0].latest = 6;
            s.timeline.newest = 6;
            cx.notify();
        });
        paint(cx);
        cx.executor().advance_clock(Duration::from_millis(310));
        cx.run_until_parked();
        view.update(cx, |s, _| {
            // The synthetic socket does not exist. Only the first painted ID
            // should have been submitted. Never advance on an RPC failure.
            assert_eq!(s.reads.failed.get("dead"), Some(&5));
            assert_eq!(s.chats[0].read, 1);
        });
    }

    #[gpui_kit::test]
    fn mark_chat_unread_suppresses_dwell_until_manual_read_or_switch(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        use super::{Backend, Inbox, Status};
        use gpui_kit::{AppContext, base::Root, px, size};
        cx.update(crate::init);
        let mut view = None;
        let handle = cx.open_window(size(px(940.), px(620.)), |window, cx| {
            let entity = cx.new(|cx| {
                let mut chats = crate::preview::conversations();
                chats[0].read = 5;
                chats[0].latest = 5;
                let mut s = Inbox::new(chats, window, cx);
                s.backend = Some(Backend("unused".into()));
                s.selected = Some("api".into());
                s.status = Status::Ready {
                    thread_offline: false,
                };
                s.timeline.newest = 5;
                s.history.set_follow_mode(super::FollowMode::Tail);
                s
            });
            view = Some(entity.clone());
            Root::new(entity, window, cx)
        });
        let view = view.unwrap();
        cx.update_window(handle.into(), |_, window, cx| {
            window.activate_window();
            view.update(cx, |s, cx| {
                s.mark_chat_unread(cx);
                assert_eq!(s.reads.suppressed.as_deref(), Some("api"));
                // Simulate accepted force_unread RPC moving read cursor back.
                s.finish_read("api".into(), 4, true, true, cx);
                assert_eq!(s.chats[0].read, 4);
                assert!(s.read_target(window, cx).is_none());
                // A stale inbox refresh before server echo must not revert the unread overlay.
                s.chats[0].read = 5;
                s.reads.reconcile(&mut s.chats, false);
                assert_eq!(s.chats[0].read, 4);
                assert!(s.reads.accepted_unread.contains_key("api"));
                // Manual mark_chat_read waits until accepted_unread is confirmed to avoid
                // Keybase's ReadMsgid == MaxMsgid short-circuit.
                s.mark_chat_read(cx);
                assert!(!s.reads.pending.contains_key("api"));
                // A read from another device past old_latest retires the unread clamp.
                s.chats[0].read = 6;
                s.chats[0].latest = 6;
                s.reads.reconcile(&mut s.chats, false);
                assert_eq!(s.chats[0].read, 6);
                assert!(!s.reads.accepted_unread.contains_key("api"));
                // Re-mark unread, confirm online, then manual mark_chat_read works.
                s.mark_chat_unread(cx);
                s.finish_read("api".into(), 5, true, true, cx);
                s.chats[0].read = 5;
                s.reads.reconcile(&mut s.chats, false);
                assert!(!s.reads.accepted_unread.contains_key("api"));
                s.mark_chat_read(cx);
                assert!(s.reads.suppressed.is_none());
                assert!(s.reads.pending.contains_key("api"));
                s.finish_read("api".into(), 6, false, true, cx);
                assert_eq!(s.chats[0].read, 6);
            });
        })
        .unwrap();
    }
}
