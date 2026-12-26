mod video;
mod viewer;
pub(super) use video::Video;

use super::{Backend, Conversation, Inbox};
use crate::chat::Message;
use crate::media::{CacheKey, Card, Item, State, Target};
use gpui_kit::{
    component::{
        ActiveTheme, IconName, Sizable,
        button::{Button, ButtonVariants},
        tooltip::Tooltip,
    },
    prelude::*,
    *,
};

#[derive(Clone, Copy)]
pub(super) enum Intent {
    Auto,
    Once,
    Always,
    UseGithubCli,
    Stop,
}

impl Inbox {
    pub(super) fn sync_media(&mut self, cx: &mut Context<Self>) {
        if self
            .video
            .as_ref()
            .is_some_and(|v| self.current_media(&v.chat, &v.item).is_none())
            && let Some(video) = self.video.take()
        {
            video.stop(cx);
        }
        if self.media.sync(&self.selected, &self.settings, cx) {
            self.history.remeasure();
        }
    }

    fn update_media(&mut self, key: CacheKey, state: State, cx: &mut Context<Self>) {
        // One canonical URL can appear in multiple rows of the current thread.
        let message = match &key {
            CacheKey::Link(_) => None,
            CacheKey::File(chat, item) if self.selected.as_ref() == Some(chat) => {
                Some(item.message)
            }
            CacheKey::Once(item) => Some(item.message),
            CacheKey::File(_, _) => None,
        };
        if self.media.set(key, state, cx) || message.is_none() {
            self.history.remeasure();
        } else if let Some(message) = message {
            self.remeasure_message(message);
        }
        cx.notify();
    }

    fn remeasure_message(&self, message: u32) {
        if let Some(chat) = self
            .chats
            .iter()
            .find(|chat| Some(&chat.id) == self.selected.as_ref())
            && let Ok(i) = chat.messages.binary_search_by_key(&message, |msg| msg.id)
        {
            self.history.remeasure_items(i..i + 1);
        }
    }

    fn current_media(&self, chat: &str, item: &Item) -> Option<&Message> {
        if self.selected.as_deref() != Some(chat) || self.media.chat.as_deref() != Some(chat) {
            return None;
        }
        // A deferred paint callback can run after an edit or deletion.
        let thread = self.chats.iter().find(|c| c.id == chat)?;
        let index = thread
            .messages
            .binary_search_by_key(&item.message, |m| m.id)
            .ok()?;
        let message = &thread.messages[index];
        Item::for_message(message, &self.settings.repository)
            .contains(item)
            .then_some(message)
    }

    pub(super) fn open_image(
        &self,
        chat: &str,
        item: &Item,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let Some(Backend(path)) = &self.backend else {
            return;
        };
        let Some(file) = self
            .current_media(chat, item)
            .and_then(|m| m.attachment.as_ref())
        else {
            return;
        };
        let Some(State::Ready(Card::Picture(image))) = self.media.state(item) else {
            return;
        };
        let source = (!file.oversized()).then(|| (path.clone(), chat.to_owned(), item.message));
        viewer::open(image.clone(), source, window, cx);
    }

