use super::{Inbox, Status};
use crate::{
    backend::Backend,
    chat::{Change, Page, Request},
    timing::Sample,
    worker::Pending,
};
use gpui_kit::{AppContext, Context};

/// One active load and at most one trailing load, even during a burst.
#[derive(Default)]
struct Load {
    active: Option<Pending>,
    dirty: bool,
}

#[derive(Default)]
pub(super) struct Updates {
    listener: Option<Pending>,
    listener_error: Option<&'static str>,
    account: Option<Pending>,
    registered: bool,
    received_inbox: bool,
    received_ranking: bool,
    list: Load,
    thread: Load,
    list_error: Option<&'static str>,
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
            self.username = name;
            self.sort_chats();
        }
    }

    pub(super) fn connect(&mut self, cx: &mut Context<Self>) {
        // Start the first read after subscription so no change can fall between them.
        self.reads.failed.clear();
        self.identify(cx);
        self.timeline.loading_older = false;
        self.timeline.seek = None;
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
                                inbox.updates.registered = true;
                                let selected =
                                    inbox.selected.as_ref().is_some_and(|id| change.affects(id));
                                match change {
                                    Change::Reactions(_, frequent) => {
                                        inbox.updates.received_ranking = true;
                                        inbox.frequent_reactions = frequent;
                                    }
                                    Change::Posted(_) => {}
                                    _ => inbox.refresh_summaries(&change, cx),
                                }
                                inbox.reload(selected, cx);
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
                            cx.notify();
                        });
                    })
                },
            ));
            return;
        }
        self.reload(true, cx);
    }

    pub(super) fn connection_label(&self) -> &'static str {
        if matches!(self.status, Status::Preview) {
            return "Offline preview · Sample chats";
        }
        if self.updates.listener.is_none() {
            if self.updates.listener_error == Some(crate::rpc::SERVICE_STOPPED) {
                return crate::rpc::SERVICE_STOPPED;
            }
            return "Updates stopped";
        }
        if !self.updates.registered {
            return "Connecting…";
        }
        if self.updates.list_error.is_some() {
            return "Inbox refresh failed";
        }
        if self.inbox_offline {
            return "Cached inbox";
        }
        if self
            .selected
            .as_ref()
            .is_some_and(|id| self.reads.failed.contains_key(id))
        {
            return "Read sync failed";
        }
        "Live updates"
    }

    pub(super) fn reload(&mut self, thread: bool, cx: &mut Context<Self>) {
        self.load(false, cx);
        if thread && self.selected.is_some() {
            self.load(true, cx);
        }
    }

    pub(super) fn switch_thread(&mut self, cx: &mut Context<Self>) {
        self.updates.thread = Load::default();
        self.reset_history(cx);
        self.status = Status::Loading;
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
        self.load_older(None, cx);
    }

    pub(super) fn load_older(
        &mut self,
        goal: Option<crate::chat::Goal>,
        cx: &mut Context<Self>,
    ) -> bool {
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

    fn notify_unread(&self, chats: &[crate::chat::Conversation], cx: &Context<Self>) {
        let current: std::collections::HashMap<_, _> =
            self.chats.iter().map(|c| (&c.id, c.latest)).collect();
        let watching = cx
            .active_window()
            .is_some_and(|w| w.window_id() == self.window_id)
            && matches!(self.panel, None | Some(super::Panel::Find { .. }))
            && self.showing_thread(cx)
            && self.history.is_following_tail();
        if chats.iter().any(|c| {
            !c.muted
                && !(watching && self.selected.as_ref() == Some(&c.id))
                && self.settings.signals_unread(c)
                && current
                    .get(&c.id)
                    .is_none_or(|previous| c.latest > *previous)
        }) {
            cx.background_spawn(async {
                if notify_rust::Notification::new()
                    .summary("Keycap")
                    .body("New unread messages")
                    .show()
                    .is_err()
                {
                    eprintln!("Could not show desktop notification");
                }
            })
            .detach();
        }
    }

    fn apply(&mut self, result: Result<Page, &'static str>, thread: bool, cx: &mut Context<Self>) {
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
                if !initial && !offline && self.settings.notifications && self.has_composer() {
                    self.notify_unread(&chats, cx);
                }
                if self.inbox_offline && !offline {
                    self.reads.failed.clear();
                }
                self.inbox_offline = offline;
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
            Ok(Page::Sent) => unreachable!("a read cannot send"),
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
}
