mod emoji;
mod files;
mod outgoing;
use super::{
    Inbox, Status,
    actions::{Mode, Target},
};
use crate::{
    chat::{Conversation, Page, Request, UNCONFIRMED},
    timing::Sample,
    worker::Pending,
};
use gpui_kit::{
    component::{
        ActiveTheme, Disableable, Sizable,
        button::{Button, ButtonVariants},
        input::{InputEvent, Textarea, TextareaState},
    },
    prelude::*,
    *,
};

pub(super) struct Sending {
    _task: Pending,
    text: bool,
}

pub(super) struct Draft {
    pub(super) input: Entity<TextareaState>,
    _submit: Subscription,
    _caret: Subscription,
    completion: Option<emoji::Completion>,
    enter_sends: bool,
    pub(super) sending: Option<Sending>,
    outgoing: Vec<outgoing::Outgoing>,
    pub(super) target: Option<Target>,
    failure: Option<&'static str>,
    action_failure: Option<&'static str>,
    files: files::Files,
    has_text: bool,
    slash: bool,
    last_len: usize,
}

impl Draft {
    pub(super) fn discard_files(&mut self) {
        self.files = Default::default();
    }

    pub(super) fn has_completion(&self) -> bool {
        self.completion.is_some()
    }

    pub(super) fn composing_response(&self) -> bool {
        matches!(
            self.target.as_ref().map(|t| t.mode),
            Some(Mode::Reply | Mode::Edit)
        )
    }

    fn editing(&self) -> bool {
        matches!(self.target.as_ref().map(|t| t.mode), Some(Mode::Edit))
    }

    pub(super) fn label(&self) -> Option<&'static str> {
        if self.readonly() || self.slow_text() {
            Some("Sending…")
        } else if let Some(reason) = self.failure.or_else(|| self.failed_text()) {
            Some(if reason == UNCONFIRMED {
                "Unconfirmed"
            } else {
                "Not sent"
            })
        } else if self.editing() {
            Some("Editing")
        } else if self.composing_response() {
            Some("Reply")
        } else if self.has_text || !self.files.empty() {
            Some("Draft")
        } else if self.action_failure.is_some() {
            Some("Check action")
        } else {
            None
        }
    }

    fn update_flags(&mut self, text: &str) -> bool {
        let has_text = !text.trim().is_empty();
        let slash = crate::rpc::is_slash_command(text);
        let changed = self.has_text != has_text || self.slash != slash;
        self.has_text = has_text;
        self.slash = slash;
        if !has_text && self.files.empty() {
            self.failure = None;
        }
        changed
    }

    // GPUI suppresses Change events for programmatic replacements.
    pub(super) fn replace(&mut self, text: &str, window: &mut Window, cx: &mut App) {
        self.completion = None;
        self.last_len = text.len();
        self.update_flags(text);
        self.input
            .update(cx, |input, cx| input.set_value(text.to_owned(), window, cx));
    }

    fn readonly(&self) -> bool {
        self.sending.as_ref().is_some_and(|send| !send.text)
    }

    pub(super) fn insert_text(&mut self, text: &str, window: &mut Window, cx: &mut App) {
        if self.readonly() || self.input.read(cx).is_composing() {
            return;
        }
        self.completion = None;
        self.input
            .update(cx, |input, cx| input.replace(text, window, cx));
        let value = self.input.read(cx).value();
        self.last_len = value.len();
        self.update_flags(&value);
    }

    fn finish(
        &mut self,
        sent_body: Option<&str>,
        result: Result<Page, &'static str>,
        window: &mut Window,
        cx: &mut App,
    ) {
        self.sending = None;
        let failure = match result {
            Ok(Page::Sent(_)) => None,
            Err(reason) => Some(reason),
            _ => unreachable!("expected a send result"),
        };
        let Some(body) = sent_body else {
            self.action_failure = failure;
            return;
        };
        self.failure = failure;
        if self.failure.is_none() && self.input.read(cx).value().as_ref() == body {
            self.target = None;
            self.replace("", window, cx);
        }
    }
}