    pub(super) fn dispatch_media(
        &mut self,
        chat: &str,
        item: Item,
        intent: Intent,
        cx: &mut Context<Self>,
    ) {
        let Some(Backend(path)) = &self.backend else {
            return;
        };
        if self.current_media(chat, &item).is_none() {
            return;
        }
        let path = path.clone();
        if item.video() && matches!(intent, Intent::Once) {
            let cached = self.media.video_bytes(&item);
            if let Some(old) = self.video.take() {
                old.stop(cx);
            }
            self.video = Some(Video::new(path, chat.to_owned(), item, cached, cx));
            self.history.remeasure();
            cx.notify();
            return;
        }
        let state = self.media.state(&item);
        let automatic = matches!(intent, Intent::Auto);
        if automatic && (state.is_some() || !item.auto(&self.settings)) {
            return;
        }
        let is_loading = matches!(state, Some(State::Loading { .. }));
        if matches!(intent, Intent::Stop) {
            if self.media.stop_motion(&item, cx) {
                self.history.remeasure();
            } else {
                self.remeasure_message(item.message);
            }
            cx.notify();
            return;
        }
        if matches!(intent, Intent::Once) && item.motion() && self.media.resume_motion(&item, cx) {
            self.remeasure_message(item.message);
            cx.notify();
            return;
        }
        if is_loading {
            return;
        }
        let busy = self.media.loading();
        // Pending auto loads get another chance on the next completed card's render.
        if busy >= 3 && automatic {
            return;
        }
        if busy >= 5 {
            self.update_media(
                CacheKey::new(chat, &item, &self.settings, true),
                State::Failed("Wait for the other previews to finish"),
                cx,
            );
            return;
        }
        if let (Intent::Always, Target::Link(card)) = (intent, &item.target)
            && !item.auto(&self.settings)
        {
            card.allow(&mut self.settings);
            self.save_settings(cx);
        }
        if matches!(intent, Intent::UseGithubCli) {
            self.settings.github_cli = true;
            self.save_settings(cx);
        }
        let github_cli = self.settings.github_cli;
        let key = CacheKey::new(chat, &item, &self.settings, !automatic);
        let chat = chat.to_owned();
        let request = item.clone();
        let motion = item.motion() && (!automatic || self.settings.autoplay);
        let job =
            cx.background_spawn(async move { request.load(path, chat, motion, github_cli).await });
        let pending = key.clone();
        let task = cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |inbox, cx| {
                inbox.update_media(
                    key,
                    match result {
                        Ok(card) => State::Ready(card),
                        Err(err) => State::Failed(err),
                    },
                    cx,
                );
            });
        });
        self.update_media(pending, State::Loading { _task: task }, cx);
    }

    fn preview_toggle(
        &self,
        chat: &Conversation,
        item: Item,
        label: String,
        collapsed: bool,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let hint = if collapsed {
            "Expand preview"
        } else {
            "Collapse preview"
        };
        let id = chat.id.clone();
        Button::new("toggle-preview")
            .xsmall()
            .compact()
            .ghost()
            .icon(if collapsed {
                IconName::ChevronRight
            } else {
                IconName::ChevronDown
            })
            .max_w_full()
            .accessibility_label(format!("{hint} for {label}"))
            .child(div().min_w_0().truncate().child(label))
            .aria_expanded(!collapsed)
            .tooltip(hint)
            .on_click(cx.listener(move |inbox, _, _, cx| {
                if inbox.selected.as_ref() == Some(&id) {
                    inbox.media.toggle_preview(&item);
                    inbox.remeasure_message(item.message);
                    cx.notify();
                }
            }))
    }

    pub(super) fn media_row(
        &self,
        chat: &Conversation,
        msg: &Message,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let mut view = div().min_w_0();
        if self.backend.is_none() || msg.id == 0 {
            return view;
        }
        for (index, item) in Item::for_message(msg, &self.settings.repository)
            .into_iter()
            .enumerate()
        {
            let mut card = div()
                .id(("media", index))
                .test_support()
                .mt_1()
                .min_w_0()
                .text_xs()
                .text_color(cx.theme().muted_foreground);
            if let Some(video) = &self.video
                && video.chat == chat.id
                && video.item == item
            {
                view = view.child(card.child(video.view.clone()));
                continue;
            }
            if let Target::Link(link) = &item.target
                && self.media.collapsed(&item)
            {
                let label = link.preview_label();
                view = view.child(card.child(self.preview_toggle(chat, item, label, true, cx)));
                continue;
            }
            let state = self.media.state(&item);
            let mut line = div().flex().flex_wrap().items_center().gap_1();
            if let Target::Link(link) = &item.target {
                if let Some(State::Ready(Card::Title(title))) = state {
                    let label = link.preview_label();
                    view = view.child(
                        card.bg(cx.theme().muted)
                            .rounded_md()
                            .border_l_2()
                            .border_color(cx.theme().border)
                            .px_2()
                            .py_1()
                            .child(self.preview_toggle(chat, item, label, false, cx))
                            .child(
                                div()
                                    .id("preview-title")
                                    .test_support()
                                    .text_color(cx.theme().foreground)
                                    .child(title.clone()),
                            ),
                    );
                    continue;
                }
                line = line.child(div().min_w_0().truncate().child(link.host().to_owned()));
            }
            let button = |label: &'static str, intent: Intent| {
                let key = item.clone();
                let id = chat.id.clone();
                Button::new(label)
                    .xsmall()
                    .compact()
                    .ghost()
                    .label(label)
                    .on_click(cx.listener(move |inbox, _, _, cx| {
                        inbox.dispatch_media(&id, key.clone(), intent, cx)
                    }))
            };
            match state {
                Some(State::Ready(Card::Picture(image) | Card::Video(image, _))) => {
                    let size = image.size(0);
                    let (w, h) = (size.width.0 as f32, size.height.0 as f32);
                    let scale = (480. / w).min(232. / h).min(1.);
                    let chat_id = chat.id.clone();
                    let key = item.clone();
                    card = card.child(
                        img(image.clone())
                            .id("image")
                            .object_fit(ObjectFit::Contain)
                            .test_support()
                            .when(
                                msg.attachment.as_ref().is_some_and(|a| a.is_image()),
                                |el| {
                                    el.cursor_pointer()
                                        .tooltip(|window, cx| {
                                            Tooltip::new("Double-click to enlarge")
                                                .build(window, cx)
                                        })
                                        .on_click(cx.listener(
                                            move |inbox, event: &ClickEvent, window, cx| {
                                                if event.click_count() == 2 {
                                                    inbox.open_image(&chat_id, &key, window, cx);
                                                }
                                            },
                                        ))
                                },
                            )
                            .h(px(h * scale))
                            .w(px(w * scale))
                            .max_w_full()
                            .rounded_md(),
                    );
                    if item.video() {
                        line = line.child(button("Play video", Intent::Once));
                        if image.frame_count() > 1 {
                            line = line.child(button("Stop preview", Intent::Stop));
                        }
                    } else if item.motion() {
                        line = if image.frame_count() > 1 {
                            line.child(button("Stop", Intent::Stop))
                        } else {
                            line.child(button("Play", Intent::Once))
                        };
                    }
                }
                Some(State::Loading { .. }) => line = line.child("Loading preview…"),
                None if item.auto(&self.settings) => {
                    // A virtual list constructs nearby rows for measurement. Fetch
                    // only when the card actually intersects the paint viewport.
                    let this = cx.weak_entity();
                    let id = chat.id.clone();
                    let key = item.clone();
                    line = line
                        .child(
                            canvas(
                                |_, _, _| (),
                                move |bounds, _, window, cx| {
                                    if bounds.intersects(&window.content_mask().bounds) {
                                        window.defer(cx, move |_, cx| {
                                            let _ = this.update(cx, |inbox, cx| {
                                                inbox.dispatch_media(&id, key, Intent::Auto, cx)
                                            });
                                        });
                                    }
                                },
                            )
                            .size(px(12.)),
                        )
                        .child("Preview");
                }
                other => {
                    if let Some(State::Failed(error)) = other {
                        line = line.child(*error);
                    }
                    line = match &item.target {
                        Target::File(_) if item.video() => {
                            line.child(button("Play video", Intent::Once))
                        }
                        Target::File(_) if item.motion() => {
                            line.child(button("Play", Intent::Once))
                        }
                        Target::File(_) => line.child(button("Load image", Intent::Once)),
                        Target::Link(card) => {
                            let failed = matches!(other, Some(State::Failed(_)));
                            let row = line
                                .child(
                                    button(
                                        if failed { "Retry" } else { "Load once" },
                                        Intent::Once,
                                    )
                                    .tooltip(format!(
                                        "Fetch this preview from {} without changing preferences",
                                        card.host()
                                    )),
                                )
                                .when(
                                    failed && card.is_github() && !self.settings.github_cli,
                                    |row| {
                                        row.child(
                                            button("Use GitHub CLI login", Intent::UseGithubCli)
                                                .tooltip(
                                                    "Use gh for GitHub previews across all chats",
                                                ),
                                        )
                                    },
                                );
                            if item.auto(&self.settings) {
                                row
                            } else {
                                row.child(
                                    button(card.allow_label(), Intent::Always)
                                        .tooltip(card.allow_hint()),
                                )
                            }
                        }
                    };
                }
            }
            view = view.child(card.child(line));
        }
        view
    }
}

