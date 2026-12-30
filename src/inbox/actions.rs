use super::{Draft, Inbox, emoji::Glyph};
use crate::{
    actions::{Action, excerpt},
    chat::{Conversation, Message, Request},
};
use gpui_kit::{
    component::{
        ActiveTheme, Disableable, Icon, IconName, Selectable, Sizable,
        button::{Button, ButtonCustomVariant, ButtonVariants},
    },
    prelude::*,
    *,
};

use super::reactions::{COMMON, Origin, glyph, smile_icon};

const REPLY_SVG: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M10 5 3 12l7 7M3 12h10q8 0 8 8"/></svg>"#;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Mode {
    Choose,
    Reply,
    Edit,
    ConfirmDelete,
}

pub(super) struct Target {
    id: u32,
    pub label: String,
    pub mode: Mode,
    original: Option<String>,
    pub confirm_discard: bool,
}

impl Target {
    pub fn is_message(&self, id: u32) -> bool {
        self.id == id
    }

    pub fn request(&self, id: &str, body: String) -> Option<Request> {
        let action = match self.mode {
            Mode::Reply => Action::Reply(self.id, body, rand::random()),
            Mode::Edit => Action::Edit(self.id, body),
            Mode::Choose | Mode::ConfirmDelete => return None,
        };
        Some(Request::Action {
            id: id.to_owned(),
            action,
        })
    }
}

impl Inbox {
    pub(super) fn is_action_target(&self, chat: &Conversation, msg: &Message) -> bool {
        self.drafts
            .get(&chat.id)
            .and_then(|d| d.target.as_ref())
            .is_some_and(|t| t.is_message(msg.id))
    }

    pub(super) fn can_target(&self, id: &str, mode: Mode) -> bool {
        self.drafts.get(id).is_some_and(|draft| {
            self.can_act(id, draft)
                && match draft.target.as_ref().map(|t| t.mode) {
                    Some(Mode::Edit) => false,
                    Some(Mode::Reply) => mode == Mode::Reply,
                    _ => true,
                }
        })
    }

    fn select_target(&mut self, id: &str, target: u32, mode: Mode, cx: &mut Context<Self>) -> bool {
        if !self.can_target(id, mode) {
            return false;
        }
        let Some(message) = self
            .chat(id)
            .and_then(|c| c.messages.iter().find(|m| m.id == target && m.can_react()))
        else {
            return false;
        };
        let label = excerpt(&message.author, &message.body);
        self.drafts.get_mut(id).unwrap().target = Some(Target {
            id: target,
            label,
            mode,
            original: None,
            confirm_discard: false,
        });
        cx.notify();
        true
    }

    pub(super) fn choose(&mut self, id: &str, target: u32, cx: &mut Context<Self>) -> bool {
        self.select_target(id, target, Mode::Choose, cx)
    }

    pub(super) fn reply_to(
        &mut self,
        id: &str,
        target: u32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.select_target(id, target, Mode::Reply, cx) {
            return false;
        }
        self.timeline.cursor = None;
        self.drafts[id]
            .input
            .read(cx)
            .focus_handle(cx)
            .focus(window, cx);
        true
    }

