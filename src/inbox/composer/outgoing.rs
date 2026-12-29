//! Local rows share the message list, but never enter server history or its read cursor.
use super::*;
use crate::inbox::history;
use crate::{
    actions::Action,
    chat::{Message, OutboxId},
};

enum State {
    Sending { _delay: Task<()> },
    Slow,
    Sent(u32),
    Failed(&'static str),
}

pub(in crate::inbox) struct Outgoing {
    token: OutboxId,
    pub message: Message,
    reply: Option<Target>,
    state: State,
}

impl Inbox {
    pub(in crate::inbox) fn reconcile_outgoing(&mut self) {
        if let Some(id) = &self.selected
            && let Some(draft) = self.drafts.get_mut(id)
            && draft.has_outgoing()
            && let Some(chat) = self.chats.iter().find(|c| &c.id == id)
        {
            draft.reconcile_text(chat, self.username.as_deref(), self.timeline.newest);
        }
    }
}

impl Draft {
    pub(super) fn begin_text(
        &mut self,
        request: &Request,
        author: Option<&str>,
        window: &mut Window,
        cx: &mut Context<Inbox>,
    ) -> Option<OutboxId> {
        let (id, token, body) = match request {
            Request::Send { id, outbox, body }
            | Request::Action {
                id,
                action: Action::Reply(_, body, outbox),
            } => (id.clone(), *outbox, body),
            _ => return None,
        };
        // Dropping the row or receiving the receipt cancels this UI timer.
        let wait = cx
            .background_executor()
            .timer(std::time::Duration::from_secs(1));
        let delay = cx.spawn(async move |inbox, cx| {
            wait.await;
            let _ = inbox.update(cx, |inbox, cx| {
                if let Some(row) = inbox
                    .drafts
                    .get_mut(&id)
                    .and_then(|draft| draft.outgoing.iter_mut().find(|row| row.token == token))
                    && matches!(row.state, State::Sending { .. })
                {
                    row.state = State::Slow;
                    cx.notify();
                }
            });
        });
        let now = jiff::Timestamp::now();
        let local = now.to_zoned_datetime(jiff::tz::TimeZone::system());
        let reply = self.target.take();
        self.outgoing.push(Outgoing {
            token,
            message: Message {
                author: author.unwrap_or("You").into(),
                body: body.clone(),
                timestamp: now.as_millisecond(),
                day: local.strftime("%a, %b %d, %Y").to_string(),
                time: local.strftime("%H:%M").to_string(),
                meta: crate::actions::Meta {
                    quote: reply.as_ref().map(|target| target.label.clone()),
                    ..Default::default()
                },
                ..Default::default()
            },
            reply,
            state: State::Sending { _delay: delay },
        });
        self.replace("", window, cx);
        Some(token)
    }

    // New and accepted sends belong in the timeline. Failed drafts stay
    // next to the composer so even a long failure cannot bury the next send.
    pub(in crate::inbox) fn timeline_rows(&self) -> impl Iterator<Item = &Outgoing> {
        self.outgoing
            .iter()
            .filter(|row| !matches!(row.state, State::Failed(_)))
    }

    pub(super) fn failed_rows(
        &self,
        chat: &Conversation,
        cx: &Context<Inbox>,
    ) -> Option<AnyElement> {
        self.failed_text()?;
        Some(
            div()
                .id("failed-sends")
                .test_support()
                .max_h(rems(7.))
                .overflow_y_scroll()
                .children(
                    self.outgoing
                        .iter()
                        .filter_map(|row| row.failure(chat, self, cx)),
                )
                .into_any_element(),
        )
    }

    pub(in crate::inbox) fn has_outgoing(&self) -> bool {
        !self.outgoing.is_empty()
    }

    pub(super) fn failed_text(&self) -> Option<&'static str> {
        self.outgoing.iter().find_map(|row| match row.state {
            State::Failed(reason) => Some(reason),
            _ => None,
        })
    }

