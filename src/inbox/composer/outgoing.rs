//! Local text rows live outside the server history and its read cursor.
use super::*;
use crate::inbox::history;
use crate::{actions::Action, chat::OutboxId};

enum State {
    Sending,
    Sent(u32),
    Failed(&'static str),
}

pub(super) struct Outgoing {
    token: OutboxId,
    body: SharedString,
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
        window: &mut Window,
        cx: &mut App,
    ) -> Option<OutboxId> {
        let (token, body) = match request {
            Request::Send { outbox, body, .. }
            | Request::Action {
                action: Action::Reply(_, body, outbox),
                ..
            } => (*outbox, body),
            _ => return None,
        };
        self.outgoing.push(Outgoing {
            token,
            body: body.clone().into(),
            reply: self.target.take(),
            state: State::Sending,
        });
        self.outgoing_scroll.scroll_to_bottom();
        self.replace("", window, cx);
        Some(token)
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
            State::Sending | State::Failed(UNCONFIRMED) => !chat.messages.iter().any(|msg| {
                msg.meta.outbox == Some(row.token)
                    && me.is_some_and(|name| {
                        name.eq_ignore_ascii_case(history::username(&msg.author))
                    })
            }),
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
            self.replace(&row.body, window, cx);
            self.input.read(cx).focus_handle(cx).focus(window, cx);
        }
    }

    pub(in crate::inbox) fn outgoing_rows(
        &self,
        chat: &Conversation,
        inbox: &Inbox,
        cx: &Context<Inbox>,
    ) -> Option<impl IntoElement + use<>> {
        if self.outgoing.is_empty() {
            return None;
        }
        let theme = cx.theme();
        let me = inbox.username.as_deref().unwrap_or("You");
        let colors = history::OWN[usize::from(theme.mode.is_dark())];
        let compact = inbox.settings.compact;
        let restore = self.can_restore(cx);
        let rows = self.outgoing.iter().map(|row| {
            let (label, color) = match row.state {
                State::Sending => ("Sending…", theme.muted_foreground),
                State::Sent(_) => ("Sent", theme.muted_foreground),
                State::Failed(UNCONFIRMED) => ("Unconfirmed", theme.danger),
                State::Failed(_) => ("Not sent", theme.danger),
            };
            let token = row.token;
            let id = chat.id.clone();
            let header = div()
                .flex()
                .items_center()
                .gap_2()
                .child(
                    div()
                        .font_weight(FontWeight::BOLD)
                        .text_color(rgb(colors.0))
                        .truncate()
                        .child(me.to_owned()),
                )
                .child(div().flex_1())
                .child(
                    div()
                        .flex_shrink_0()
                        .text_xs()
                        .text_color(color)
                        .child(label),
                )
                .when(matches!(row.state, State::Failed(_)), |line| {
                    line.child(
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
                });
            let content = div()
                .flex_1()
                .min_w_0()
                .child(header)
                .when_some(row.reply.as_ref(), |body, target| {
                    body.child(
                        div()
                            .text_xs()
                            .truncate()
                            .text_color(theme.muted_foreground)
                            .child(target.label.clone()),
                    )
                })
                .when_some(
                    match row.state {
                        State::Failed(reason) => Some(reason),
                        _ => None,
                    },
                    |body, reason| {
                        body.child(div().text_xs().text_color(theme.danger).child(reason))
                    },
                )
                .child(
                    div()
                        .line_clamp(3)
                        .overflow_hidden()
                        .child(row.body.clone()),
                );
            div()
                .id(SharedString::from(format!(
                    "outgoing-{}",
                    hex::encode(token)
                )))
                .test_support()
                .aria_label(format!("{label} · {}", row.body))
                .w_full()
                .flex()
                .items_start()
                .gap(px(if compact { 8. } else { 12. }))
                .pl(px(if compact { 12. } else { 16. }))
                .pr_4()
                .py_1()
                .text_size(inbox.settings.message_size())
                .when_some(inbox.username.as_deref(), |line, name| {
                    line.child(inbox.message_badge(name, colors, cx))
                })
                .child(content)
        });
        Some(
            div()
                .id("outgoing")
                .test_support()
                .max_h(rems(10.))
                .overflow_y_scroll()
                .track_scroll(&self.outgoing_scroll)
                .children(rows),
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
                let mut s = Inbox::new(preview::conversations(), window, cx);
                s.backend = Some(Backend(path));
                s.username = Some("you".into());
                s.selected = Some("api".into());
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
            assert!(w.find("outgoing").visible());
            let draft = &view.read(cx).drafts["api"];
            assert!(draft.input.read(cx).value().is_empty());
            assert!(draft.sending.is_some() && !draft.readonly());
            assert_eq!(draft.outgoing[0].body, "first");
            assert_eq!(view.read(cx).chats[0].messages.len(), 5);
            w.input("second", cx);
        })
        .unwrap();
        cx.update_window(handle.into(), |_, w, cx| {
            view.update(cx, |s, cx| {
                let token = s.drafts["api"].outgoing[0].token;
                let draft = s.drafts.get_mut("api").unwrap();
                draft.finish_text(token, Ok(Page::Sent(6)));
                assert_eq!(draft.input.read(cx).value(), "second");
                draft.reconcile_text(&s.chats[0], Some("you"), 5);
                assert_eq!(draft.outgoing.len(), 1);
                draft.reconcile_text(&s.chats[0], Some("you"), 6);
                assert!(draft.outgoing.is_empty());
                cx.notify();
            });
            w.render_frame(cx);
            assert!(w.try_find("outgoing").is_none());
            w.press("enter", cx);
        })
        .unwrap();
        // The second message echoes before its receipt. Typing and staging
        // the next draft must still work while the socket is blocked.
        cx.update_window(handle.into(), |_, w, cx| {
            view.update(cx, |s, cx| {
                let token = s.drafts["api"].outgoing[0].token;
                let mut echo = Message {
                    id: 7,
                    author: "you".into(),
                    body: "second".into(),
                    ..Default::default()
                };
                echo.meta.outbox = Some(token);
                s.chats[0].messages.push(echo);
                s.reconcile_outgoing();
                assert!(!s.drafts["api"].readonly());
                assert!(!s.drafts["api"].has_outgoing());
                cx.notify();
            });
            w.render_frame(cx);
            w.input("third", cx);
            assert_eq!(view.read(cx).drafts["api"].input.read(cx).value(), "third");
            let file = dir.path().join("notes.txt");
            std::fs::write(&file, "notes").unwrap();
            view.update(cx, |s, cx| {
                s.stage_files("api", vec![file], cx);
                assert!(!s.drafts["api"].files.empty());
            });
        })
        .unwrap();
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
                let token = d.begin_text(&request, w, cx).unwrap();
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