    pub(super) fn message_actions(
        &self,
        chat: &Conversation,
        msg: &Message,
        icons_only: bool,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let reply = chat.id.clone();
        let react = chat.id.clone();
        let more = chat.id.clone();
        let target = msg.id;
        let theme = cx.theme();
        let can_reply = self.can_target(&reply, Mode::Reply);
        let button = |id| {
            Button::new(id)
                .ghost()
                .small()
                .compact()
                .rounded(px(0.))
                .h_full()
                .when(icons_only, |b| b.flex_1())
        };
        let divider = || div().w(px(1.)).flex_shrink_0().bg(theme.border);
        div()
            .id("message-strip")
            .test_support()
            .size_full()
            .flex()
            .border_1()
            .border_color(theme.input)
            .rounded(px(2.))
            .bg(theme.background)
            .child(
                button("message-reply")
                    .icon(Icon::default().data(REPLY_SVG))
                    .when(!icons_only, |b| b.flex_1().label("Reply"))
                    .custom(
                        ButtonCustomVariant::new(cx)
                            .foreground(Self::readable_accent(theme.primary, theme.is_dark()))
                            .hover(theme.accent)
                            .active(theme.list_active),
                    )
                    .accessibility_label("Reply")
                    .tooltip("Reply · R")
                    .disabled(!can_reply)
                    .on_click(cx.listener(move |s, _, w, cx| {
                        s.reply_to(&reply, target, w, cx);
                    })),
            )
            .child(divider())
            .child(
                button("message-react")
                    .icon(smile_icon())
                    .accessibility_label("Add reaction")
                    .tooltip("Add reaction · E")
                    .disabled(!self.can_react(&react))
                    .on_click(cx.listener(move |s, e: &ClickEvent, w, cx| {
                        s.pick_emoji(&react, Origin::Message(target, e.position()), w, cx);
                    })),
            )
            .child(divider())
            .child(
                button("message-actions")
                    .icon(IconName::Ellipsis)
                    .accessibility_label("More actions")
                    .tooltip("More actions · M")
                    .disabled(!self.can_target(&more, Mode::Choose))
                    .on_click(cx.listener(move |s, _, _, cx| {
                        s.choose(&more, target, cx);
                    })),
            )
    }

    pub(super) fn message_footer(
        &self,
        chat: &Conversation,
        msg: &Message,
        cx: &Context<Self>,
    ) -> Option<Div> {
        if !msg.meta.edited && msg.meta.reactions.is_empty() {
            return None;
        }
        let active = self.can_react(&chat.id);
        let target = msg.id;
        Some(
            div()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .flex()
                .items_center()
                .flex_wrap()
                .gap_1()
                .mt(px(2.))
                .mb_1()
                // Gallery tiles have a footer but no message content.
                .children(self.emoji_loader(msg, cx))
                .children(
                    msg.meta
                        .reactions
                        .iter()
                        .enumerate()
                        .map(|(i, (name, users))| {
                            let custom = self.custom_emoji(&msg.meta, name.trim_matches(':'));
                            let count = users.len();
                            let label = format!("{name} {count}");
                            let mine = self
                                .username
                                .as_deref()
                                .is_some_and(|me| users.iter().any(|u| u.eq_ignore_ascii_case(me)));
                            let id = chat.id.clone();
                            let name = name.clone();
                            Button::new(("reaction", i))
                                .xsmall()
                                .compact()
                                .map(|chip| match custom {
                                    Some(Glyph::Picture(_, image)) => {
                                        chip.accessibility_label(label).child(
                                            div()
                                                .flex()
                                                .items_center()
                                                .gap_1()
                                                .child(
                                                    img(image.clone())
                                                        .object_fit(ObjectFit::Contain)
                                                        .id("custom-emoji")
                                                        .test_support()
                                                        .h(px(16.))
                                                        .max_w(px(48.)),
                                                )
                                                .child(count.to_string()),
                                        )
                                    }
                                    Some(Glyph::Text(text)) => {
                                        chip.label(format!("{text} {count}"))
                                    }
                                    None => chip.label(format!("{} {count}", glyph(&name))),
                                })
                                .selected(mine)
                                .tooltip(format!("Toggle {name} · {}", users.join(", ")))
                                .disabled(!active)
                                .on_click(cx.listener(move |inbox, _, window, cx| {
                                    inbox.send_reaction(&id, target, name.clone(), window, cx);
                                }))
                        }),
                )
                .when(msg.meta.edited, |row| row.child("edited")),
        )
    }

    pub(super) fn perform(
        &mut self,
        id: &str,
        action: Action,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(draft) = self.drafts.get(id) else {
            return;
        };
        if !self.can_act(id, draft) || draft.composing_response() {
            return;
        }
        let request = Request::Action {
            id: id.to_owned(),
            action,
        };
        self.drafts.get_mut(id).unwrap().target = None;
        self.dispatch(id, request, None, window, cx);
    }