#[cfg(test)]
mod tests {
    use super::{Backend, Card, Inbox, Item, State};
    use crate::{init, preview};
    use gpui_kit::{
        AppContext, RenderImage, TestAppContext, base::Root, px, size, test::TestWindowExt,
    };
    use std::sync::Arc;

    fn with_picture(
        cx: &mut TestAppContext,
        file: serde_json::Value,
    ) -> gpui_kit::WindowHandle<Root> {
        cx.update(init);
        cx.open_window(size(px(940.), px(620.)), |window, cx| {
            let view = cx.new(|cx| {
                let mut chats = preview::conversations();
                chats.truncate(1);
                let messages = &mut chats[0].messages;
                messages.truncate(2);
                messages[0].body = "https://example.org/news".into();
                messages[1].attachment = Some(serde_json::from_value(file).unwrap());
                let item = Item::for_message(&messages[1], "").remove(0);
                let mut inbox = Inbox::new(chats, window, cx);
                inbox.backend = Some(Backend("unused".into()));
                inbox.selected = Some("api".into());
                inbox.status = super::super::Status::Ready {
                    thread_offline: false,
                };
                inbox.history.reset(2);
                inbox.sync_media(cx);
                let frame = image::Frame::new(image::RgbaImage::new(900, 500));
                let picture = Arc::new(RenderImage::new(vec![frame]));
                inbox.media.set(
                    super::CacheKey::Once(item),
                    State::Ready(Card::Picture(picture)),
                    cx,
                );
                inbox
            });
            Root::new(view, window, cx)
        })
    }

