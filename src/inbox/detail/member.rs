use super::*;
use crate::{
    chat::Participant,
    rpc::members::{self, Profile},
};
use gpui_kit::base::Disableable;

pub(super) struct Card {
    member: Participant,
    profile: Option<Result<Profile, &'static str>>,
    lookup: Option<Pending>,
    opening: Option<Pending>,
    error: Option<&'static str>,
}

impl Card {
    fn can_start_dm(&self) -> bool {
        matches!(&self.profile, Some(Ok(p)) if !p.blocked)
    }
}

impl Inbox {
    pub(in crate::inbox) fn restore_member_focus(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Tab can leave focus on a button that disappears with the card.
        if self.detail.card.is_none() && self.detail.card_focus.contains_focused(window, cx) {
            self.focus.focus(window, cx);
        }
    }

    pub(in crate::inbox) fn dismiss_member(&mut self, cx: &mut Context<Self>) -> bool {
        if self.detail.card.take().is_some() {
            cx.notify();
            return true;
        }
        false
    }

    pub(super) fn show_member(
        &mut self,
        member: Participant,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.detail.card_focus.focus(window, cx);
        self.detail.settings_open = false;
        let peer = member.username.clone();
        let lookup = self.backend.clone().map(|Backend(path)| {
            Pending::start(
                cx,
                |tx| async move {
                    let _ = tx.try_send(members::profile(&path, &peer).await);
                },
                |rx, cx| {
                    cx.spawn(async move |this, cx| {
                        if let Ok(profile) = rx.recv().await {
                            let _ = this.update(cx, |s, cx| {
                                if let Some(card) = &mut s.detail.card {
                                    card.lookup = None;
                                    card.profile = Some(profile);
                                    cx.notify();
                                }
                            });
                        }
                    })
                },
            )
        });
        self.detail.card = Some(Card {
            member,
            lookup,
            profile: None,
            opening: None,
            error: None,
        });
        cx.notify();
    }

    fn existing_dm(&self, peer: &str) -> Option<&Conversation> {
        let me = self.username.as_deref()?;
        let mut matches = self
            .chats
            .iter()
            .filter(|chat| chat.is_dm_between(me, peer));
        let chat = matches.next()?;
        matches.next().is_none().then_some(chat)
    }

    fn select_dm(
        &mut self,
        id: String,
        overlay: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.dismiss_member(cx);
        if overlay {
            self.close_details(window, cx);
        }
        self.select(id, window, cx);
    }

    fn message_member(
        &mut self,
        create: bool,
        overlay: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(card) = &self.detail.card else {
            return;
        };
        let peer = card.member.username.clone();
        if let Some(chat) = self.existing_dm(&peer) {
            return self.select_dm(chat.id.clone(), overlay, window, cx);
        }
        // Never turn a stale click on Message into a create or restore operation.
        let (Some(card), Some(Backend(path)), Some(me)) = (
            &mut self.detail.card,
            self.backend.clone(),
            self.username.clone(),
        ) else {
            return;
        };
        if !create || card.opening.is_some() || self.inbox_offline || !card.can_start_dm() {
            return;
        }
        self.detail.card_focus.focus(window, cx);
        card.error = None;
        card.opening = Some(Pending::start(
            cx,
            |tx| async move {
                let _ = tx.try_send(members::direct(&path, &me, &peer).await);
            },
            |rx, cx| {
                cx.spawn_in(window, async move |this, cx| {
                    if let Ok(result) = rx.recv().await {
                        let _ = this.update_in(cx, |s, w, cx| s.finish_dm(result, overlay, w, cx));
                    }
                })
            },
        ));
        cx.notify();
    }

    fn finish_dm(
        &mut self,
        result: Result<Conversation, &'static str>,
        overlay: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(card) = &mut self.detail.card else {
            return;
        };
        match result {
            Ok(chat) => {
                card.opening = None;
                card.error = None;
                let id = chat.id.clone();
                if self.chat(&id).is_none() {
                    self.insert_dm(chat, cx);
                }
                // Do not redirect typing or navigation if focus has left this action.
                if self.detail.card_focus.is_focused(window) {
                    self.select_dm(id, overlay, window, cx);
                } else {
                    cx.notify();
                }
            }
            Err(error) => {
                card.opening = None;
                card.error = Some(error);
                cx.notify();
            }
        }
    }