    pub(super) fn set_mode(
        &mut self,
        id: &str,
        mode: Option<Mode>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.selected.as_deref() != Some(id) {
            return;
        }
        let Some(draft) = self.drafts.get_mut(id) else {
            return;
        };
        if draft.sending.is_some() {
            return;
        }
        let Some(target) = draft.target.as_ref() else {
            return;
        };
        match mode {
            None => {
                if target.mode == Mode::Edit {
                    draft.replace("", window, cx);
                }
                draft.target = None;
            }
            Some(mode) => {
                let mut original = None;
                if mode == Mode::Edit {
                    // Editing never replaces an unsent draft.
                    if !draft.input.read(cx).value().is_empty() {
                        return;
                    }
                    let Some(msg) = self
                        .chats
                        .iter()
                        .find(|c| c.id == id)
                        .and_then(|c| c.messages.iter().find(|m| m.id == target.id))
                    else {
                        return;
                    };
                    original = Some(msg.body.clone());
                    draft.replace(&msg.body, window, cx);
                }
                let target = draft.target.as_mut().unwrap();
                target.mode = mode;
                target.original = original;
                target.confirm_discard = false;
                if mode == Mode::Reply || mode == Mode::Edit {
                    draft.input.read(cx).focus_handle(cx).focus(window, cx);
                }
            }
        }
        cx.notify();
    }

    /// Cancel an active message action on Escape. Modified edits ask for a
    /// second Escape (or Discard click) so work is not silently cleared.
    pub(super) fn cancel_target(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(id) = self.selected.clone() else {
            return false;
        };
        let Some(draft) = self.drafts.get_mut(&id) else {
            return false;
        };
        if draft.sending.is_some() {
            return false;
        }
        let Some(target) = draft.target.as_mut() else {
            return false;
        };
        if target.mode == Mode::Edit {
            let current = draft.input.read(cx).value();
            let modified = target.original.as_deref() != Some(current.as_ref());
            if modified && !target.confirm_discard {
                target.confirm_discard = true;
                cx.notify();
                return true;
            }
            draft.replace("", window, cx);
        }
        draft.target = None;
        cx.notify();
        true
    }

    pub(super) fn edit_last_own(
        &mut self,
        id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(draft) = self.drafts.get(id) else {
            return false;
        };
        if draft.has_completion()
            || draft.has_outgoing()
            || draft.target.is_some()
            || !draft.input.read(cx).value().is_empty()
            || !self.can_act(id, draft)
        {
            return false;
        }
        let Some(me) = self.username.as_deref() else {
            return false;
        };
        let Some((msg_id, label, body)) = self
            .chat(id)
            .and_then(|chat| {
                chat.messages
                    .iter()
                    .rev()
                    .find(|m| m.id != 0 && m.meta.text && m.author.eq_ignore_ascii_case(me))
            })
            .map(|m| (m.id, excerpt(&m.author, &m.body), m.body.clone()))
        else {
            return false;
        };
        let draft = self.drafts.get_mut(id).unwrap();
        draft.target = Some(Target {
            id: msg_id,
            label,
            mode: Mode::Edit,
            original: Some(body.clone()),
            confirm_discard: false,
        });
        draft.replace(&body, window, cx);
        let end = body.len();
        draft
            .input
            .update(cx, |input, cx| input.set_selected_range(end..end, cx));
        cx.notify();
        true
    }