    #[gpui_kit::test]
    fn github_preview_toggles_per_message_without_reloading(cx: &mut TestAppContext) {
        cx.update(init);
        let mut entity = None;
        let window = cx.open_window(size(px(940.), px(620.)), |window, cx| {
            let view = cx.new(|cx| {
                let mut chats = preview::conversations();
                let messages = &mut chats[0].messages;
                messages.truncate(2);
                for msg in messages.iter_mut() {
                    msg.body = "https://github.com/acme/dev/pull/7".into();
                }
                messages[0].meta.reactions = vec![(":+1:".into(), vec!["eli".into()])];
                let item = Item::for_message(&messages[0], "").remove(0);
                let mut inbox = Inbox::new(chats, window, cx);
                inbox.backend = Some(Backend("unused".into()));
                inbox.selected = Some("api".into());
                inbox.settings.github = true;
                inbox.history.reset(2);
                inbox.sync_media(cx);
                inbox.media.set(
                    super::CacheKey::new("api", &item, &inbox.settings, false),
                    State::Ready(Card::Title("PR #7 · open · Fix navigation".into())),
                    cx,
                );
                inbox
            });
            entity = Some(view.clone());
            Root::new(view, window, cx)
        });
        let view = entity.unwrap();
        cx.update_window(window.into(), |_, w, cx| {
            w.render_frame(cx);
            let first = ("message", 1usize);
            let second = ("message", 2usize);
            let height = w.find(first).bounds().size.height;
            assert!(w.within(first).find("preview-title").visible());
            let card = w.within(first).find(("media", 0usize)).bounds();
            assert!(w.within(first).find(("reaction", 0usize)).bounds().top() >= card.bottom());
            w.within(first).click("toggle-preview", cx);
            w.render_frame(cx);
            assert!(w.within(first).try_find("preview-title").is_none());
            assert!(w.within(second).find("preview-title").visible());
            assert!(w.find(first).bounds().size.height < height);
            let toggle = w.within(first).find("toggle-preview");
            assert_eq!(toggle.expanded(), Some(false));
            assert_eq!(
                toggle.label(),
                Some("Expand preview for GitHub · acme/dev#7")
            );
            w.within(first).click("toggle-preview", cx);
            w.render_frame(cx);
            assert!(w.within(first).find("preview-title").visible());
            assert_eq!(w.find(first).bounds().size.height, height);
            assert_eq!(view.read(cx).media.loading(), 0);
            assert!(view.read(cx).settings.github);

            w.within(first).click("toggle-preview", cx);
            w.within(second).click("toggle-preview", cx);
            // Drop the shared title but keep auto previews enabled for the next paint.
            view.update(cx, |s, cx| {
                s.settings.github = false;
                s.sync_media(cx);
                s.settings.github = true;
                cx.notify();
            });
            w.render_frame(cx);
            w.within(first).hover("toggle-preview", cx);
        })
        .unwrap();
        cx.update_window(window.into(), |_, w, cx| {
            w.render_frame(cx);
            assert_eq!(view.read(cx).media.loading(), 0);
            view.update(cx, |s, cx| {
                s.settings.github = false;
                s.sync_media(cx);
                cx.notify();
            });
            w.render_frame(cx);
            let first = ("message", 1usize);
            w.within(first).click("toggle-preview", cx);
            assert!(w.within(first).find("Load once").visible());
            assert!(w.within(first).find("Enable GitHub").visible());
            assert_eq!(view.read(cx).media.loading(), 0);
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn inline_animation_starts_paused_and_external_links_need_consent(cx: &mut TestAppContext) {
        let window = with_picture(
            cx,
            serde_json::json!({
                "object":{"mimeType":"image/gif","size":24}
            }),
        );
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            assert!(window.find("Load once").visible());
            assert!(window.find("Always allow").visible());
            assert!(window.find("Play").visible());
            assert!(window.try_find("Stop").is_none());
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn full_pane_panels_pause_video_and_chat_switch_stops_it(cx: &mut TestAppContext) {
        cx.update(init);
        let mut entity = None;
        let window = cx.open_window(size(px(940.), px(620.)), |window, cx| {
            let view = cx.new(|cx| {
                let mut chats = preview::conversations();
                chats[0].messages.truncate(2);
                chats[0].messages[1].attachment = Some(
                    serde_json::from_value(serde_json::json!({
                        "object":{"mimeType":"video/mp4","size":24},
                        "preview":{"mimeType":"image/png","size":12}
                    }))
                    .unwrap(),
                );
                let item = Item::for_message(&chats[0].messages[1], "").remove(0);
                let mut inbox = Inbox::new(chats, window, cx);
                inbox.backend = Some(Backend("unused".into()));
                inbox.selected = Some("api".into());
                inbox.status = super::super::Status::Ready {
                    thread_offline: false,
                };
                inbox.history.reset(2);
                inbox.sync_media(cx);
                let frame = image::Frame::new(image::RgbaImage::new(320, 180));
                inbox.media.set(
                    super::CacheKey::Once(item),
                    State::Ready(Card::Picture(Arc::new(RenderImage::new(vec![frame])))),
                    cx,
                );
                inbox
            });
            entity = Some(view.clone());
            Root::new(view, window, cx)
        });
        let view = entity.unwrap();
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            window.click("Play video", cx);
            view.update(cx, |inbox, cx| {
                inbox.video.as_ref().unwrap().start_for_test(cx);
                assert!(inbox.video.as_ref().unwrap().is_playing(cx));
            });
            // Find keeps the thread visible, so video stays playing.
            window.click("find-message", cx);
            assert!(view.read(cx).video.as_ref().unwrap().is_playing(cx));
            // Opening a full-pane overlay pauses playback without discarding the decoder.
            window.click("settings", cx);
            assert!(
                view.read(cx)
                    .video
                    .as_ref()
                    .unwrap()
                    .is_paused_with_decoder(cx)
            );
            // Starting a second play stops the previous player immediately.
            let first = view.read(cx).video.as_ref().unwrap().view.clone();
            window.click("close-panel", cx);
            window.render_frame(cx);
            view.update(cx, |inbox, cx| {
                let item = inbox.video.as_ref().unwrap().item.clone();
                inbox.dispatch_media("api", item, super::Intent::Once, cx);
            });
            assert!(first.read(cx).is_stopped());
            // Switching chats stops and clears the active player.
            let second = view.read(cx).video.as_ref().unwrap().view.clone();
            view.update(cx, |inbox, cx| inbox.open("builds".into(), cx));
            assert!(view.read(cx).video.is_none());
            assert!(second.read(cx).is_stopped());
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn video_uses_inline_controls_and_stop_restores_the_poster(cx: &mut TestAppContext) {
        let window = with_picture(
            cx,
            serde_json::json!({
                "object":{"mimeType":"video/mp4","size":24},
                "preview":{"mimeType":"image/png","size":12}
            }),
        );
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            assert!(window.find("image").visible());
            window.click("Play video", cx);
            window.render_frame(cx);
            assert!(window.find("stop-video").visible());
            window.click("stop-video", cx);
            window.render_frame(cx);
            assert!(window.find("image").visible());
            assert!(window.find("Play video").visible());
        })
        .unwrap();
        cx.run_until_parked();
        assert_eq!(cx.windows().len(), 1);
    }

    #[gpui_kit::test]
    fn double_click_opens_zoomable_window_and_shortcuts_only_close_it(cx: &mut TestAppContext) {
        let main = with_picture(
            cx,
            serde_json::json!({
                "object":{"mimeType":"image/png","size":crate::media::MAX_BYTES + 1},
                "preview":{"mimeType":"image/png","size":512}
            }),
        );
        cx.update_window(main.into(), |_, window, cx| {
            window.render_frame(cx);
            window.click("image", cx);
        })
        .unwrap();
        cx.run_until_parked();
        assert_eq!(cx.windows().len(), 1);
        let close = if cfg!(target_os = "macos") {
            "cmd-w"
        } else {
            "ctrl-w"
        };
        for shortcut in ["escape", close] {
            cx.update_window(main.into(), |_, window, cx| {
                window.double_click("image", cx);
            })
            .unwrap();
            cx.run_until_parked();
            assert_eq!(cx.windows().len(), 2);
            let viewer = cx
                .windows()
                .into_iter()
                .find(|w| w.window_id() != main.window_id())
                .unwrap();
            cx.update_window(viewer, |_, window, cx| {
                window.set_scale_factor(1.);
                window.render_frame(cx);
                window.click("100%", cx);
                window.render_frame(cx);
                assert_eq!(window.find("viewer-image").bounds().size.width, px(900.));
                window.click("200%", cx);
                window.render_frame(cx);
                assert_eq!(window.find("viewer-image").bounds().size.width, px(1800.));
                let center = window.find("image-viewport").bounds().center();
                let before = window.find("viewer-image").bounds().origin;
                window.drag(center, center - gpui_kit::point(px(90.), px(60.)), cx);
                window.render_frame(cx);
                let after = window.find("viewer-image").bounds().origin;
                assert!(after.x < before.x && after.y < before.y);
                window.click("Fit", cx);
                window.render_frame(cx);
                assert_eq!(
                    window.find("viewer-image").bounds().size,
                    window.find("image-viewport").bounds().size
                );
                window.press(shortcut, cx);
            })
            .unwrap();
            cx.run_until_parked();
            assert_eq!(cx.windows().len(), 1);
            assert_eq!(cx.windows()[0].window_id(), main.window_id());
        }
    }
}