    pub(super) fn member_card(
        &self,
        card: &Card,
        overlay: bool,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let theme = cx.theme();
        let profile = card
            .profile
            .as_ref()
            .and_then(|result| result.as_ref().ok());
        let name = profile
            .map(|p| p.full_name.trim())
            .filter(|n| !n.is_empty())
            .or(card.member.full_name.as_deref());
        let create = self.existing_dm(&card.member.username).is_none();
        let can_message = !create
            || self.backend.is_some()
                && card.can_start_dm()
                && self
                    .username
                    .as_ref()
                    .is_some_and(|me| !me.eq_ignore_ascii_case(&card.member.username));
        div()
            .id("member-card")
            .aria_label(card.member.username.clone())
            .track_focus(&self.detail.card_focus)
            .tab_index(0)
            .tab_stop(false)
            .test_support()
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .items_start()
            .gap_2()
            .p_3()
            .child(
                Button::new("member-back")
                    .ghost()
                    .xsmall()
                    .label("‹ Members")
                    .on_click(cx.listener(|s, _, _, cx| {
                        s.dismiss_member(cx);
                    })),
            )
            .child(
                div()
                    .w_full()
                    .pt_2()
                    .border_t_1()
                    .border_color(theme.border)
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(format!("@{}", card.member.username)),
            )
            .when_some(name, |panel, name| {
                panel.child(div().w_full().text_sm().child(name.to_owned()))
            })
            .when(profile.is_some_and(|p| p.blocked), |panel| panel.child(
                div().text_xs().text_color(theme.muted_foreground).child("Blocked on Keybase")
            ))
            .when(can_message, |panel| {
                panel.child(
                    // A press on Message must not carry over to Start DM on refresh.
                    Button::new(if create { "member-start-dm" } else { "member-message" })
                        .small()
                        .primary()
                        .label(if card.opening.is_some() {
                            "Opening…"
                        } else if create {
                            "Start DM"
                        } else {
                            "Message"
                        })
                        .tooltip("Open or start a private chat")
                        .disabled(card.opening.is_some() || (create && self.inbox_offline))
                        .on_click(cx.listener(move |s, _, w, cx| s.message_member(create, overlay, w, cx))),
                )
            })
            .when(can_message && create, |panel| panel.child(div().text_xs().text_color(theme.muted_foreground)
                .child("Starts a private chat or restores a hidden chat, including a blocked or reported conversation.")))
            .when_some(card.error, |panel, e| {
                panel.child(div().text_xs().text_color(theme.danger).child(e))
            })
            .when(card.lookup.is_some(), |panel| {
                panel.child(
                    div()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child("Loading profile…"),
                )
            })
            .when(matches!(card.profile, Some(Err(_))), |panel| {
                panel.child(
                    div()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child("Profile unavailable"),
                )
            })
            .when_some(profile, |panel, p| {
                panel
                    .when(!p.bio.trim().is_empty(), |panel| {
                        panel.child(div().w_full().text_sm().child(p.bio.trim().to_owned()))
                    })
                    .when(!p.location.trim().is_empty(), |panel| {
                        panel.child(
                            div()
                                .w_full()
                                .text_xs()
                                .text_color(theme.muted_foreground)
                                .child(p.location.trim().to_owned()),
                        )
                    })
            })
    }
}

#[cfg(test)]
mod tests {
    use super::Inbox;
    use crate::{init, preview};
    use gpui_kit::{
        AppContext, Focusable, TestAppContext, base::Root, px, size, test::TestWindowExt,
    };