    pub(super) fn action_panel(
        &self,
        chat: &Conversation,
        draft: &Draft,
        target: &Target,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let disabled = !self.can_act(&chat.id, draft);
        let button = |name: &'static str, label: &'static str, mode: Option<Mode>| {
            let id = chat.id.clone();
            Button::new(name)
                .small()
                .label(label)
                .disabled(if mode.is_none() {
                    draft.sending.is_some()
                } else {
                    disabled
                })
                .on_click(
                    cx.listener(move |inbox, _, window, cx| inbox.set_mode(&id, mode, window, cx)),
                )
        };
        let message = target.id;
        let prefix = match target.mode {
            Mode::Choose => "Actions",
            Mode::Reply => "Replying to",
            Mode::Edit if target.confirm_discard => "Discard edit? Press Esc again",
            Mode::Edit => "Editing",
            Mode::ConfirmDelete => "Delete for everyone?",
        };
        let cancel_label = if target.confirm_discard {
            "Discard"
        } else {
            "Cancel"
        };
        let mut panel = div().flex().flex_col().gap_1().child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .text_xs()
                .child(prefix)
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_color(cx.theme().muted_foreground)
                        .child(target.label.clone()),
                )
                .child(button("cancel-action", cancel_label, None).ghost()),
        );
        if target.mode == Mode::Choose {
            let selected_msg = chat.messages.iter().find(|m| m.id == message);
            let copy_body = selected_msg
                .filter(|m| !m.body.is_empty())
                .map(|m| m.body.clone());
            let own = selected_msg.filter(|m| {
                self.username
                    .as_deref()
                    .is_some_and(|me| m.author.eq_ignore_ascii_case(me))
            });
            panel = panel.child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_1()
                    .child(button("reply", "Reply", Some(Mode::Reply)).primary())
                    .child({
                        let id = chat.id.clone();
                        let saved = self.attention.is_saved(&id, message);
                        Button::new("save-message")
                            .disabled(
                                !self.can_save_message()
                                    || (!saved && !selected_msg.is_some_and(Message::can_react)),
                            )
                            .small()
                            .ghost()
                            .label(if saved { "Unsave" } else { "Save for later" })
                            .on_click(cx.listener(move |inbox, _, w, cx| {
                                inbox.toggle_saved(&id, message, cx);
                                inbox.set_mode(&id, None, w, cx);
                            }))
                    })
                    .when_some(copy_body, |row, body| {
                        let id = chat.id.clone();
                        row.child(
                            Button::new("copy-message")
                                .small()
                                .ghost()
                                .label("Copy")
                                .on_click(cx.listener(move |inbox, _, window, cx| {
                                    cx.write_to_clipboard(ClipboardItem::new_string(body.clone()));
                                    inbox.set_mode(&id, None, window, cx);
                                })),
                        )
                    })
                    .children(COMMON[..6].iter().map(|&name| {
                        let id = chat.id.clone();
                        Button::new(name)
                            .small()
                            .compact()
                            .ghost()
                            .label(glyph(name))
                            .tooltip(format!("Toggle {name}"))
                            .disabled(!self.can_react(&chat.id))
                            .on_click(cx.listener(move |inbox, _, window, cx| {
                                inbox.toggle_emoji(&id, message, name, window, cx)
                            }))
                    }))
                    .child({
                        let id = chat.id.clone();
                        Button::new("more-reactions")
                            .small()
                            .ghost()
                            .label("More…")
                            .tooltip("All reactions · Right-click a message")
                            .disabled(!self.can_react(&chat.id))
                            .on_click(cx.listener(move |s, e: &ClickEvent, window, cx| {
                                s.pick_emoji(
                                    &id,
                                    super::reactions::Origin::Actions(message, e.position()),
                                    window,
                                    cx,
                                );
                            }))
                    })
                    .when_some(own, |row, msg| {
                        let busy = !draft.input.read(cx).value().is_empty();
                        row.when(msg.meta.text, |row| {
                            row.child(
                                button("edit", "Edit", Some(Mode::Edit))
                                    .disabled(disabled || busy)
                                    .when(busy, |b| b.tooltip("Finish your draft first")),
                            )
                        })
                        .child(button("delete", "Delete…", Some(Mode::ConfirmDelete)).ghost())
                    }),
            );
            if let Some(msg) = selected_msg {
                let items =
                    crate::media::Item::for_message(msg, self.settings.repository_for(&chat.id));
                for (index, item) in items.into_iter().enumerate() {
                    let Some((repo, number)) = self.manual_github(chat, &item) else {
                        continue;
                    };
                    if self.media.state(&item, &self.settings).is_some() {
                        continue;
                    }
                    let id = chat.id.clone();
                    let label = format!("Preview once · GitHub · {repo}#{number}");
                    let preview = Button::new(("preview-once", index))
                        .small()
                        .ghost()
                        .max_w_full()
                        .accessibility_label(label)
                        .child(div().flex_shrink_0().child("Preview once"))
                        .child(div().min_w_0().truncate().child(repo.to_owned()))
                        .child(
                            div()
                                .id("preview-number")
                                .test_support()
                                .flex_shrink_0()
                                .child(format!("#{number}")),
                        )
                        .tooltip(format!(
                            "Fetch {repo}#{number} from GitHub without changing channel settings"
                        ))
                        .on_click(cx.listener(move |s, _, window, cx| {
                            s.set_mode(&id, None, window, cx);
                            s.reveal_bot_row(item.message, cx);
                            if s.media.collapsed(&item) {
                                s.media.toggle_preview(&item);
                            }
                            s.dispatch_media(&id, item.clone(), super::media::Intent::Once, cx);
                        }));
                    panel = panel.child(div().flex().justify_start().child(preview));
                }
            }
        }
        if target.mode == Mode::ConfirmDelete {
            let id = chat.id.clone();
            panel = panel.child(
                div().flex().child(
                    Button::new("confirm-delete")
                        .small()
                        .danger()
                        .label("Delete for everyone")
                        .disabled(disabled)
                        .on_click(cx.listener(move |inbox, _, window, cx| {
                            inbox.perform(&id, Action::Delete(message), window, cx);
                        })),
                ),
            );
        }
        panel
    }
}

