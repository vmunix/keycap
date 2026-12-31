//! Right-side conversation inspector with per-channel overrides and members.
use super::*;
use crate::{chat::ChatKind, worker::Pending};
use gpui_kit::base::Selectable;
use std::collections::HashSet;

pub(super) const WIDTH: Pixels = px(280.);

pub(super) struct Detail {
    pub open: bool,
    pub repo_input: Entity<InputState>,
    _repo_events: Subscription,
    synced_chat: Option<String>,
    synced_placeholder: String,
    error: Option<&'static str>,
    pub(super) members_loaded: HashSet<String>,
    members_loading: Option<String>,
    members_error: Option<&'static str>,
    _members_pending: Option<Pending>,
}

impl Detail {
    pub(super) fn reset_members(&mut self) {
        self.members_loaded.clear();
        self.members_loading = None;
        self.members_error = None;
        self._members_pending = None;
    }

    pub(super) fn new(window: &mut Window, cx: &mut Context<Inbox>) -> Self {
        let repo_input = cx.new(|cx| InputState::new(window, cx).placeholder("owner/repo"));
        let events = cx.subscribe_in(&repo_input, window, |inbox, _, event, _, cx| match event {
            InputEvent::Change => {
                if inbox.detail.error.take().is_some() {
                    cx.notify();
                }
            }
            InputEvent::PressEnter { .. } => inbox.apply_channel_repo(cx),
            _ => {}
        });
        Self {
            open: false,
            repo_input,
            _repo_events: events,
            synced_chat: None,
            synced_placeholder: "owner/repo".into(),
            error: None,
            members_loaded: HashSet::new(),
            members_loading: None,
            members_error: None,
            _members_pending: None,
        }
    }
}

impl Inbox {
    pub(super) fn toggle_details(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let full_panel_open = self.panel.is_some() && !self.panel_is(PanelKind::Find);
        if full_panel_open {
            if self.active_chat(cx).is_none() {
                return;
            }
            self.close_panel(window, cx);
            self.detail.open = true;
        } else if self.detail.open {
            self.detail.open = false;
        } else {
            if self.active_chat(cx).is_none() {
                return;
            }
            self.detail.open = true;
        }
        if self.detail.open {
            self.detail.synced_chat = None;
            self.detail.error = None;
            self.sync_detail(window, cx);
        } else {
            self.detail.error = None;
            self.detail.members_loading = None;
            self.detail.members_error = None;
            self.detail._members_pending = None;
            if self
                .detail
                .repo_input
                .read(cx)
                .focus_handle(cx)
                .is_focused(window)
            {
                self.focus.focus(window, cx);
            }
        }
        self.history.remeasure();
        cx.notify();
    }

    pub(super) fn close_details(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.detail.open {
            self.detail.open = false;
            self.detail.error = None;
            self.detail.members_loading = None;
            self.detail.members_error = None;
            self.detail._members_pending = None;
            if self
                .detail
                .repo_input
                .read(cx)
                .focus_handle(cx)
                .is_focused(window)
            {
                self.focus.focus(window, cx);
            }
            self.history.remeasure();
            cx.notify();
        }
    }

    pub(super) fn sync_detail(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.detail.open {
            return;
        }
        let active_id = self.active_chat(cx).map(|c| c.id.clone());
        let placeholder = if self.settings.repository.is_empty() {
            "owner/repo".to_owned()
        } else {
            format!("Default: {}", self.settings.repository)
        };
        let chat_changed = self.detail.synced_chat != active_id;
        let placeholder_changed = self.detail.synced_placeholder != placeholder;
        if chat_changed || placeholder_changed {
            let value = active_id
                .as_deref()
                .and_then(|id| self.settings.channels.get(id))
                .map(|c| c.repository.clone())
                .unwrap_or_default();
            self.detail.synced_chat = active_id.clone();
            self.detail.synced_placeholder = placeholder.clone();
            if chat_changed {
                self.detail.error = None;
                self.detail.members_error = None;
                self.detail.members_loading = None;
                self.detail._members_pending = None;
            }
            self.detail.repo_input.update(cx, |input, cx| {
                input.set_placeholder(placeholder, window, cx);
                if chat_changed {
                    input.set_value(value, window, cx);
                }
            });
        }
        if let Some(id) = active_id {
            self.ensure_detail_members(&id, cx);
        }
    }