    pub(super) fn finish_text(&mut self, token: OutboxId, result: Result<Page, &'static str>) {
        self.sending = None;
        // A matching thread update can arrive before the RPC returns.
        if let Some(row) = self.outgoing.iter_mut().find(|row| row.token == token) {
            row.state = match result {
                Ok(Page::Sent(id)) => State::Sent(id),
                Err(reason) => State::Failed(reason),
                _ => unreachable!("expected a send result"),
            };
        }
    }

    fn reconcile_text(&mut self, chat: &Conversation, me: Option<&str>, newest: u32) {
        self.outgoing.retain(|row| match row.state {
            // A fresh page can also have passed a deleted or expired post.
            State::Sent(id) => id > newest,
            State::Sending { .. } | State::Slow | State::Failed(UNCONFIRMED) => {
                !chat.messages.iter().any(|msg| {
                    msg.meta.outbox == Some(row.token)
                        && me.is_some_and(|name| {
                            name.eq_ignore_ascii_case(history::username(&msg.author))
                        })
                })
            }
            State::Failed(_) => true,
        });
    }

    fn can_restore(&self, cx: &App) -> bool {
        self.sending.is_none()
            && self.target.is_none()
            && self.files.empty()
            && self.input.read(cx).value().is_empty()
            && !self.input.read(cx).is_composing()
    }

    fn restore(&mut self, token: OutboxId, window: &mut Window, cx: &mut App) {
        if self.can_restore(cx)
            && let Some(i) = self
                .outgoing
                .iter()
                .position(|row| row.token == token && matches!(row.state, State::Failed(_)))
        {
            let row = self.outgoing.remove(i);
            self.target = row.reply;
            self.replace(&row.message.body, window, cx);
            self.input.read(cx).focus_handle(cx).focus(window, cx);
        }
    }

    // The echo can remove its row before the RPC releases the composer.
    pub(super) fn waiting_to_send(&self) -> bool {
        self.has_text
            && self.sending.as_ref().is_some_and(|send| send.text)
            && !self
                .outgoing
                .iter()
                .any(|row| matches!(row.state, State::Sending { .. }))
    }

    pub(super) fn slow_text(&self) -> bool {
        self.outgoing.iter().any(Outgoing::slow)
    }
}

impl Outgoing {
    pub fn slow(&self) -> bool {
        matches!(self.state, State::Slow)
    }

    pub fn anchor(&self) -> (OutboxId, Option<u32>) {
        let receipt = match self.state {
            State::Sent(id) => Some(id),
            _ => None,
        };
        (self.token, receipt)
    }

    pub fn element_id(&self) -> ElementId {
        SharedString::from(format!("outgoing-{}", hex::encode(self.token))).into()
    }