#[cfg(test)]
mod tests {
    use super::{Action, Inbox, Mode, Request};
    use crate::{backend::Backend, inbox::Status, init, preview};
    use gpui_kit::{
        AppContext, Context, Focusable, TestAppContext, Window, base::Root, px, size,
        test::TestWindowExt,
    };

    fn sample_inbox(username: &str, window: &mut Window, cx: &mut Context<Inbox>) -> Inbox {
        let mut inbox = Inbox::new(preview::conversations(), window, cx);
        inbox.chats[0].messages[0].id = 31;
        inbox.chats[0].messages[0].meta.text = true;
        inbox.backend = Some(Backend("unused".into()));
        inbox.status = Status::Ready {
            thread_offline: false,
        };
        inbox.selected = Some("api".into());
        inbox.username = Some(username.into());
        inbox.draft("api", window, cx);
        inbox
    }

    #[gpui_kit::test]
    fn actions_keep_the_target_and_protect_existing_drafts(cx: &mut TestAppContext) {
        cx.update(init);
        cx.open_window(size(px(940.), px(620.)), |window, cx| {
            let view = cx.new(|cx| {
                let mut inbox = sample_inbox("maya", window, cx);
                let input = inbox.drafts["api"].input.clone();
                input.update(cx, |input, cx| input.set_value("draft", window, cx));
                inbox.choose("api", 31, cx);
                inbox.set_mode("api", Some(Mode::Edit), window, cx);
                assert_eq!(input.read(cx).value(), "draft");
                assert!(!inbox.drafts["api"].composing_response());
                inbox.set_mode("api", Some(Mode::Reply), window, cx);
                let reply = inbox.drafts["api"]
                    .target
                    .as_ref()
                    .unwrap()
                    .request("api", "draft".into());
                let Some(Request::Action {
                    id,
                    action: Action::Reply(31, body, _),
                }) = reply
                else {
                    panic!("expected a reply to 31");
                };
                assert_eq!(id, "api");
                assert_eq!(body, "draft");
                inbox.set_mode("api", None, window, cx);
                assert_eq!(input.read(cx).value(), "draft");
                input.update(cx, |input, cx| input.set_value("", window, cx));
                inbox.choose("api", 31, cx);
                inbox.set_mode("api", Some(Mode::Edit), window, cx);
                assert!(!inbox.reply_to("api", 2, window, cx));
                assert_eq!(
                    input.read(cx).value().as_ref(),
                    inbox.chats[0].messages[0].body
                );
                inbox.set_mode("api", None, window, cx);
                assert!(input.read(cx).value().is_empty());
                assert_eq!(inbox.drafts["api"].label(), None);
                inbox
            });
            Root::new(view, window, cx)
        });
    }