    #[gpui_kit::test]
    fn member_card_supports_back_escape_and_dm_navigation(cx: &mut TestAppContext) {
        cx.update(init);
        let mut entity = None;
        let window = cx.open_window(size(px(720.), px(500.)), |window, cx| {
            let view = cx.new(|cx| {
                let mut inbox = Inbox::new(preview::conversations(), window, cx);
                inbox.username = Some("you".into());
                inbox
                    .chats
                    .iter_mut()
                    .find(|c| c.id == "dm-2")
                    .unwrap()
                    .name = "eli,you".into();
                inbox.detail.open = true;
                inbox
            });
            entity = Some(view.clone());
            Root::new(view, window, cx)
        });
        let view = entity.unwrap();
        cx.update_window(window.into(), |_, w, cx| {
            w.render_frame(cx);
            let members = view.read(cx).detail.members_focus.clone();
            members.focus(w, cx);
            w.focus_next(cx);
            w.press("escape", cx);
            w.render_frame(cx);
            assert!(w.try_find("detail-pane").is_none());
            assert!(view.read(cx).focus.is_focused(w));
            w.click("toggle-details", cx);
            members.focus(w, cx);
            w.focus_next(cx);
            assert!(members.contains_focused(w, cx));
            w.press("enter", cx);
            w.render_frame(cx);
            assert!(w.find("member-card").visible());
            w.click("member-back", cx);
            assert!(w.try_find("member-card").is_none());
            w.click(("detail-member", 0usize), cx);
            w.press("escape", cx);
            w.render_frame(cx);
            assert!(w.try_find("member-card").is_none());
            assert!(w.find("detail-pane").visible());

            for key in ["escape", "enter"] {
                w.click(("detail-member", 0usize), cx);
                let card = view.read(cx).detail.card_focus.clone();
                assert!(card.is_focused(w));
                w.focus_next(cx);
                assert!(card.contains_focused(w, cx));
                w.press(key, cx);
                w.render_frame(cx);
                assert!(w.try_find("member-card").is_none());
                assert!(view.read(cx).focus.is_focused(w));
            }
            w.click(("detail-member", 2usize), cx);
            assert!(w.try_find("member-message").is_none());
            w.click("member-back", cx);
            w.click(("detail-member", 0usize), cx);
            w.click("member-message", cx);
            view.update(cx, |s, _| {
                assert_eq!(s.selected.as_deref(), Some("dm-2"));
                assert!(!s.detail.open);
                assert!(s.detail.card.is_none());
            });
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn starting_a_dm_requires_an_unblocked_profile_and_an_explicit_click(cx: &mut TestAppContext) {
        cx.update(init);
        let dir = tempfile::tempdir().unwrap();
        let mut entity = None;
        let window = cx.open_window(size(px(1100.), px(620.)), |w, cx| {
            let view = cx.new(|cx| {
                let mut inbox = Inbox::new(preview::conversations(), w, cx);
                inbox.username = Some("you".into());
                inbox.detail.open = true;
                inbox.sync_detail(w, cx);
                let member = inbox.chat("api").unwrap().participants[0].clone();
                inbox.show_member(member, w, cx);
                inbox.backend = Some(crate::backend::Backend(dir.path().join("offline")));
                inbox
            });
            entity = Some(view.clone());
            Root::new(view, w, cx)
        });
        let view = entity.unwrap();
        cx.update_window(window.into(), |_, w, cx| {
            w.render_frame(cx);
            assert!(w.try_find("member-start-dm").is_none());
            for blocked in [true, false] {
                view.update(cx, |s, cx| {
                    let card = s.detail.card.as_mut().unwrap();
                    card.profile = Some(Ok(super::Profile {
                        full_name: "Eli".into(),
                        location: "Vancouver".into(),
                        bio: "Hello".into(),
                        blocked,
                    }));
                    cx.notify();
                });
                w.render_frame(cx);
                assert_eq!(w.try_find("member-start-dm").is_some(), !blocked);
                assert!(w.try_find("member-message").is_none());
            }
            view.update(cx, |s, cx| {
                s.message_member(false, false, w, cx);
                assert!(s.detail.card.as_ref().unwrap().opening.is_none());
            });
            w.click("member-start-dm", cx);
            assert!(view.read(cx).detail.card_focus.is_focused(w));
            assert!(
                view.read(cx)
                    .detail
                    .card
                    .as_ref()
                    .unwrap()
                    .opening
                    .is_some()
            );
            w.click("member-back", cx);
        })
        .unwrap();
        cx.run_until_parked();
        cx.update_window(window.into(), |_, w, cx| {
            w.render_frame(cx);
            assert!(view.read(cx).detail.card.is_none());
            assert_eq!(view.read(cx).active_chat(cx).unwrap().id, "api");
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn delayed_new_dm_does_not_redirect_a_draft(cx: &mut TestAppContext) {
        cx.update(init);
        let window = cx.open_window(size(px(1120.), px(620.)), |window, cx| {
            let view = cx.new(|cx| {
                let mut inbox = Inbox::new(preview::conversations(), window, cx);
                inbox.username = Some("you".into());
                inbox.detail.open = true;
                inbox.open("api".into(), cx);
                inbox.sync_detail(window, cx);
                let member = inbox.chat("api").unwrap().participants[0].clone();
                inbox.show_member(member, window, cx);
                inbox.finish_dm(Err("Unavailable"), false, window, cx);
                assert_eq!(
                    inbox.detail.card.as_ref().unwrap().error,
                    Some("Unavailable")
                );
                let draft = inbox.draft("api", window, cx).input.clone();
                draft.read(cx).focus_handle(cx).focus(window, cx);
                let dm = || {
                    let mut dm = preview::conversations().pop().unwrap();
                    dm.name = "you,eli".into();
                    dm.id = "new".into();
                    dm.messages.clear();
                    dm
                };
                inbox.finish_dm(Ok(dm()), false, window, cx);
                assert!(draft.read(cx).focus_handle(cx).is_focused(window));
                assert_eq!(inbox.selected.as_deref(), Some("api"));
                assert_eq!(inbox.existing_dm("eli").unwrap().id, "new");
                inbox.focus.focus(window, cx);
                inbox.finish_dm(Ok(dm()), false, window, cx);
                assert_eq!(inbox.selected.as_deref(), Some("api"));
                inbox.detail.card_focus.focus(window, cx);
                inbox.finish_dm(Ok(dm()), false, window, cx);
                assert_eq!(inbox.selected.as_deref(), Some("new"));
                assert!(inbox.detail.open);
                assert!(inbox.detail.card.is_none());
                inbox
            });
            Root::new(view, window, cx)
        });
        cx.update_window(window.into(), |_, w, cx| w.render_frame(cx))
            .unwrap();
    }
}