    fn failure(
        &self,
        chat: &Conversation,
        draft: &Draft,
        cx: &Context<Inbox>,
    ) -> Option<AnyElement> {
        let State::Failed(reason) = self.state else {
            return None;
        };
        let restore = draft.can_restore(cx);
        let id = chat.id.clone();
        let token = self.token;
        Some(
            div()
                .id(self.element_id())
                .flex()
                .items_center()
                .gap_2()
                .text_xs()
                .text_color(cx.theme().danger)
                .child(
                    div().min_w_0().flex_1().child(reason).child(
                        div()
                            .truncate()
                            .text_color(cx.theme().foreground)
                            .child(crate::actions::attention_preview(&self.message.body)),
                    ),
                )
                .child(
                    Button::new("restore-text")
                        .ghost()
                        .xsmall()
                        .label("Restore")
                        .disabled(!restore)
                        .tooltip(if restore {
                            "Move back to the composer without sending"
                        } else {
                            "Finish the current draft first"
                        })
                        .on_click(cx.listener(move |inbox, _, window, cx| {
                            if let Some(draft) = inbox.drafts.get_mut(&id) {
                                draft.restore(token, window, cx);
                                cx.notify();
                            }
                        })),
                )
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::{Inbox, Mode, Page, Request, Status, UNCONFIRMED};
    use crate::{backend::Backend, chat::Message, init, preview};
    use gpui_kit::{AppContext, TestAppContext, base::Root, px, size, test::TestWindowExt};

    #[gpui_kit::test]
    fn enter_shows_pending_before_any_response_and_preserves_the_next_draft(
        cx: &mut TestAppContext,
    ) {
        // A listening socket without a reader holds the lookup open until the test finishes.
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("rpc");
        let _listener = std::os::unix::net::UnixListener::bind(&path).unwrap();
        cx.update(init);
        let mut view = None;
        let handle = cx.open_window(size(px(940.), px(620.)), |window, cx| {
            let inbox = cx.new(|cx| {
                let mut chats = preview::conversations();
                chats[0].id = "aa".into();
                let mut s = Inbox::new(chats, window, cx);
                s.backend = Some(Backend(path));
                s.username = Some("you".into());
                s.selected = Some("aa".into());
                s.status = Status::Ready {
                    thread_offline: false,
                };
                s.history.reset(s.chats[0].messages.len());
                s
            });
            view = Some(inbox.clone());
            Root::new(inbox, window, cx)
        });
        let view = view.unwrap();
        cx.update_window(handle.into(), |_, w, cx| {
            w.render_frame(cx);
            w.click("composer", cx);
            w.input("first", cx);
        })
        .unwrap();
        cx.update_window(handle.into(), |_, w, cx| {
            w.press("enter", cx);
        })
        .unwrap();
        cx.update_window(handle.into(), |_, w, cx| {
            w.render_frame(cx);
            let draft = &view.read(cx).drafts["aa"];
            assert!(w.find(draft.outgoing[0].element_id()).visible());
            assert!(w.try_find("sending").is_none());
            assert!(draft.label().is_none());
            assert!(draft.input.read(cx).value().is_empty());
            assert!(draft.sending.is_some() && !draft.readonly());
            assert_eq!(draft.outgoing[0].message.body, "first");
            assert_eq!(view.read(cx).chats[0].messages.len(), 5);
            w.input("second", cx);
        })
        .unwrap();
        cx.update_window(handle.into(), |_, w, cx| {
            let row = view.read(cx).drafts["aa"].outgoing[0].element_id();
            view.update(cx, |s, cx| {
                let token = s.drafts["aa"].outgoing[0].token;
                let draft = s.drafts.get_mut("aa").unwrap();
                draft.finish_text(token, Ok(Page::Sent(6)));
                assert_eq!(draft.input.read(cx).value(), "second");
                draft.reconcile_text(&s.chats[0], Some("you"), 5);
                assert_eq!(draft.outgoing.len(), 1);
                draft.reconcile_text(&s.chats[0], Some("you"), 6);
                assert!(draft.outgoing.is_empty());
                cx.notify();
            });
            w.render_frame(cx);
            assert!(w.try_find(row).is_none());
            w.press("enter", cx);
        })
        .unwrap();
        // The second message echoes before its receipt. Typing and staging
        // the next draft must still work while the socket is blocked.
        cx.update_window(handle.into(), |_, w, cx| {
            view.update(cx, |s, cx| {
                let token = s.drafts["aa"].outgoing[0].token;
                let mut echo = Message {
                    id: 7,
                    author: "you".into(),
                    body: "second".into(),
                    ..Default::default()
                };
                echo.meta.outbox = Some(token);
                s.chats[0].messages.push(echo);
                s.reconcile_outgoing();
                assert!(!s.drafts["aa"].readonly());
                assert!(!s.drafts["aa"].has_outgoing());
                cx.notify();
            });
            w.render_frame(cx);
            w.input("third", cx);
            assert_eq!(view.read(cx).drafts["aa"].input.read(cx).value(), "third");
        })
        .unwrap();
        cx.update_window(handle.into(), |_, _, cx| {
            assert!(view.read(cx).drafts["aa"].waiting_to_send());
            let file = dir.path().join("notes.txt");
            std::fs::write(&file, "notes").unwrap();
            view.update(cx, |s, cx| {
                s.stage_files("aa", vec![file], cx);
                assert!(!s.drafts["aa"].files.empty());
            });
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn consecutive_text_keeps_its_position_through_delay_and_confirmation(cx: &mut TestAppContext) {
        use std::time::Duration;
        cx.update(init);
        let mut view = None;
        let handle = cx.open_window(size(px(830.), px(620.)), |w, cx| {
            let inbox = cx.new(|cx| {
                let mut chats = preview::conversations();
                chats[0].id = "aa".into();
                let mut s = Inbox::new(chats, w, cx);
                s.backend = Some(Backend("unused".into()));
                s.username = Some("you".into());
                s.selected = Some("aa".into());
                s.status = Status::Ready {
                    thread_offline: false,
                };
                s.settings.font_size = 12;
                s.settings.compact = true;
                s.history.reset(5);
                s
            });
            view = Some(inbox.clone());
            Root::new(inbox, w, cx)
        });
        let view = view.unwrap();
        cx.update_window(handle.into(), |_, w, cx| {
            w.render_frame(cx);
            view.update(cx, |s, cx| {
                let d = s.drafts.get_mut("aa").unwrap();
                d.begin_text(
                    &Request::Send {
                        id: "aa".into(),
                        body: "and another **message**".into(),
                        outbox: [1; 8],
                    },
                    Some("you"),
                    w,
                    cx,
                );
                let local = &d.outgoing[0].message;
                let last = s.chats[0].messages.last_mut().unwrap();
                last.author = local.author.clone();
                last.timestamp = local.timestamp - 1000;
                last.day = local.day.clone();
                s.jump_latest(cx);
            });
        })
        .unwrap();
        let (row, previous, pending) = cx
            .update_window(handle.into(), |_, w, cx| {
                w.render_frame(cx);
                let row = view.read(cx).drafts["aa"].outgoing[0].element_id();
                assert!(w.within(row.clone()).try_find("message-actions").is_none());
                assert!(
                    w.within(row.clone())
                        .try_find(("sender-name", 0usize))
                        .is_none()
                );
                let pending = w.find(row.clone()).bounds();
                (row, w.find(("message", 5usize)).bounds(), pending)
            })
            .unwrap();
        cx.executor().advance_clock(Duration::from_millis(900));
        cx.run_until_parked();
        cx.update_window(handle.into(), |_, w, cx| {
            w.render_frame(cx);
            assert!(w.try_find("sending").is_none());
            assert_eq!(view.read(cx).drafts["aa"].label(), None);
        })
        .unwrap();
        cx.executor().advance_clock(Duration::from_millis(200));
        cx.run_until_parked();
        cx.update_window(handle.into(), |_, w, cx| {
            w.render_frame(cx);
            assert!(w.find("sending").visible());
            assert_eq!(view.read(cx).drafts["aa"].label(), Some("Sending…"));
            assert_eq!(w.find(row.clone()).bounds(), pending);
            view.update(cx, |s, cx| {
                let d = s.drafts.get_mut("aa").unwrap();
                d.finish_text(d.outgoing[0].token, Ok(Page::Sent(6)));
                cx.notify();
            });
            w.render_frame(cx);
            assert!(w.try_find("sending").is_none());
            assert_eq!(w.find(row.clone()).bounds(), pending);
            view.update(cx, |s, cx| {
                let mut messages = std::mem::take(&mut s.chats[0].messages);
                let local = &s.drafts["aa"].outgoing[0].message;
                messages.push(Message {
                    id: 6,
                    body: local.body.clone(),
                    author: "you".into(),
                    day: local.day.clone(),
                    timestamp: local.timestamp,
                    meta: crate::actions::Meta {
                        text: true,
                        ..Default::default()
                    },
                    ..Default::default()
                });
                s.accept_history(
                    crate::chat::ThreadPage {
                        messages,
                        newest: 6,
                        events: 6,
                        next: None,
                        offline: false,
                    },
                    cx,
                );
                cx.notify();
            });
            w.render_frame(cx);
            assert!(w.try_find(row).is_none());
            assert_eq!(w.find(("message", 5usize)).bounds(), previous);
            assert_eq!(w.find(("message", 6usize)).bounds(), pending);
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn refresh_keeps_scroll_offset_in_a_long_local_post(cx: &mut TestAppContext) {
        cx.update(init);
        cx.open_window(size(px(940.), px(620.)), |w, cx| {
            let view = cx.new(|cx| {
                let mut s = Inbox::new(preview::conversations(), w, cx);
                s.selected = Some("api".into());
                s.draft("api", w, cx);
                let d = s.drafts.get_mut("api").unwrap();
                let request = Request::Send {
                    id: "api".into(),
                    body: "long line\n".repeat(100),
                    outbox: [1; 8],
                };
                d.begin_text(&request, Some("you"), w, cx);
                s.history.reset(6);
                s.history.scroll_to(gpui_kit::ListOffset {
                    item_ix: 5,
                    offset_in_item: px(72.),
                });
                for confirmed in [false, true] {
                    let mut messages = preview::conversations().remove(0).messages;
                    if confirmed {
                        s.drafts
                            .get_mut("api")
                            .unwrap()
                            .finish_text([1; 8], Ok(Page::Sent(6)));
                        messages.push(Message {
                            id: 6,
                            author: "you".into(),
                            body: "long line\n".repeat(100),
                            ..Default::default()
                        });
                    }
                    s.accept_history(
                        crate::chat::ThreadPage {
                            newest: messages.len() as u32,
                            events: messages.len(),
                            messages,
                            next: None,
                            offline: false,
                        },
                        cx,
                    );
                    let top = s.history.logical_scroll_top();
                    assert_eq!(top.item_ix, 5);
                    assert_eq!(top.offset_in_item, px(72.));
                }
                s
            });
            Root::new(view, w, cx)
        });
    }

    #[gpui_kit::test]
    fn a_failed_draft_does_not_cover_the_next_send(cx: &mut TestAppContext) {
        cx.update(init);
        let mut entity = None;
        let handle = cx.open_window(size(px(800.), px(440.)), |w, cx| {
            let view = cx.new(|cx| {
                let mut s = Inbox::new(preview::conversations(), w, cx);
                s.backend = Some(Backend("unused".into()));
                s.selected = Some("api".into());
                s.history.reset(5);
                s.status = Status::Ready {
                    thread_offline: false,
                };
                s.draft("api", w, cx);
                let d = s.drafts.get_mut("api").unwrap();
                for n in 1..=3 {
                    let request = Request::Send {
                        id: "api".into(),
                        body: if n == 1 {
                            "first\n".repeat(100)
                        } else {
                            n.to_string()
                        },
                        outbox: [n; 8],
                    };
                    d.begin_text(&request, Some("you"), w, cx);
                    if n < 3 {
                        d.finish_text([n; 8], Err("Offline"));
                    }
                }
                assert_eq!(d.timeline_rows().count(), 1);
                assert_eq!(d.timeline_rows().next().unwrap().message.body, "3");

                assert_eq!(d.failed_text(), Some("Offline"));
                s
            });
            entity = Some(view.clone());
            Root::new(view, w, cx)
        });
        let view = entity.unwrap();
        cx.update_window(handle.into(), |_, w, cx| {
            w.render_frame(cx);
            let d = &view.read(cx).drafts["api"];
            assert!(w.find(d.outgoing[2].element_id()).visible());
            assert!(w.find("failed-sends").bounds().size.height <= px(112.));
            w.within(d.outgoing[0].element_id())
                .click("restore-text", cx);
            assert_eq!(
                view.read(cx).drafts["api"].input.read(cx).value().as_ref(),
                "first\n".repeat(100)
            );
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn switching_chats_keeps_a_send_before_its_indicator_appears(cx: &mut TestAppContext) {
        cx.update(init);
        cx.open_window(size(px(940.), px(620.)), |w, cx| {
            let view = cx.new(|cx| {
                let mut s = Inbox::new(preview::conversations(), w, cx);
                s.draft("api", w, cx);
                let d = s.drafts.get_mut("api").unwrap();
                d.begin_text(
                    &Request::Send {
                        id: "api".into(),
                        outbox: [1; 8],
                        body: "test".into(),
                    },
                    Some("you"),
                    w,
                    cx,
                );
                assert_eq!(d.label(), None);
                s.open("builds".into(), cx);
                assert!(s.drafts["api"].has_outgoing());
                s
            });
            Root::new(view, w, cx)
        });
    }

    #[gpui_kit::test]
    fn only_own_matching_echo_settles_a_lost_or_late_receipt(cx: &mut TestAppContext) {
        cx.update(init);
        cx.open_window(size(px(940.), px(620.)), |w, cx| {
            let view = cx.new(|cx| {
                let mut s = Inbox::new(preview::conversations(), w, cx);
                s.draft("api", w, cx);
                let d = s.drafts.get_mut("api").unwrap();
                let chat = &mut s.chats[0];
                for (n, early) in [(1, true), (2, false)] {
                    let token = [n; 8];
                    d.begin_text(
                        &Request::Send {
                            id: "api".into(),
                            body: "yes".into(),
                            outbox: token,
                        },
                        Some("you"),
                        w,
                        cx,
                    );
                    if !early {
                        d.finish_text(token, Err(UNCONFIRMED));
                    }
                    let mut msg = Message {
                        author: "you".into(),
                        body: "yes".into(),
                        ..Default::default()
                    };
                    msg.meta.outbox = Some([0; 8]);
                    chat.messages.push(msg);
                    d.reconcile_text(chat, Some("you"), 7);
                    assert_eq!(d.outgoing.len(), 1);
                    chat.messages.last_mut().unwrap().meta.outbox = Some(token);
                    d.reconcile_text(chat, Some("someone_else"), 7);
                    assert_eq!(d.outgoing.len(), 1);
                    d.reconcile_text(chat, Some("you"), 7);
                    if early {
                        d.finish_text(token, Err(UNCONFIRMED));
                    }
                    assert!(d.outgoing.is_empty() && d.label().is_none());
                }
                s
            });
            Root::new(view, w, cx)
        });
    }

    #[gpui_kit::test]
    fn restoring_failed_reply_requires_empty_composer_and_keeps_target(cx: &mut TestAppContext) {
        cx.update(init);
        cx.open_window(size(px(940.), px(620.)), |w, cx| {
            let view = cx.new(|cx| {
                let mut s = Inbox::new(preview::conversations(), w, cx);
                s.backend = Some(Backend("unused".into()));
                s.status = Status::Ready {
                    thread_offline: false,
                };
                s.selected = Some("api".into());
                s.draft("api", w, cx);
                assert!(s.choose("api", 5, cx));
                s.set_mode("api", Some(Mode::Reply), w, cx);
                let d = s.drafts.get_mut("api").unwrap();
                let request = d
                    .target
                    .as_ref()
                    .unwrap()
                    .request("api", "yes".into())
                    .unwrap();
                let token = d.begin_text(&request, Some("you"), w, cx).unwrap();
                assert!(d.target.is_none());
                d.finish_text(token, Err("Keybase is offline."));
                assert_eq!(d.label(), Some("Not sent"));
                assert!(s.has_unsent_drafts(cx));
                let d = s.drafts.get_mut("api").unwrap();
                d.replace("next", w, cx);
                d.restore(token, w, cx);
                assert_eq!(d.input.read(cx).value(), "next");
                d.replace("", w, cx);
                d.restore(token, w, cx);
                assert_eq!(d.input.read(cx).value(), "yes");
                assert!(d.target.as_ref().unwrap().is_message(5));
                assert_eq!(d.label(), Some("Reply"));
                assert!(d.outgoing.is_empty() && d.sending.is_none());
                s
            });
            Root::new(view, w, cx)
        });
    }
}