    #[gpui_kit::test]
    fn delete_requires_a_second_action_and_only_for_our_own_messages(cx: &mut TestAppContext) {
        cx.update(init);
        for (user, own) in [("maya", true), ("eli", false)] {
            let window = cx.open_window(size(px(940.), px(620.)), |window, cx| {
                let view = cx.new(|cx| {
                    let mut inbox = sample_inbox(user, window, cx);
                    inbox.choose("api", 31, cx);
                    inbox
                });
                Root::new(view, window, cx)
            });
            cx.update_window(window.into(), |_, window, cx| {
                window.render_frame(cx);
                assert!(window.try_find("reply").is_some());
                assert!(window.try_find("copy-message").is_some());
                assert_eq!(window.try_find("edit").is_some(), own);
                assert_eq!(window.try_find("delete").is_some(), own);
                assert!(window.try_find("confirm-delete").is_none());
                if !own {
                    window.click("copy-message", cx);
                    assert!(window.try_find("copy-message").is_none());
                    assert_eq!(
                        cx.read_from_clipboard().and_then(|c| c.text()),
                        Some(preview::conversations()[0].messages[0].body.clone())
                    );
                }
                if own {
                    window.click("delete", cx);
                    assert!(window.try_find("confirm-delete").is_some());
                    window.click("cancel-action", cx);
                    assert!(window.try_find("confirm-delete").is_none());
                }
            })
            .unwrap();
        }
    }

    #[gpui_kit::test]
    fn escape_cancels_targets_and_up_edits_last_own_message(cx: &mut TestAppContext) {
        cx.update(init);
        let mut entity = None;
        let window = cx.open_window(size(px(940.), px(620.)), |window, cx| {
            let view = cx.new(|cx| {
                let mut inbox = sample_inbox("maya", window, cx);
                // Put another user's message last, and maya's text message before it.
                inbox.chats[0].messages.truncate(2);
                inbox.chats[0].messages[0].id = 31;
                inbox.chats[0].messages[0].author = "maya".into();
                inbox.chats[0].messages[0].body = "first own".into();
                inbox.chats[0].messages[0].meta.text = true;
                inbox.chats[0].messages[1].id = 32;
                inbox.chats[0].messages[1].author = "eli".into();
                inbox.chats[0].messages[1].body = "someone else".into();
                inbox.chats[0].messages[1].meta.text = true;
                inbox
            });
            entity = Some(view.clone());
            Root::new(view, window, cx)
        });
        let entity = entity.unwrap();
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            // Escape cancels Choose and Reply immediately.
            entity.update(cx, |inbox, cx| inbox.choose("api", 31, cx));
            window.press("escape", cx);
            assert!(entity.read(cx).drafts["api"].target.is_none());

            entity.update(cx, |inbox, cx| {
                inbox.choose("api", 31, cx);
                inbox.set_mode("api", Some(Mode::Reply), window, cx);
            });
            window.click("search", cx);
            window.input("forge", cx);
            window.press("down", cx);
            window.press("escape", cx);
            assert!(entity.read(cx).drafts["api"].composing_response());
            assert!(entity.read(cx).search.read(cx).value().is_empty());
            window.click("composer", cx);
            window.press("escape", cx);
            assert!(entity.read(cx).drafts["api"].target.is_none());

            // Up in empty composer edits last own text message (31, skipping eli's 32).
            let input = entity.read(cx).drafts["api"].input.clone();
            input.read(cx).focus_handle(cx).focus(window, cx);
            window.press("up", cx);
            let target = entity.read(cx).drafts["api"].target.as_ref().unwrap();
            assert_eq!(target.mode, Mode::Edit);
            assert_eq!(target.id, 31);
            assert_eq!(input.read(cx).value(), "first own");

            // Unmodified Edit cancels on a single Escape.
            window.press("escape", cx);
            assert!(entity.read(cx).drafts["api"].target.is_none());
            assert!(input.read(cx).value().is_empty());

            // Modified Edit requires a second Escape to discard.
            window.press("up", cx);
            window.input(" changed", cx);
        })
        .unwrap();
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            window.press("escape", cx);
            let target = entity.read(cx).drafts["api"].target.as_ref().unwrap();
            assert!(target.confirm_discard);
            window.press("escape", cx);
            assert!(entity.read(cx).drafts["api"].target.is_none());
            assert!(
                entity.read(cx).drafts["api"]
                    .input
                    .read(cx)
                    .value()
                    .is_empty()
            );
        })
        .unwrap();
    }
}
