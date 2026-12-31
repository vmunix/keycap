//! Right-side conversation inspector with per-channel overrides and members.
mod member;
use super::*;
use crate::{chat::ChatKind, worker::Pending};
use gpui_kit::component::switch::Switch;
use std::collections::HashSet;

pub(super) const WIDTH: Pixels = px(280.);

pub(super) struct Detail {
    pub open: bool,
    pub(super) settings_open: bool,
    pub repo_input: Entity<InputState>,
    _repo_events: Subscription,
    synced_chat: Option<String>,
    synced_placeholder: String,
    error: Option<&'static str>,
    pub(super) members_loaded: HashSet<String>,
    members_loading: Option<String>,
    members_error: Option<&'static str>,
    _members_pending: Option<Pending>,
    card: Option<member::Card>,
    card_focus: FocusHandle,
    members_focus: FocusHandle,
    pane_focus: FocusHandle,
}

impl Detail {
    pub(super) fn reset_members(&mut self) {
        self.card = None;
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
            settings_open: false,
            repo_input,
            _repo_events: events,
            synced_chat: None,
            synced_placeholder: "owner/repo".into(),
            error: None,
            members_loaded: HashSet::new(),
            members_loading: None,
            members_error: None,
            _members_pending: None,
            card: None,
            card_focus: cx.focus_handle(),
            members_focus: cx.focus_handle(),
            pane_focus: cx.focus_handle(),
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
            return self.close_details(window, cx);
        } else {
            if self.active_chat(cx).is_none() {
                return;
            }
            self.detail.open = true;
        }
        self.detail.synced_chat = None;
        self.sync_detail(window, cx);
        self.history.remeasure();
        cx.notify();
    }

    pub(super) fn close_details(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.detail.open {
            self.detail.open = false;
            self.detail.card = None;
            self.detail.error = None;
            self.detail.members_loading = None;
            self.detail.members_error = None;
            self.detail._members_pending = None;
            if self.detail.pane_focus.contains_focused(window, cx) {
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
                self.detail.settings_open = false;
                self.detail.card = None;
                if self
                    .detail
                    .repo_input
                    .read(cx)
                    .focus_handle(cx)
                    .is_focused(window)
                {
                    self.focus.focus(window, cx);
                }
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
        let custom = has_repo_override || github_override.is_some() || linear_override.is_some();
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
        let headline = chat.headline.clone();
        let loading_members = self.detail.members_loading.as_deref() == Some(chat.id.as_str());
        let members_error = self.detail.members_error;

        let repo_focused = self
            .detail
            .repo_input
            .read(cx)
            .focus_handle(cx)
            .is_focused(window);
        let pane = div()
            .id("detail-pane")
            .test_support()
            .track_focus(&self.detail.pane_focus)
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
                    .when(overlay, |row| {
                        row.children(self.latest_button(chat, true, cx))
                    })
                    .child(
                        Button::new("close-details")
                            .xsmall()
                            .ghost()
                            .icon(IconName::PanelRightClose)
                            .accessibility_label("Close Inspector")
                            .tooltip("Close Inspector")
                            .on_click(cx.listener(|s, _, w, cx| s.close_details(w, cx))),
                    ),
            );
        if let Some(card) = &self.detail.card {
            return pane.child(self.member_card(card, overlay, cx));
        }

        let participants = &chat.participants;
        let mut people = Vec::new();
        let mut bots = Vec::new();
        for (i, member) in participants.iter().enumerate() {
            let name = member.username.to_ascii_lowercase();
            let marked = self.settings.bots.contains(&name);
            let is_bot = marked || self.timeline.bot_sender(&chat.id, &name);
            let group = if is_bot { &mut bots } else { &mut people };
            group.push(self.member_row(i, member.clone(), is_bot, marked, cx));
        }
        let heading = if bots.is_empty() { "Members" } else { "People" };
        pane.child(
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
                            .child(control_strip(cx, [
                                choice_segment(Button::new("detail-pin").xsmall().flex_1()
                                    .label(if pinned { "Pinned" } else { "Pin" }), pinned)
                                    .tooltip(if pinned { "Remove from pinned" } else { "Pin to the sidebar" })
                                    .on_click(cx.listener(move |s, _, _, cx| s.toggle_pin(&pin_id, cx))),
                                choice_segment(Button::new("detail-quiet").xsmall().flex_1()
                                    .label("Quiet feed"), quiet)
                                    .tooltip(if quiet { "Remove from quiet feeds" } else { "Make quiet feed" })
                                    .on_click(cx.listener(move |s, _, _, cx| s.toggle_quiet(&quiet_id, cx))),
                            ]).w_full())
                            .when(self.showing_thread(cx), |row| {
                                row.child(Switch::new("detail-people-only")
                                    .small()
                                    .mt_1()
                                    .checked(self.timeline.people_only.as_ref() == Some(&chat.id))
                                    .label("People only")
                                    .tooltip("Hide routine bot posts until you switch chats. Auto-read pauses.")
                                    .on_change(cx.listener(|s, _, _, cx| s.toggle_people_only(cx))))
                            })
                            .child(Switch::new("detail-compact-bots")
                                .small()
                                .mt_1()
                                .checked(channel_cfg.is_some_and(|c| c.compact_bots))
                                .label("Compact bots")
                                .tooltip("Group consecutive bot updates in this chat. Click a group or press Space to expand it.")
                                .on_change(cx.listener(move |s, checked: &bool, _, cx| {
                                    s.settings.update_channel(&feed_id, |c| c.compact_bots = *checked);
                                    s.timeline.reset_bot_view();
                                    s.save_settings(cx);
                                }))),
                    )
                    .child(
                        div()
                            .pt_2()
                            .border_t_1()
                            .border_color(theme.border)
                            .flex()
                            .flex_col()
                            .gap_2()
                            .child(Button::new("detail-settings")
                                .ghost()
                                .compact()
                                .xsmall()
                                .px_0()
                                .child(super::panel_label("Settings", cx)
                                    .id("detail-settings-label").test_support())
                                .when(custom && !self.detail.settings_open, |button| {
                                    button.child(status_chip("CUSTOM", None, cx).id("detail-custom").test_support())
                                })
                                .child(div().flex_1())
                                .child(Icon::new(if self.detail.settings_open { IconName::ChevronDown } else { IconName::ChevronRight }).xsmall())
                                .accessibility_label(if custom { "Custom conversation settings" } else { "Conversation settings" })
                                .tooltip("Repository and link previews for this chat")
                                .aria_expanded(self.detail.settings_open)
                                .on_click(cx.listener(|s, _, window, cx| {
                                    s.detail.settings_open = !s.detail.settings_open;
                                    if !s.detail.settings_open && s.detail.repo_input.read(cx).focus_handle(cx).is_focused(window) {
                                        s.focus.focus(window, cx);
                                    }
                                    cx.notify();
                                })))
                            .when(self.detail.settings_open, |panel| panel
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
                                ))),
                    )
                    .child(
                        div()
                            .pt_2()
                            .border_t_1()
                            .border_color(theme.border)
                            .flex()
                            .flex_col()
                            .gap_1()
                            .tab_group()
                            .track_focus(&self.detail.members_focus)
                            .tab_index(0)
                            .tab_stop(false)
                            .when(!people.is_empty() || bots.is_empty(), |list| {
                                list.child(super::panel_label(
                                    &format!("{heading} · {}", people.len()), cx,
                                ).id("detail-members-label").test_support())
                            })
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
                            .children(people)
                            .when(!bots.is_empty(), |list| {
                                list.child(super::panel_label(&format!("Bots · {}", bots.len()), cx)
                                    .when(bots.len() < participants.len(), |label| label.mt_2())
                                    .id("detail-bots-label").test_support())
                                    .children(bots)
                            }),
                    ),
            )
    }
    fn member_row(
        &self,
        i: usize,
        member: crate::chat::Participant,
        is_bot: bool,
        marked: bool,
        cx: &Context<Self>,
    ) -> AnyElement {
        let is_me = self
            .username
            .as_deref()
            .is_some_and(|u| u.eq_ignore_ascii_case(&member.username));
        let handle = if member.username.contains('@') {
            member.username.clone()
        } else {
            format!("@{}", member.username)
        };
        let hover = cx.theme().sidebar_accent;
        let row = div()
            .id(("detail-member", i))
            .when(crate::rpc::members::is_username(&member.username), |row| {
                let person = member.clone();
                row.role(Role::Button)
                    .tab_index(0)
                    .focus_visible(move |s| s.bg(hover))
                    .cursor_pointer()
                    .hover(move |s| s.bg(hover))
                    .on_click(cx.listener(move |s, _, w, cx| s.show_member(person.clone(), w, cx)))
            })
            .test_support()
            .aria_label(member.username.clone())
            .py_0p5()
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
                    div()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child("You"),
                )
            })
            .when(is_bot, |row| {
                row.child(Inbox::bot_badge(
                    Some(SharedString::from(format!("detail-bot-{}", member.username)).into()),
                    false,
                    cx,
                ))
            })
            .when_some(member.full_name, |row, full| {
                row.tooltip(move |w, cx| {
                    component::tooltip::Tooltip::new(full.clone()).build(w, cx)
                })
            });
        let can_toggle_bot = !is_me
            && !member.username.contains('@')
            && member.username != "Keybase"
            && (!is_bot || marked);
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
                        move |menu, _, _| menu.item(Inbox::bot_menu_item(user, marked, view)),
                        window,
                        cx,
                    );
                }),
            )
        })
        .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::Inbox;
    use crate::{init, preview};
    use gpui_kit::{AppContext, TestAppContext, base::Root, px, size, test::TestWindowExt};

    #[gpui_kit::test]
    fn inspector_groups_known_bots_and_preserves_member_targets(cx: &mut TestAppContext) {
        cx.update(init);
        let mut entity = None;
        let window = cx.open_window(size(px(1080.), px(640.)), |window, cx| {
            let view = cx.new(|cx| {
                let mut inbox = Inbox::new(preview::conversations(), window, cx);
                inbox.selected = Some("api".into());
                inbox.detail.open = true;
                inbox.settings.bots.extend(["eli".into(), "maya".into()]);
                inbox
            });
            entity = Some(view.clone());
            Root::new(view, window, cx)
        });
        let entity = entity.unwrap();
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            let page = |messages: Vec<crate::chat::Message>| crate::chat::ThreadPage {
                newest: messages.last().unwrap().id,
                events: messages.len(),
                messages,
                next: None,
                offline: false,
            };
            entity.update(cx, |inbox, cx| {
                let mut posts = preview::conversations().remove(0).messages;
                posts[1].author = "ELI (revoked)".into();
                posts[1].meta.bot = true;
                inbox.accept_history(page(posts), cx);
                assert!(!inbox.timeline.bot_sender("dm-1", "eli"));
            });
            window.render_frame(cx);
            let member_top = |i: usize| window.find(("detail-member", i)).bounds().top();
            let heading = window.find("detail-bots-label").bounds().top();
            assert!(member_top(2) < heading && heading < member_top(0));
            assert!(member_top(0) < member_top(1));
            assert!(window.find("detail-bot-eli").visible());
            assert!(window.find("detail-bot-maya").visible());
            entity.update(cx, |inbox, cx| {
                inbox.settings.bots.clear();
                let posts = preview::conversations().remove(0).messages.split_off(2);
                inbox.accept_history(page(posts), cx);
            });
            window.render_frame(cx);
            assert!(window.find("detail-bot-eli").visible());
            assert!(window.try_find("detail-bot-maya").is_none());
            assert!(
                window.find(("detail-member", 1usize)).bounds().top()
                    < window.find("detail-bots-label").bounds().top()
            );
            window.right_click(("detail-member", 0usize), cx);
            window.render_frame(cx);
            assert!(window.try_find("popup-menu").is_none());
            window.click(("detail-member", 0usize), cx);
            window.render_frame(cx);
            assert_eq!(window.find("member-card").label(), Some("eli"));
        })
        .unwrap();
    }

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
            w.click("detail-settings", cx);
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

            assert!(window.try_find("channel-repo").is_none());
            assert_eq!(window.find("detail-settings").expanded(), Some(false));
            let left = window.find("detail-members-label").bounds().left();
            assert_eq!(window.find("detail-settings-label").bounds().left(), left);
            let pin = window.find("detail-pin").bounds();
            let quiet = window.find("detail-quiet").bounds();
            assert_eq!(pin.top(), quiet.top());
            assert_eq!(pin.right() + px(1.), quiet.left());
            assert!(window.find(("detail-member", 0usize)).bounds().size.height <= px(28.));
            window.click("detail-settings", cx);
            assert_eq!(window.find("detail-settings").expanded(), Some(true));
            assert_eq!(window.find("detail-settings-label").bounds().left(), left);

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

            window.click("detail-settings", cx);
            assert!(window.find("detail-custom").visible());
            assert_eq!(window.find("detail-settings-label").bounds().left(), left);
            window.click("detail-settings", cx);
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
            window.click("channel-repo", cx);
            window.press("ctrl-tab", cx);
            window.render_frame(cx);
            assert_eq!(window.find("thread").label(), Some("forge #builds"));
            assert!(window.try_find("channel-repo").is_none());
            assert!(window.try_find("detail-custom").is_none());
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