impl Inbox {
    pub(super) fn draft(
        &mut self,
        id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> &Draft {
        let enter_sends = self.settings.enter_sends;
        let draft = self.drafts.entry(id.to_owned()).or_insert_with(|| {
            let input = cx.new(|cx| {
                TextareaState::new(window, cx)
                    .auto_grow(1, 6)
                    .submit_on_enter(enter_sends)
                    .placeholder("Write a message…")
            });
            let id = id.to_owned();
            let chat = id.clone();
            let caret = cx.observe(&input, move |s, input, cx| {
                if let Some(draft) = s.drafts.get_mut(&chat)
                    && draft
                        .completion
                        .as_ref()
                        .is_some_and(|list| !list.at_caret(input.read(cx)))
                {
                    draft.completion = None;
                    cx.notify();
                }
            });
            let submit =
                cx.subscribe_in(
                    &input,
                    window,
                    move |inbox, input, event, window, cx| match event {
                        InputEvent::PressEnter { secondary, shift }
                            if *secondary || (inbox.settings.enter_sends && !shift) =>
                        {
                            inbox.send(&id, window, cx)
                        }
                        InputEvent::Change => {
                            let (focused, readonly, grew_by_one) = {
                                let Some(draft) = inbox.drafts.get_mut(&id) else {
                                    return;
                                };
                                if let Some(target) = &mut draft.target {
                                    target.confirm_discard = false;
                                }
                                let state = input.read(cx);
                                let len = state.value().len();
                                let grew = len == draft.last_len + 1;
                                draft.last_len = len;
                                (
                                    state.focus_handle(cx).is_focused(window),
                                    draft.readonly(),
                                    grew,
                                )
                            };
                            let state = input.read(cx);
                            let text = state.value();
                            if focused
                                && !readonly
                                && grew_by_one
                                && !state.is_composing()
                                && state.selected_range().is_empty()
                                && state.selections().len() == 1
                                && let Some((range, glyph)) =
                                    emoji::closed_shortcode(&text, state.cursor())
                            {
                                let draft = inbox.drafts.get_mut(&id).unwrap();
                                draft
                                    .input
                                    .update(cx, |input, cx| input.set_selected_range(range, cx));
                                draft.insert_text(glyph, window, cx);
                                cx.notify();
                                return;
                            }
                            let next = if focused && !readonly {
                                emoji::Completion::new(state, &text, inbox, &id)
                            } else {
                                None
                            };
                            inbox.emojis.complete_on_load = focused
                                && !readonly
                                && emoji::shortcode(&text, state.cursor()).is_some();
                            if inbox.emojis.complete_on_load {
                                inbox.ensure_catalog(&id, window, cx);
                            }
                            let draft = inbox.drafts.get_mut(&id).unwrap();
                            let was_open = draft.completion.is_some();
                            draft.completion = next;
                            if draft.update_flags(&text) || was_open || draft.completion.is_some() {
                                cx.notify();
                            }
                        }
                        InputEvent::Blur => {
                            inbox.emojis.complete_on_load = false;
                            if let Some(draft) = inbox.drafts.get_mut(&id)
                                && draft.completion.take().is_some()
                            {
                                cx.notify();
                            }
                        }
                        _ => {}
                    },
                );
            Draft {
                input,
                _submit: submit,
                _caret: caret,
                completion: None,
                enter_sends,
                sending: None,
                outgoing: Vec::new(),
                target: None,
                failure: None,
                action_failure: None,
                files: Default::default(),
                has_text: false,
                slash: false,
                last_len: 0,
            }
        });
        if draft.enter_sends != enter_sends {
            draft.enter_sends = enter_sends;
            draft.input.update(cx, |input, cx| {
                input.set_submit_on_enter(enter_sends, cx);
            });
        }
        draft
    }

    // A file draft and a message action cannot share a send target.
    pub(super) fn can_act(&self, id: &str, draft: &Draft) -> bool {
        self.ready_to_post(id, draft) && draft.files.empty()
    }

    fn ready_to_post(&self, id: &str, draft: &Draft) -> bool {
        matches!(
            self.status,
            Status::Ready {
                thread_offline: false
            }
        ) && !self.inbox_offline
            && self.selected.as_deref() == Some(id)
            && self.has_composer()
            && draft.sending.is_none()
            && draft.files.staging.is_none()
    }

    fn can_send(&self, id: &str, draft: &Draft) -> bool {
        self.ready_to_post(id, draft)
            && (draft.files.error.is_none() || draft.composing_response())
            && (draft.target.is_none() || (draft.files.empty() && draft.composing_response()))
            && (draft.has_text || !draft.files.empty())
            && (!draft.slash || draft.editing() || !draft.files.empty())
    }

    fn send(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(draft) = self.drafts.get(id) else {
            return;
        };
        if !self.can_send(id, draft) {
            return;
        }
        let body = draft.input.read(cx).value();
        if !draft.files.empty() {
            // Only the first file in a gallery batch carries a caption; retrying a
            // later file must not attach newly typed text or split the gallery.
            let title = if draft.files.mid_batch() {
                SharedString::default()
            } else {
                body
            };
            self.upload_next(id, title, window, cx);
            return;
        }
        if body.trim().is_empty() {
            return;
        }
        let request = if let Some(target) = &draft.target {
            let Some(request) = target.request(id, body.to_string()) else {
                return;
            };
            request
        } else {
            Request::Send {
                outbox: rand::random(),
                id: id.to_owned(),
                body: body.to_string(),
            }
        };
        self.dispatch(id, request, Some(body), window, cx);
    }

    pub(super) fn dispatch(
        &mut self,
        id: &str,
        request: Request,
        body: Option<SharedString>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let uploading = matches!(request, Request::Upload { .. });
        let sample = Sample::start(&request);
        let draft = self.drafts.get_mut(id).unwrap();
        let id = id.to_owned();
        if body.is_some() {
            draft.failure = None;
            draft.files.error = None;
        } else {
            draft.action_failure = None;
        }
        let text = draft.begin_text(&request, self.username.as_deref(), window, cx);
        let backend = self.backend.clone().expect("live composer");
        let task = Pending::start(
            cx,
            |tx| async move {
                let _ = tx.try_send(backend.request(request, sample).await);
            },
            |rx, cx| {
                cx.spawn_in(window, async move |this, cx| {
                    if let Ok((result, sample)) = rx.recv().await {
                        let _ = this.update_in(cx, |inbox, window, cx| {
                            inbox.samples.extend(sample);
                            let draft = inbox.drafts.get_mut(&id).unwrap();
                            let confirmed = uploading && matches!(result, Ok(Page::Sent(_)));
                            if let Some(token) = text {
                                draft.finish_text(token, result);
                            } else {
                                draft.finish(body.as_deref(), result, window, cx);
                            }
                            if confirmed && draft.files.confirm_first(cx) {
                                // Only the first file carries the caption. A successful post
                                // advances this draft even if another chat is now selected.
                                inbox.upload_next(&id, "".into(), window, cx);
                                return;
                            }
                            if text.is_some() && inbox.selected.as_ref() == Some(&id) {
                                inbox.reconcile_outgoing();
                            }
                            // A lost reply does not mean the service rejected the send.
                            inbox.reload(inbox.selected.as_ref() == Some(&id), cx);
                            cx.notify();
                        });
                    }
                })
            },
        );
        draft.completion = None;
        draft.sending = Some(Sending {
            _task: task,
            text: text.is_some(),
        });
        if text.is_some() {
            self.jump_latest(cx);
        }
        cx.notify();
    }

    pub(super) fn has_pending_send(&self) -> bool {
        self.drafts.values().any(|draft| draft.sending.is_some()) || self.reactions.has_pending()
    }

    pub(super) fn has_unsent_drafts(&self, cx: &App) -> bool {
        self.drafts.values().any(|draft| {
            !draft.input.read(cx).value().trim().is_empty()
                || !draft.files.empty()
                || draft.failed_text().is_some()
        })
    }

    pub fn can_close(&mut self, cx: &mut Context<Self>) -> bool {
        if self.has_pending_send() || self.has_unsent_drafts(cx) {
            self.confirm_quit = true;
            cx.notify();
            return false;
        }
        self.confirm_quit = false;
        self.save_session();
        true
    }

    pub(super) fn quit_notice(&self, window: &Window, cx: &Context<Self>) -> impl IntoElement {
        let notice = if self.has_pending_send() {
            "A send was pending. Quitting can interrupt delivery and discards drafts."
        } else {
            "You have unsent drafts. Quitting discards them."
        };
        let mac_inset = cfg!(target_os = "macos") && !window.is_fullscreen();
        div()
            .flex()
            .items_center()
            .gap_2()
            .p_2()
            .when(mac_inset, |el| el.pl(px(82.)))
            .bg(cx.theme().muted)
            .border_b_1()
            .border_color(cx.theme().border)
            .child(
                self.titlebar_drag(div().id("quit-notice-drag").flex_1().min_w_0(), cx)
                    .child(notice),
            )
            .child(
                Button::new("stay")
                    .label("Stay")
                    .on_click(cx.listener(|inbox, _, _, cx| {
                        inbox.confirm_quit = false;
                        cx.notify();
                    })),
            )
            .child(
                Button::new("quit-now")
                    .label("Quit anyway")
                    .on_click(cx.listener(|inbox, _, _, cx| {
                        inbox.save_session();
                        cx.quit();
                    })),
            )
    }

    pub(super) fn composer(
        &self,
        chat: &Conversation,
        draft: &Draft,
        window: &Window,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let theme = cx.theme();
        let focused = draft.input.read(cx).focus_handle(cx).is_focused(window);
        let id = chat.id.clone();
        let sending = draft.readonly();
        let paste_chat = chat.id.clone();
        let edit_chat = chat.id.clone();
        let view = cx.weak_entity();
        let send_hint = if draft.waiting_to_send() {
            "Waiting for previous send…"
        } else if draft.slow_text() {
            "Sending…"
        } else if self.settings.enter_sends {
            "↵ Send · ⇧↵ Newline"
        } else if cfg!(target_os = "macos") {
            "⌘↵ Send"
        } else {
            "Ctrl+↵ Send"
        };
        let button = Button::new("send")
            .primary()
            .small()
            .label(if sending {
                "Sending…"
            } else if draft.editing() {
                "Save edit"
            } else {
                "Send"
            })
            .disabled(!self.can_send(&id, draft))
            .on_click(cx.listener(move |inbox, _, window, cx| inbox.send(&id, window, cx)));
        let mut banners: Vec<AnyElement> = Vec::new();
        banners.extend(draft.failed_rows(chat, cx));
        if let Some(tray) = self.file_tray(chat, draft, cx) {
            banners.push(tray.into_any_element());
        }
        if let Some(target) = draft.target.as_ref() {
            banners.push(
                self.action_panel(chat, draft, target, cx)
                    .into_any_element(),
            );
        }
        if draft.slash && !draft.editing() && draft.files.empty() {
            banners.push(
                div()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child("Keybase runs slash commands. Add a leading space to send this as text.")
                    .into_any_element(),
            );
        }
        if let Some(reason) = draft
            .action_failure
            .or_else(|| self.reactions.failed(&chat.id))
        {
            let id = chat.id.clone();
            let notice = if reason == UNCONFIRMED {
                "Action unconfirmed. Check the chat before trying again.".to_owned()
            } else {
                format!("Message action failed. {reason}")
            };
            banners.push(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .flex_1()
                            .text_sm()
                            .text_color(theme.danger)
                            .child(notice),
                    )
                    .child(
                        Button::new("dismiss-action-error")
                            .small()
                            .ghost()
                            .label("Dismiss")
                            .on_click(cx.listener(move |inbox, _, _, cx| {
                                if let Some(draft) = inbox.drafts.get_mut(&id) {
                                    draft.action_failure = None;
                                }
                                inbox.reactions.clear_failure(&id);
                                cx.notify();
                            })),
                    )
                    .into_any_element(),
            );
        }
        if let Some(reason) = draft.failure {
            banners.push(
                div()
                    .text_sm()
                    .text_color(theme.danger)
                    .child(reason)
                    .into_any_element(),
            );
        }
        div()
            .flex()
            .flex_col()
            .flex_shrink_0()
            .border_t_1()
            .border_color(if focused { theme.ring } else { theme.border })
            .bg(theme.sidebar)
            .when(!banners.is_empty(), |view| {
                view.child(
                    div()
                        .px_3()
                        .pt_1p5()
                        .pb_1()
                        .border_b_1()
                        .border_color(theme.border.opacity(0.6))
                        .flex()
                        .flex_col()
                        .gap_1p5()
                        .children(banners),
                )
            })
            .child(
                div()
                    .flex()
                    .flex_col()
                    .px_2()
                    .pt_1()
                    .pb_1p5()
                    .child(
                        div()
                            .flex()
                            .items_start()
                            .gap_1()
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .pl_1()
                                    .pt(px(5.))
                                    .font_family(theme.mono_font_family.clone())
                                    .text_xs()
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(if focused {
                                        super::Inbox::readable_accent(theme.primary, theme.is_dark())
                                    } else {
                                        theme.muted_foreground
                                    })
                                    .child(">"),
                            )
                            .child(
                                div().flex_1().min_w_0().child(
                                    self.with_completions(
                                        div()
                                            .id("composer")
                                            .test_support()
                                            .min_w_0()
                                            .capture_action(cx.listener(
                                                move |s, _: &gpui_kit::component::input::MoveUp, window, cx| {
                                                    if s.edit_last_own(&edit_chat, window, cx) {
                                                        cx.stop_propagation();
                                                    }
                                                },
                                            ))
                                            .child(
                                                Textarea::new(&draft.input)
                                                    .appearance(false)
                                                    .aria_label("Message")
                                                    .readonly(draft.readonly())
                                                    .on_paste(move |item, _, cx| {
                                                        let Some(files) = files::pasted(item) else {
                                                            return false;
                                                        };
                                                        let _ = view.update(cx, |s, cx| {
                                                            s.stage(&paste_chat, files, cx)
                                                        });
                                                        true
                                                    }),
                                            ),
                                        draft,
                                        cx,
                                    ),
                                ),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap_2()
                            .px_1()
                            .pt_0p5()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_1()
                                    .child(self.attach_button(chat, draft, cx))
                                    .child(self.emoji_button(&chat.id, draft.readonly(), cx)),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .min_w_0()
                                    .child(
                                        super::metadata(cx).min_w_0().truncate().child(send_hint),
                                    )
                                    .child(button),
                            ),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use crate::{chat::Page, inbox::Inbox, init, preview};
    use gpui_kit::{AppContext, TestAppContext, base::Root, px, size, test::TestWindowExt};

    #[gpui_kit::test]
    fn action_errors_are_visible_without_changing_draft_delivery(cx: &mut TestAppContext) {
        cx.update(init);
        let mut entity = None;
        let window = cx.open_window(size(px(940.), px(620.)), |window, cx| {
            let view = cx.new(|cx| {
                let mut inbox = Inbox::new(preview::conversations(), window, cx);
                inbox.selected = Some("api".into());
                inbox.draft("api", window, cx);
                let draft = inbox.drafts.get_mut("api").unwrap();
                draft.replace("pending", window, cx);
                draft.finish(None, Err("Unavailable"), window, cx);
                assert_eq!(draft.label(), Some("Draft"));
                draft.finish(Some("pending"), Err(crate::chat::UNCONFIRMED), window, cx);
                draft.finish(None, Ok(Page::Sent(1)), window, cx);
                assert_eq!(draft.action_failure, None);
                assert_eq!(draft.label(), Some("Unconfirmed"));
                draft.finish(None, Err("Unavailable"), window, cx);
                assert_eq!(draft.action_failure, Some("Unavailable"));
                assert_eq!(draft.label(), Some("Unconfirmed"));
                inbox
            });
            entity = Some(view.clone());
            Root::new(view, window, cx)
        });
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            assert!(window.find("dismiss-action-error").visible());
            window.click("dismiss-action-error", cx);
            let draft = &entity.unwrap().read(cx).drafts["api"];
            assert_eq!(draft.action_failure, None);
            assert_eq!(draft.label(), Some("Unconfirmed"));
            assert_eq!(draft.input.read(cx).value(), "pending");
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn delivery_confirmation_only_clears_the_original_unchanged_text(cx: &mut TestAppContext) {
        cx.update(init);
        cx.open_window(size(px(940.), px(620.)), |window, cx| {
            let view = cx.new(|cx| {
                let mut inbox = Inbox::new(preview::conversations(), window, cx);
                for (id, body) in [("api", "first"), ("builds", "second")] {
                    inbox.draft(id, window, cx).input.update(cx, |input, cx| {
                        input.set_value(body, window, cx);
                    });
                }
                inbox.selected = Some("builds".into());
                let first = inbox.drafts.get_mut("api").unwrap();
                // Toggling a reaction or confirming deletion never consumes the text draft.
                first.finish(None, Ok(Page::Sent(1)), window, cx);
                assert_eq!(first.input.read(cx).value(), "first");
                first.finish(Some("first"), Err("No connection"), window, cx);
                assert_eq!(first.label(), Some("Not sent"));
                first.finish(Some("first"), Err(crate::chat::UNCONFIRMED), window, cx);
                assert_eq!(first.label(), Some("Unconfirmed"));
                assert_eq!(first.input.read(cx).value(), "first");
                first.finish(Some("older"), Ok(Page::Sent(1)), window, cx);
                assert_eq!(first.input.read(cx).value(), "first");
                first.finish(Some("first"), Ok(Page::Sent(1)), window, cx);
                assert!(first.input.read(cx).value().is_empty());
                assert_eq!(inbox.drafts["builds"].input.read(cx).value(), "second");
                inbox
            });
            Root::new(view, window, cx)
        });
    }

    #[gpui_kit::test]
    fn enter_respects_the_preference_in_existing_drafts(cx: &mut TestAppContext) {
        cx.update(init);
        for plain in [true, false] {
            let mut entity = None;
            let handle = cx.open_window(size(px(940.), px(620.)), |window, cx| {
                let view = cx.new(|cx| {
                    let mut inbox = Inbox::new(preview::conversations(), window, cx);
                    inbox.backend = Some(crate::backend::Backend("unused".into()));
                    inbox.status = super::Status::Ready {
                        thread_offline: false,
                    };
                    inbox.selected = Some("api".into());
                    inbox.settings.enter_sends = !plain;
                    inbox.draft("api", window, cx);
                    inbox.settings.enter_sends = plain;
                    inbox
                });
                entity = Some(view.clone());
                Root::new(view, window, cx)
            });
            let view = entity.unwrap();
            cx.update_window(handle.into(), |_, window, cx| {
                window.render_frame(cx);
                window.click("composer", cx);
                window.input("hello", cx);
                window.press("shift-enter", cx);
            })
            .unwrap();
            cx.update_window(handle.into(), |_, window, cx| {
                let draft = &view.read(cx).drafts["api"];
                assert!(draft.sending.is_none() && draft.failure.is_none());
                assert_eq!(draft.input.read(cx).value(), "hello\n");
                window.press("enter", cx);
            })
            .unwrap();
            if !plain {
                cx.update_window(handle.into(), |_, window, cx| {
                    let draft = &view.read(cx).drafts["api"];
                    assert!(draft.sending.is_none() && draft.failure.is_none());
                    assert_eq!(draft.input.read(cx).value(), "hello\n\n");
                    window.press(
                        if cfg!(target_os = "macos") {
                            "cmd-enter"
                        } else {
                            "ctrl-enter"
                        },
                        cx,
                    );
                })
                .unwrap();
            }
            cx.read(|cx| {
                let draft = &view.read(cx).drafts["api"];
                assert!(draft.sending.is_some() || draft.failed_text().is_some());
                assert!(draft.input.read(cx).value().is_empty());
                assert_eq!(draft.outgoing.len(), 1);
            });
        }
    }

    #[gpui_kit::test]
    fn unsent_drafts_require_quit_confirmation(cx: &mut TestAppContext) {
        cx.update(init);
        let mut entity = None;
        let handle = cx.open_window(size(px(940.), px(620.)), |window, cx| {
            let view = cx.new(|cx| {
                let mut inbox = Inbox::new(preview::conversations(), window, cx);
                inbox.backend = Some(crate::backend::Backend("unused".into()));
                inbox.selected = Some("api".into());
                inbox.draft("api", window, cx);
                inbox
            });
            entity = Some(view.clone());
            Root::new(view, window, cx)
        });
        let view = entity.unwrap();
        cx.update_window(handle.into(), |_, window, cx| {
            window.render_frame(cx);
            assert!(view.update(cx, Inbox::can_close));
            assert!(!view.read(cx).confirm_quit);

            window.click("composer", cx);
            window.input("   ", cx);
        })
        .unwrap();
        cx.update_window(handle.into(), |_, window, cx| {
            assert!(view.update(cx, Inbox::can_close));
            assert!(!view.read(cx).confirm_quit);

            window.click("composer", cx);
            window.input("unfinished note", cx);
        })
        .unwrap();
        cx.update_window(handle.into(), |_, window, cx| {
            assert!(!view.update(cx, Inbox::can_close));
            assert!(view.read(cx).confirm_quit);
            window.render_frame(cx);
            assert!(window.find("stay").visible());
            assert!(window.find("quit-now").visible());

            // Clearing the last draft dismisses the stale quit confirmation on render.
            view.update(cx, |inbox, cx| {
                inbox.drafts.get_mut("api").unwrap().replace("", window, cx);
            });
            window.render_frame(cx);
            assert!(!view.read(cx).confirm_quit);
            assert!(view.update(cx, Inbox::can_close));
        })
        .unwrap();
    }
}