    fn ensure_detail_members(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(Backend(path)) = self.backend.clone() else {
            return;
        };
        let needs_fetch = self
            .chat(id)
            .is_some_and(|c| c.kind == ChatKind::Channel || c.participants.is_empty())
            && !self.detail.members_loaded.contains(id)
            && self.detail.members_loading.as_deref() != Some(id)
            && self.detail.members_error.is_none();
        if !needs_fetch {
            return;
        }
        let target = id.to_owned();
        let req_id = target.clone();
        self.detail.members_loading = Some(target.clone());
        self.detail.members_error = None;
        self.detail._members_pending = Some(Pending::start(
            cx,
            |tx| async move {
                let res = crate::rpc::participants(&path, &req_id).await;
                let _ = tx.try_send(res);
            },
            |rx, cx| {
                cx.spawn(async move |this, cx| {
                    if let Ok(result) = rx.recv().await {
                        let _ = this.update(cx, |inbox, cx| {
                            if inbox.detail.members_loading.as_deref() != Some(target.as_str()) {
                                return;
                            }
                            inbox.detail.members_loading = None;
                            inbox.detail._members_pending = None;
                            match result {
                                Ok(members) => {
                                    inbox.detail.members_loaded.insert(target.clone());
                                    if let Some(chat) =
                                        inbox.chats.iter_mut().find(|c| c.id == target)
                                    {
                                        chat.participants = members;
                                    }
                                }
                                Err(err) => inbox.detail.members_error = Some(err),
                            }
                            cx.notify();
                        });
                    }
                })
            },
        ));
    }

    fn apply_channel_repo(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.active_chat(cx).map(|c| c.id.clone()) else {
            return;
        };
        let value = self.detail.repo_input.read(cx).value().trim().to_owned();
        if !value.is_empty() && !crate::content::repository_path(&value) {
            self.detail.error = Some("Enter a GitHub repository as owner/repo.");
            cx.notify();
            return;
        }
        self.detail.error = None;
        self.settings.update_channel(&id, |c| c.repository = value);
        self.save_settings(cx);
    }

    fn reset_channel_repo(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.active_chat(cx).map(|c| c.id.clone()) else {
            return;
        };
        self.detail.error = None;
        self.settings.update_channel(&id, |c| c.repository.clear());
        self.detail
            .repo_input
            .update(cx, |input, cx| input.set_value("", window, cx));
        self.save_settings(cx);
    }

    pub(super) fn detail_pane(
        &self,
        chat: &Conversation,
        overlay: bool,
        window: &Window,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        let id = chat.id.clone();
        let name = chat.display_name(self.username.as_deref());
        let kind_label = match (chat.kind, chat.muted) {
            (ChatKind::Channel, true) => "Channel · Muted",
            (ChatKind::Channel, false) => "Channel",
            (ChatKind::Direct, true) => "Direct message · Muted",
            (ChatKind::Direct, false) => "Direct message",
        };
        let pinned = self.settings.pins.contains(&id);
        let quiet = self.settings.quiet.contains(&id);
        let channel_cfg = self.settings.channels.get(&id);
        let has_repo_override = channel_cfg.is_some_and(|c| !c.repository.is_empty());
        let github_override = channel_cfg.and_then(|c| c.github);
        let linear_override = channel_cfg.and_then(|c| c.linear);
        let global_gh = if self.settings.github { "On" } else { "Off" };
        let global_lin = if self.settings.linear { "On" } else { "Off" };

        let tri_state =
            |prefix: &'static str,
             title: &'static str,
             global_label: &'static str,
             current: Option<bool>,
             chat_id: String,
             apply: fn(&mut crate::settings::ChannelSettings, Option<bool>)| {
                div()
                    .flex()
                    .flex_col()
                    .items_start()
                    .gap_1()
                    .child(div().text_xs().font_weight(FontWeight::MEDIUM).child(title))
                    .child(control_strip(
                        cx,
                        [
                            (format!("Default ({global_label})"), None, "default"),
                            ("On".to_owned(), Some(true), "on"),
                            ("Off".to_owned(), Some(false), "off"),
                        ]
                        .into_iter()
                        .map(|(label, value, suffix)| {
                            let target = chat_id.clone();
                            let id = SharedString::from(format!("{prefix}-{suffix}"));
                            choice_segment(Button::new(id).xsmall().label(label), current == value)
                                .on_click(cx.listener(move |s, _, _, cx| {
                                    s.settings.update_channel(&target, |c| apply(c, value));
                                    s.save_settings(cx);
                                }))
                        }),
                    ))
            };

        let pin_id = id.clone();
        let quiet_id = id.clone();
        let feed_id = id.clone();
        let me = self.username.as_deref();
        let participants = chat.participants.clone();
        let bots = self.settings.bots.clone();
        let headline = chat.headline.clone();
        let loading_members = self.detail.members_loading.as_deref() == Some(chat.id.as_str());
        let members_error = self.detail.members_error;

        let repo_focused = self
            .detail
            .repo_input
            .read(cx)
            .focus_handle(cx)
            .is_focused(window);
        div()
            .id("detail-pane")
            .test_support()
            .when(overlay, |pane| {
                pane.occlude()
                    .absolute()
                    .top_0()
                    .right_0()
                    .bottom_0()
                    .when(theme.shadow, |el| el.shadow_lg())
            })
            .w(WIDTH)
            .max_w_full()
            .flex_shrink_0()
            .h_full()
            .flex()
            .flex_col()
            .border_l_1()
            .border_color(if repo_focused {
                theme.ring
            } else {
                theme.border
            })
            .bg(theme.background)
            .child(
                super::top_rail(cx)
                    .child(
                        self.titlebar_drag(
                            div()
                                .id("detail-header")
                                .h_full()
                                .flex()
                                .items_center()
                                .flex_1()
                                .min_w_0(),
                            cx,
                        )
                        .child(super::panel_label(kind_label, cx).min_w_0().truncate()),
                    )
                    .when(overlay, |row| row.children(self.latest_button(chat, true, cx)))
                    .child(
                        Button::new("close-details")
                            .xsmall()
                            .ghost()
                            .label("Close")
                            .on_click(cx.listener(|s, _, w, cx| s.close_details(w, cx))),
                    ),
            )
            .child(
                div()
                    .id("detail-body")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .p_3()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .when(overlay, |panel| {
                                panel.child(
                                    div()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .truncate()
                                        .child(name),
                                )
                            })
                            .when(!headline.is_empty(), |box_div| {
                                box_div.child(
                                    div()
                                        .mt_1()
                                        .text_xs()
                                        .text_color(theme.foreground)
                                        .child(headline),
                                )
                            })
                            .child(
                                div()
                                    .flex()
                                    .flex_wrap()
                                    .gap_1()
                                    .child(
                                        Button::new("detail-pin")
                                            .xsmall()
                                            .outline()
                                            .selected(pinned)
                                            .label(if pinned { "Pinned" } else { "Pin" })
                                            .on_click(cx.listener(move |s, _, _, cx| {
                                                s.toggle_pin(&pin_id, cx);
                                            })),
                                    )
                                    .child(
                                        Button::new("detail-quiet")
                                            .xsmall()
                                            .outline()
                                            .selected(quiet)
                                            .label(if quiet { "Quiet feed" } else { "Make quiet" })
                                            .on_click(cx.listener(move |s, _, _, cx| {
                                                s.toggle_quiet(&quiet_id, cx);
                                            })),
                                    )
                                    .when(self.showing_thread(cx), |row| {
                                        let active = self.timeline.people_only.as_ref() == Some(&chat.id);
                                        row.child(Button::new("detail-people-only")
                                            .xsmall()
                                            .outline()
                                            .selected(active)
                                            .toggled(active)
                                            .label("People only")
                                            .tooltip("Temporarily hide routine bot posts in this chat. Auto-read pauses.")
                                            .on_click(cx.listener(|s, _, _, cx| s.toggle_people_only(cx))))
                                    })
                                    .child(
                                        Button::new("detail-compact-bots")
                                            .xsmall()
                                            .outline()
                                            .selected(channel_cfg.is_some_and(|c| c.compact_bots))
                                            .label("Compact bots")
                                            .tooltip("Group consecutive bot updates. Click or press Space for a PR and issue list when available. Choose Posts for originals.")
                                            .on_click(cx.listener(move |s, _, _, cx| {
                                                s.settings.update_channel(&feed_id, |c| {
                                                    c.compact_bots = !c.compact_bots;
                                                });
                                                s.timeline.reset_bot_view();
                                                s.save_settings(cx);
                                            })),
                                    ),
                            ),
                    )
                    .child(
                        div()
                            .pt_2()
                            .border_t_1()
                            .border_color(theme.border)
                            .flex()
                            .flex_col()
                            .gap_2()
                            .child(super::panel_label("Conversation settings", cx))
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap_1()
                                    .child(
                                        div()
                                            .text_xs()
                                            .font_weight(FontWeight::MEDIUM)
                                            .child("GitHub repository"),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap_1()
                                            .child(
                                                div().flex_1().min_w_0().child(
                                                    Input::new(&self.detail.repo_input)
                                                        .id("channel-repo")
                                                        .aria_label("Conversation GitHub repository"),
                                                ),
                                            )
                                            .child(
                                                Button::new("apply-channel-repo")
                                                    .xsmall()
                                                    .label("Apply")
                                                    .on_click(cx.listener(|s, _, _, cx| {
                                                        s.apply_channel_repo(cx);
                                                    })),
                                            ),
                                    )
                                    .when(has_repo_override, |el| {
                                        el.child(
                                            Button::new("reset-channel-repo")
                                                .xsmall()
                                                .ghost()
                                                .label("Use global default")
                                                .on_click(cx.listener(|s, _, w, cx| {
                                                    s.reset_channel_repo(w, cx);
                                                })),
                                        )
                                    })
                                    .when_some(self.detail.error, |el, err| {
                                        el.child(
                                            div()
                                                .id("channel-repo-error")
                                                .test_support()
                                                .text_xs()
                                                .text_color(theme.danger)
                                                .child(err),
                                        )
                                    })
                                    .child(div().text_xs().text_color(muted).child(
                                        "Expands #123 issue and PR shorthand in this chat.",
                                    )),
                            )
                            .child(tri_state(
                                "channel-github",
                                "GitHub issue & PR cards",
                                global_gh,
                                github_override,
                                id.clone(),
                                |c, v| c.github = v,
                            ))
                            .when(chat.kind == ChatKind::Channel && !self.settings.github_for(Some(&id)), |panel| {
                                panel.child(div().text_xs().text_color(muted).child(
                                    "For one preview, choose Preview once from the message’s … menu.",
                                ))
                            })
                            .child(tri_state(
                                "channel-linear",
                                "Linear issue cards",
                                global_lin,
                                linear_override,
                                id,
                                |c, v| c.linear = v,
                            )),
                    )
                    .child(
                        div()
                            .pt_2()
                            .border_t_1()
                            .border_color(theme.border)
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(super::panel_label(
                                &format!("Members · {}", participants.len()),
                                cx,
                            ))
                            .when(loading_members && participants.is_empty(), |el| {
                                el.child(
                                    div().text_xs().text_color(muted).child("Loading members…"),
                                )
                            })
                            .when_some(members_error, |el, err| {
                                let retry_id = chat.id.clone();
                                el.child(
                                    div()
                                        .id("detail-members-error")
                                        .test_support()
                                        .flex()
                                        .items_center()
                                        .justify_between()
                                        .gap_2()
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .text_xs()
                                                .text_color(theme.danger)
                                                .child(err),
                                        )
                                        .child(
                                            Button::new("retry-detail-members")
                                                .xsmall()
                                                .ghost()
                                                .label("Retry")
                                                .on_click(cx.listener(move |s, _, _, cx| {
                                                    s.detail.members_error = None;
                                                    s.ensure_detail_members(&retry_id, cx);
                                                    cx.notify();
                                                })),
                                        ),
                                )
                            })
                            .when(
                                !loading_members
                                    && members_error.is_none()
                                    && participants.is_empty(),
                                |el| {
                                    el.child(
                                        div()
                                            .text_xs()
                                            .text_color(muted)
                                            .child("No member list available."),
                                    )
                                },
                            )
                            .children(participants.into_iter().enumerate().map(|(i, member)| {
                                let is_me =
                                    me.is_some_and(|u| u.eq_ignore_ascii_case(&member.username));
                                let is_bot = bots.contains(&member.username.to_ascii_lowercase());
                                let handle = if member.username.contains('@') {
                                    member.username.clone()
                                } else {
                                    format!("@{}", member.username)
                                };
                                let row = div()
                                    .id(("detail-member", i))
                                    .test_support()
                                    .aria_label(member.username.clone())
                                    .py_1()
                                    .flex()
                                    .flex_col()
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap_1()
                                            .child(
                                                div()
                                                    .flex_1()
                                                    .min_w_0()
                                                    .truncate()
                                                    .text_xs()
                                                    .font_weight(FontWeight::MEDIUM)
                                                    .child(handle),
                                            )
                                            .when(is_me, |row| {
                                                row.child(
                                                    div().text_xs().text_color(muted).child("You"),
                                                )
                                            })
                                            .when(is_bot, |row| {
                                                row.child(Inbox::bot_badge(
                                                    Some(
                                                        SharedString::from(format!(
                                                            "detail-bot-{}",
                                                            member.username
                                                        ))
                                                        .into(),
                                                    ),
                                                    false,
                                                    cx,
                                                ))
                                            }),
                                    )
                                    .when_some(member.full_name, |row, full| {
                                        row.child(
                                            div()
                                                .text_xs()
                                                .text_color(muted)
                                                .truncate()
                                                .child(full),
                                        )
                                    });
                                let can_toggle_bot = !is_me
                                    && !member.username.contains('@')
                                    && member.username != "Keybase";
                                let user = member.username;
                                row.when(can_toggle_bot, |row| {
                                    row.on_mouse_down(
                                        MouseButton::Right,
                                        cx.listener(move |s, e: &MouseDownEvent, window, cx| {
                                            cx.stop_propagation();
                                            let view = cx.weak_entity();
                                            let user = user.clone();
                                            s.open_context_menu(
                                                e.position,
                                                move |menu, _, _| {
                                                    menu.item(Inbox::bot_menu_item(
                                                        user, is_bot, view,
                                                    ))
                                                },
                                                window,
                                                cx,
                                            );
                                        }),
                                    )
                                })
                                .into_any_element()
                            })),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::Inbox;
    use crate::{init, preview};
    use gpui_kit::{AppContext, TestAppContext, base::Root, px, size, test::TestWindowExt};

    #[gpui_kit::test]
    fn inspector_docks_when_the_sidebar_leaves_room_for_the_composer(cx: &mut TestAppContext) {
        cx.update(init);
        let window = cx.open_window(size(px(940.), px(620.)), |window, cx| {
            let view = cx.new(|cx| {
                let mut chats = preview::conversations();
                chats[0].messages.last_mut().unwrap().body =
                    format!("https://example.org/{}", "x".repeat(160));
                let mut inbox = Inbox::new(chats, window, cx);
                inbox.backend = Some(crate::backend::Backend("unused".into()));
                inbox.selected = Some("api".into());
                inbox.settings.font_size = 22;
                inbox.settings.sidebar_width_rem = 18.5;
                inbox
            });
            Root::new(view, window, cx)
        });
        cx.update_window(window.into(), |_, w, cx| {
            w.render_frame(cx);
            w.click("toggle-details", cx);
            w.render_frame(cx);
            assert!(w.find("send").bounds().right() <= w.find("detail-pane").bounds().left());
            let edge = w.find("sidebar").bounds().right();
            w.drag(
                gpui_kit::point(edge, px(180.)),
                gpui_kit::point(px(440.), px(180.)),
                cx,
            );
            w.render_frame(cx);
            assert!(w.find("composer").bounds().right() > w.find("detail-pane").bounds().left());
        })
        .unwrap();
        for (width, docked) in [(980., false), (720., false), (1100., true)] {
            cx.simulate_window_resize(window.into(), size(px(width), px(620.)));
            cx.update_window(window.into(), |_, w, cx| {
                w.render_frame(cx);
                let pane = w.find("detail-pane").bounds();
                let composer = w.find("composer").bounds();
                assert_eq!(
                    composer.right() <= pane.left(),
                    docked,
                    "{width}: {composer:?} {pane:?}"
                );
            })
            .unwrap();
        }
        cx.update_window(window.into(), |_, w, cx| {
            // At the same width, a larger UI needs the overlay again.
            gpui_kit::component::Theme::update(cx, |theme| theme.font_size = px(17.6));
            w.render_frame(cx);
            assert!(w.find("composer").bounds().right() > w.find("detail-pane").bounds().left());

            gpui_kit::component::Theme::update(cx, |theme| theme.font_size = px(19.2));
            w.render_frame(cx);
            let pane = w.find("detail-pane").bounds();
            let first = w.find("channel-github-default").bounds();
            let last = w.find("channel-github-off").bounds();
            assert_eq!(first.top(), last.top());
            assert!(first.left() >= pane.left() && last.right() <= pane.right());
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn detail_pane_manages_per_channel_overrides_and_members(cx: &mut TestAppContext) {
        cx.update(init);
        let mut entity = None;
        let window = cx.open_window(size(px(1080.), px(640.)), |window, cx| {
            let view = cx.new(|cx| {
                let mut inbox = Inbox::new(preview::conversations(), window, cx);
                inbox.settings.repository = "acme/global".into();
                inbox
            });
            entity = Some(view.clone());
            Root::new(view, window, cx)
        });
        let entity = entity.unwrap();
        let shortcut = if cfg!(target_os = "macos") {
            "cmd-."
        } else {
            "ctrl-."
        };
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            assert!(window.try_find("detail-pane").is_none());
            window.press(shortcut, cx);
            window.render_frame(cx);
            assert!(window.try_find("detail-pane").is_some());
            assert_eq!(window.find(("detail-member", 0usize)).label(), Some("eli"));

            // Invalid repo shows an error without persisting.
            entity.update(cx, |inbox, cx| {
                inbox
                    .detail
                    .repo_input
                    .update(cx, |input, cx| input.set_value("bad repo", window, cx));
            });
            window.click("apply-channel-repo", cx);
            window.render_frame(cx);
            assert!(window.try_find("channel-repo-error").is_some());
            assert_eq!(
                entity.read(cx).settings.repository_for("api"),
                "acme/global"
            );

            // Valid per-channel repo overrides global for #api while #builds keeps global.
            entity.update(cx, |inbox, cx| {
                inbox
                    .detail
                    .repo_input
                    .update(cx, |input, cx| input.set_value("acme/api", window, cx));
            });
            window.click("apply-channel-repo", cx);
            window.render_frame(cx);
            assert!(window.try_find("channel-repo-error").is_none());
            assert_eq!(entity.read(cx).settings.repository_for("api"), "acme/api");
            assert_eq!(
                entity.read(cx).settings.repository_for("builds"),
                "acme/global"
            );

            // Toggle per-channel GitHub/Linear overrides on and back to default (pruning map).
            let default = window.find("channel-github-default");
            assert_eq!(default.checked(), Some(true));
            assert_eq!(
                default.bounds().right() + px(1.),
                window.find("channel-github-on").bounds().left()
            );
            window.click("channel-github-on", cx);
            assert_eq!(window.find("channel-github-default").checked(), Some(false));
            assert_eq!(window.find("channel-github-on").checked(), Some(true));
            window.click("channel-linear-on", cx);
            assert!(entity.read(cx).settings.github_for(Some("api")));
            assert!(entity.read(cx).settings.linear_for(Some("api")));
            assert!(!entity.read(cx).settings.github_for(Some("builds")));
            window.click("channel-github-default", cx);
            window.click("channel-linear-default", cx);
            window.click("reset-channel-repo", cx);
            assert!(entity.read(cx).settings.channels.is_empty());

            // Switching chats syncs the detail pane; Escape closes it.
            window.press("ctrl-tab", cx);
            window.render_frame(cx);
            assert_eq!(window.find("thread").label(), Some("forge #builds"));
            window.press("escape", cx);
            window.render_frame(cx);
            assert!(window.try_find("detail-pane").is_none());
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn muted_chats_suppress_unread_signals_and_needs_me(cx: &mut TestAppContext) {
        cx.update(init);
        let mut entity = None;
        let window = cx.open_window(size(px(940.), px(620.)), |window, cx| {
            let view = cx.new(|cx| {
                let mut chats = preview::conversations();
                for c in &mut chats {
                    c.read = c.latest;
                }
                // #api (index 0) is unread + has reply, but muted.
                chats[0].read = 1;
                chats[0].muted = true;
                // #builds (index 2 in preview) is unread and not muted.
                chats[2].read = 1;
                let mut inbox = Inbox::new(chats, window, cx);
                inbox.preview_attention();
                inbox.selected = Some("dm-2".into());
                inbox
            });
            entity = Some(view.clone());
            Root::new(view, window, cx)
        });
        let entity = entity.unwrap();
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            let inbox = entity.read(cx);
            let api = inbox.chat("api").unwrap();
            let builds = inbox.chat("builds").unwrap();
            assert!(!inbox.settings.signals_unread(api));
            assert!(inbox.settings.signals_unread(builds));
            // Muted chat's Needs-me items are hidden from counts, list, and sidebar badges.
            assert!(
                inbox
                    .attention_items()
                    .iter()
                    .all(|(_, id, _, _)| id != "api")
            );
            assert!(window.try_find("attention-badge-api").is_none());
            // NextUnread skips the muted chat and jumps straight to #builds.
            window.press("alt-shift-down", cx);
            assert_eq!(entity.read(cx).selected.as_deref(), Some("builds"));
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn failed_member_load_surfaces_error_without_retrying_every_frame(cx: &mut TestAppContext) {
        cx.update(init);
        let dir = tempfile::tempdir().unwrap();
        let missing = dir.path().join("missing.sock");
        let mut entity = None;
        let window = cx.open_window(size(px(1100.), px(620.)), |window, cx| {
            let view = cx.new(|cx| {
                let mut chats = preview::conversations();
                chats[0].participants.clear();
                let mut inbox = Inbox::new(chats, window, cx);
                inbox.backend = Some(crate::backend::Backend(missing));
                inbox.status = super::Status::Ready {
                    thread_offline: false,
                };
                inbox.selected = Some("api".into());
                inbox
            });
            entity = Some(view.clone());
            Root::new(view, window, cx)
        });
        let entity = entity.unwrap();
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            window.click("toggle-details", cx);
            window.render_frame(cx);
            assert_eq!(
                entity.read(cx).detail.members_loading.as_deref(),
                Some("api")
            );
        })
        .unwrap();
        cx.run_until_parked();
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            assert!(entity.read(cx).detail.members_error.is_some());
            assert!(entity.read(cx).detail.members_loading.is_none());
            assert!(window.try_find("detail-members-error").is_some());
            // Rendering again must keep the error visible instead of looping fetches.
            window.render_frame(cx);
            assert!(entity.read(cx).detail.members_error.is_some());
            assert!(entity.read(cx).detail.members_loading.is_none());
            assert!(window.try_find("detail-members-error").is_some());
        })
        .unwrap();
    }
}
