mod video;
mod viewer;
pub(super) use video::Video;
pub(super) use viewer::Viewer;

use super::{Backend, Conversation, Inbox, accent_segment, control_strip, segment};
use crate::chat::{ChatKind, Message};
use crate::media::{Attachment, CacheKey, Card, Item, Preview, State, Target};
use gpui_kit::{
    component::{
        ActiveTheme, Disableable, IconName, Sizable,
        button::{Button, ButtonVariants},
        tooltip::Tooltip,
    },
    prelude::*,
    *,
};
use std::{collections::HashMap, fs, os::unix::fs::PermissionsExt, path::PathBuf, sync::Arc};

const IMAGE_HINT: &str = "Click to preview · Double-click for a separate window";
pub(super) const MAX_MEDIA_LOADS: usize = 5;

pub(super) enum FileOp {
    Active { downloading: bool, _task: Task<()> },
    Status(&'static str),
}

impl FileOp {
    fn busy(&self) -> bool {
        matches!(self, Self::Active { .. })
    }
}

#[derive(Default)]
pub(super) struct FileOps {
    ops: HashMap<(String, u32), FileOp>,
    open_dir: Option<tempfile::TempDir>,
    open_seq: u64,
}

impl FileOps {
    pub(super) fn cleanup(&mut self) {
        self.ops.clear();
        self.open_dir = None;
    }

    fn next_open_path(&mut self, filename: &str) -> Result<PathBuf, &'static str> {
        let root = if let Some(dir) = &self.open_dir
            && dir.path().is_dir()
        {
            dir.path().to_path_buf()
        } else {
            let dir = tempfile::Builder::new()
                .prefix("keycap-open-")
                .permissions(fs::Permissions::from_mode(0o700))
                .tempdir()
                .map_err(|_| "Cannot create temporary folder")?;
            let path = dir.path().to_path_buf();
            self.open_dir = Some(dir);
            path
        };
        self.open_seq = self.open_seq.wrapping_add(1);
        let sub = root.join(self.open_seq.to_string());
        fs::create_dir(&sub).map_err(|_| "Cannot create temporary folder")?;
        fs::set_permissions(&sub, fs::Permissions::from_mode(0o700))
            .map_err(|_| "Cannot create temporary folder")?;
        Ok(sub.join(filename))
    }
}

#[derive(Clone, Copy)]
pub(super) enum Intent {
    Auto,
    Once,
    Always,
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
        let thread = self.chat(chat)?;
        let index = thread
            .messages
            .binary_search_by_key(&item.message, |m| m.id)
            .ok()?;
        let message = &thread.messages[index];
        Item::for_message(message, self.settings.repository_for(chat))
            .contains(item)
            .then_some(message)
    }

    pub(super) fn image_controls(
        &self,
        image: Stateful<Img>,
        chat: &str,
        item: &Item,
        filename: &str,
        cx: &Context<Self>,
    ) -> Stateful<Img> {
        let chat = chat.to_owned();
        let key = item.clone();
        image
            // Removing the builder clears GPUI's pending or visible hover hint
            // even if the pointer stays on the thumbnail behind the lightbox.
            .when(self.lightbox.is_none(), |image| {
                let hint = match filename {
                    "" => IMAGE_HINT.to_owned(),
                    name => format!("{name} · {IMAGE_HINT}"),
                };
                image.tooltip(move |window, cx| Tooltip::new(hint.clone()).build(window, cx))
            })
            .cursor_pointer()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|s, event: &MouseDownEvent, window, cx| {
                    // The second press can still hit the thumbnail before the
                    // lightbox paints. Its release may land on a different view.
                    if event.click_count == 2
                        && let Some(viewer) = s.lightbox.clone()
                    {
                        window.defer(cx, move |window, cx| {
                            viewer.update(cx, |v, cx| v.detach(window, cx));
                        });
                        cx.stop_propagation();
                    }
                }),
            )
            .on_click(cx.listener(move |s, event: &ClickEvent, w, cx| {
                if event.click_count() == 1 {
                    s.open_image(&chat, &key, w, cx);
                }
            }))
    }

    fn open_image(&mut self, chat: &str, item: &Item, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Backend(path)) = &self.backend else {
            return;
        };
        let Some(thread) = self.chat(chat) else {
            return;
        };
        let Ok(index) = thread
            .messages
            .binary_search_by_key(&item.message, |m| m.id)
        else {
            return;
        };
        if self.current_media(chat, item).is_none() {
            return;
        }
        let Some(State::Ready(Card::Picture(image))) = self.media.state(item, &self.settings)
        else {
            return;
        };
        let range = self.timeline.galleries.range(index);
        let placeholder = || {
            Arc::new(RenderImage::new(vec![::image::Frame::new(
                ::image::RgbaImage::new(1, 1),
            )]))
        };
        let mut slides = Vec::new();
        let mut current = 0;
        for msg in &thread.messages[range] {
            let Some(att) = msg.attachment.as_ref() else {
                continue;
            };
            let (preview, has_preview) = if msg.id == item.message {
                current = slides.len();
                (image.clone(), true)
            } else if let Some(msg_item) = Item::for_message(msg, "").into_iter().next()
                && let Some(State::Ready(Card::Picture(pic))) =
                    self.media.state(&msg_item, &self.settings)
            {
                (pic.clone(), true)
            } else {
                (placeholder(), false)
            };
            let source = if !att.oversized() {
                Some((path.clone(), chat.to_owned(), msg.id, false))
            } else if !has_preview && att.gallery_image() {
                Some((path.clone(), chat.to_owned(), msg.id, true))
            } else {
                None
            };
            slides.push(viewer::Slide {
                preview,
                source,
                filename: att.raw_filename().map(str::to_owned),
            });
        }
        if !slides.is_empty() {
            if let Some(video) = &self.video {
                video.pause(cx);
            }
            self.confirm_quit = false;
            let host = cx.weak_entity();
            self.lightbox = Some(cx.new(|cx| Viewer::new(slides, current, Some(host), window, cx)));
            cx.notify();
        }
    }

    fn save_attachment(
        &mut self,
        chat_id: String,
        msg_id: u32,
        filename: String,
        cx: &mut Context<Self>,
    ) {
        let Some(Backend(socket)) = self.backend.clone() else {
            return;
        };
        let key = (chat_id.clone(), msg_id);
        if self.file_ops.ops.get(&key).is_some_and(FileOp::busy) {
            return;
        }
        let dir = std::env::home_dir()
            .map(|h| h.join("Downloads"))
            .filter(|d| d.is_dir())
            .or_else(std::env::home_dir)
            .unwrap_or_else(std::env::temp_dir);
        let receiver = cx.prompt_for_new_path(&dir, Some(&filename));
        let insert_key = key.clone();
        let task = cx.spawn(async move |this, cx| {
            let dest = match receiver.await {
                Ok(Ok(Some(path))) => path,
                Ok(Ok(None)) => {
                    let _ = this.update(cx, |s, cx| {
                        s.file_ops.ops.remove(&key);
                        cx.notify();
                    });
                    return;
                }
                Ok(Err(_)) | Err(_) => {
                    let _ = this.update(cx, |s, cx| {
                        s.file_ops
                            .ops
                            .insert(key, FileOp::Status("Could not open save dialog"));
                        cx.notify();
                    });
                    return;
                }
            };
            let _ = this.update(cx, |s, cx| {
                if let Some(FileOp::Active { downloading, .. }) = s.file_ops.ops.get_mut(&key) {
                    *downloading = true;
                }
                cx.notify();
            });
            let downloaded = cx
                .background_spawn(crate::media::download_file(socket, chat_id, msg_id))
                .await;
            let status = match downloaded {
                Ok(bytes) => match cx
                    .background_spawn(async move {
                        crate::media::write_quarantined_atomic(&dest, &bytes)
                    })
                    .await
                {
                    Ok(()) => "Saved",
                    Err(_) => "Could not save file",
                },
                Err(err) => err,
            };
            let _ = this.update(cx, |s, cx| {
                s.file_ops.ops.insert(key, FileOp::Status(status));
                cx.notify();
            });
        });
        self.file_ops.ops.insert(
            insert_key,
            FileOp::Active {
                downloading: false,
                _task: task,
            },
        );
        cx.notify();
    }

    fn open_attachment(
        &mut self,
        chat_id: String,
        msg_id: u32,
        filename: String,
        cx: &mut Context<Self>,
    ) {
        let Some(Backend(socket)) = self.backend.clone() else {
            return;
        };
        let key = (chat_id.clone(), msg_id);
        if self.file_ops.ops.get(&key).is_some_and(FileOp::busy) {
            return;
        }
        let dest = match self.file_ops.next_open_path(&filename) {
            Ok(path) => path,
            Err(err) => {
                self.file_ops.ops.insert(key, FileOp::Status(err));
                cx.notify();
                return;
            }
        };
        let insert_key = key.clone();
        let task = cx.spawn(async move |this, cx| {
            let downloaded = cx
                .background_spawn(crate::media::download_file(socket, chat_id, msg_id))
                .await;
            let status = match downloaded {
                Ok(bytes) => {
                    let target = dest.clone();
                    let written = cx
                        .background_spawn(async move {
                            crate::media::write_quarantined_private(&target, &bytes)
                        })
                        .await;
                    match written {
                        Ok(()) => {
                            let launched = cx
                                .background_spawn(async move {
                                    if !dest.is_absolute() {
                                        return false;
                                    }
                                    #[cfg(target_os = "macos")]
                                    {
                                        std::process::Command::new("open")
                                            .arg("--")
                                            .arg(&dest)
                                            .env_remove("KEYCAP_GITHUB_TOKEN")
                                            .env_remove("KEYCAP_LINEAR_API_KEY")
                                            .stdin(std::process::Stdio::null())
                                            .stdout(std::process::Stdio::null())
                                            .stderr(std::process::Stdio::null())
                                            .status()
                                            .is_ok_and(|s| s.success())
                                    }
                                    #[cfg(not(target_os = "macos"))]
                                    {
                                        // xdg-open rejects "--" (absolute paths start with "/") and
                                        // can stay in the foreground on minimal WMs until the app closes.
                                        std::process::Command::new("xdg-open")
                                            .arg(&dest)
                                            .env_remove("KEYCAP_GITHUB_TOKEN")
                                            .env_remove("KEYCAP_LINEAR_API_KEY")
                                            .stdin(std::process::Stdio::null())
                                            .stdout(std::process::Stdio::null())
                                            .stderr(std::process::Stdio::null())
                                            .spawn()
                                            .is_ok()
                                    }
                                })
                                .await;
                            if launched {
                                "Opened"
                            } else {
                                "Could not open file"
                            }
                        }
                        Err(_) => "Could not write file",
                    }
                }
                Err(err) => err,
            };
            let _ = this.update(cx, |s, cx| {
                s.file_ops.ops.insert(key, FileOp::Status(status));
                cx.notify();
            });
        });
        self.file_ops.ops.insert(
            insert_key,
            FileOp::Active {
                downloading: true,
                _task: task,
            },
        );
        cx.notify();
    }

    fn file_card(
        &self,
        chat: &Conversation,
        msg: &Message,
        att: &Attachment,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let theme = cx.theme();
        let filename = att.safe_filename();
        let size_label = crate::media::format_bytes(att.size());
        let subtitle = if att.oversized() {
            format!("{size_label} · Over 24 MiB")
        } else {
            size_label
        };
        let key = (chat.id.clone(), msg.id);
        let op = self.file_ops.ops.get(&key);
        let loading = op.is_some_and(FileOp::busy);
        let status = match op {
            Some(FileOp::Active {
                downloading: false, ..
            }) => Some("Saving…"),
            Some(FileOp::Active {
                downloading: true, ..
            }) => Some("Downloading…"),
            Some(FileOp::Status(s)) => Some(*s),
            None => None,
        };
        let chat_save = chat.id.clone();
        let file_save = filename.clone();
        let chat_open = chat.id.clone();
        let file_open = filename.clone();
        let msg_id = msg.id;
        div()
            .id("file-card")
            .test_support()
            .mt_1()
            .px_3()
            .py_2()
            .max_w(px(460.))
            .rounded(theme.radius)
            .bg(theme.muted)
            .border_1()
            .border_color(theme.border)
            .flex()
            .items_center()
            .gap_3()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .truncate()
                            .font_weight(FontWeight::MEDIUM)
                            .child(filename),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .truncate()
                            .child(match status {
                                Some(s) if !subtitle.is_empty() => format!("{subtitle} · {s}"),
                                Some(s) => s.to_owned(),
                                None => subtitle,
                            }),
                    ),
            )
            .when(!att.oversized(), |card| {
                card.child(
                    Button::new("save-attachment")
                        .xsmall()
                        .label("Save…")
                        .disabled(loading)
                        .on_click(cx.listener(move |s, _, _, cx| {
                            s.save_attachment(chat_save.clone(), msg_id, file_save.clone(), cx);
                        })),
                )
                .when(att.can_open_externally(), |card| {
                    card.child(
                        Button::new("open-attachment")
                            .xsmall()
                            .ghost()
                            .label("Open")
                            .disabled(loading)
                            .on_click(cx.listener(move |s, _, _, cx| {
                                s.open_attachment(chat_open.clone(), msg_id, file_open.clone(), cx);
                            })),
                    )
                })
            })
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
        let state = self.media.state(&item, &self.settings);
        let automatic = matches!(intent, Intent::Auto);
        if automatic && (state.is_some() || !item.auto(Some(chat), &self.settings)) {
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
        if busy >= MAX_MEDIA_LOADS {
            self.update_media(
                CacheKey::new(chat, &item, &self.settings, true),
                State::Failed("Wait for the other previews to finish"),
                cx,
            );
            return;
        }
        if let (Intent::Always, Target::Link(card)) = (intent, &item.target)
            && !item.auto(Some(chat), &self.settings)
        {
            card.allow_for(chat, &mut self.settings);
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

    // Channel-wide consent lives in Inspector. Keep one-off requests in message actions.
    pub(super) fn manual_github<'a>(
        &self,
        chat: &Conversation,
        item: &'a Item,
    ) -> Option<(&'a str, &'a str)> {
        let Target::Link(Preview::GitHub(api)) = &item.target else {
            return None;
        };
        (chat.kind == ChatKind::Channel && !item.auto(Some(&chat.id), &self.settings))
            .then(|| Preview::github_reference(api))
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
        if let Some(att) = msg.attachment.as_ref().filter(|a| a.is_document()) {
            view = view.child(self.file_card(chat, msg, att, cx));
        }
        for (index, item) in Item::for_message(msg, self.settings.repository_for(&chat.id))
            .into_iter()
            .enumerate()
        {
            let manual_github = self.manual_github(chat, &item).is_some();
            let state = self.media.state(&item, &self.settings);
            // Messages without a … menu (such as revoked senders) still need Load once.
            if manual_github && msg.can_react() && state.is_none() {
                continue;
            }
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
                view = view.child(
                    card.flex()
                        .items_center()
                        .justify_start()
                        .child(self.preview_toggle(chat, item, label, true, cx)),
                );
                continue;
            }
            let mut line = div().flex().flex_wrap().items_center().gap_1();
            if let Target::Link(link) = &item.target {
                if let Some(State::Ready(Card::Title(title))) = state {
                    let theme = cx.theme();
                    let label = link.preview_label();
                    let structured = (!matches!(link, crate::media::Preview::Page(_)))
                        .then(|| parse_issue_card(title))
                        .flatten();
                    if let Some((reference, status, subject)) = structured {
                        let repeated = link.is_github()
                            && msg.body.lines().any(|line| {
                                line.trim_end().strip_suffix(subject).is_some_and(|prefix| {
                                    prefix.is_empty() || prefix.ends_with(": ")
                                })
                            });
                        let accent = issue_status_color(status, theme);
                        let badge_fg = Inbox::readable_accent(accent, theme.is_dark());
                        let state_label = format_status_label(status);
                        let badge = if let Some(kind) = reference
                            .split_whitespace()
                            .next()
                            .filter(|k| matches!(*k, "PR" | "Issue"))
                        {
                            format!("{kind} · {state_label}")
                        } else {
                            state_label
                        };
                        view = view.child(
                            card.max_w(px(520.))
                                .bg(theme.sidebar)
                                .rounded(theme.radius)
                                .border_1()
                                .border_color(theme.border)
                                .px_2p5()
                                .when_else(repeated, |el| el.py_1(), |el| el.py_2())
                                .flex()
                                .gap_2p5()
                                .child(div().w(px(2.)).flex_shrink_0().bg(accent))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .flex()
                                        .flex_col()
                                        .gap_1()
                                        .child(
                                            div()
                                                .flex()
                                                .items_center()
                                                .justify_between()
                                                .gap_2()
                                                .child(
                                                    div()
                                                        .min_w_0()
                                                        .flex_1()
                                                        .flex()
                                                        .items_center()
                                                        .justify_start()
                                                        .child(self.preview_toggle(
                                                            chat, item, label, false, cx,
                                                        )),
                                                )
                                                .child(
                                                    div()
                                                        .id("preview-status")
                                                        .test_support()
                                                        .flex_shrink_0()
                                                        .px_1p5()
                                                        .py_0p5()
                                                        .rounded(theme.radius)
                                                        .border_1()
                                                        .border_color(accent.opacity(0.35))
                                                        .bg(accent.opacity(0.14))
                                                        .font_family(theme.mono_font_family.clone())
                                                        .text_color(badge_fg)
                                                        .text_size(px(10.))
                                                        .line_height(px(12.))
                                                        .font_weight(FontWeight::SEMIBOLD)
                                                        .flex()
                                                        .items_center()
                                                        .gap_1()
                                                        .child(
                                                            div()
                                                                .size(px(5.))
                                                                .rounded(theme.radius)
                                                                .bg(accent),
                                                        )
                                                        .child(badge.to_ascii_uppercase()),
                                                ),
                                        )
                                        .when(!repeated, |column| {
                                            column.child(
                                                div()
                                                    .id("preview-title")
                                                    .test_support()
                                                    .text_sm()
                                                    .font_weight(FontWeight::MEDIUM)
                                                    .text_color(theme.foreground)
                                                    .child(subject.to_owned()),
                                            )
                                        }),
                                ),
                        );
                    } else {
                        view =
                            view.child(
                                card.max_w(px(520.))
                                    .bg(theme.sidebar)
                                    .rounded(theme.radius)
                                    .border_1()
                                    .border_color(theme.border)
                                    .px_3()
                                    .py_2()
                                    .flex()
                                    .flex_col()
                                    .gap_1()
                                    .child(
                                        div().flex().items_center().justify_start().child(
                                            self.preview_toggle(chat, item, label, false, cx),
                                        ),
                                    )
                                    .child(
                                        div()
                                            .id("preview-title")
                                            .test_support()
                                            .text_sm()
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(theme.foreground)
                                            .child(title.clone()),
                                    ),
                            );
                    }
                    continue;
                }
                let source = if link.is_github() && matches!(state, Some(State::Failed(_))) {
                    link.preview_label()
                } else {
                    link.host().to_owned()
                };
                line = line.child(div().min_w_0().truncate().child(source));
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
                    card = card.child(
                        img(image.clone())
                            .id("image")
                            .object_fit(ObjectFit::Contain)
                            .when(
                                msg.attachment.as_ref().is_some_and(|a| a.is_image()),
                                |el| self.image_controls(el, &chat.id, &item, "", cx),
                            )
                            .test_support()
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
                None if item.auto(Some(&chat.id), &self.settings) => {
                    // A virtual list constructs nearby rows for measurement. Fetch
                    // only when the card actually intersects the paint viewport.
                    let id = chat.id.clone();
                    let key = item.clone();
                    line = line
                        .child(
                            super::on_visible(cx, move |inbox, cx| {
                                inbox.dispatch_media(&id, key, Intent::Auto, cx)
                            })
                            .size(px(12.)),
                        )
                        .child("Preview");
                }
                other => {
                    if let Some(State::Failed(error)) = other {
                        line = line.child(div().id("preview-error").test_support().child(*error));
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
                            let action = if let Some(State::Failed(error)) = other
                                && card.is_github()
                            {
                                let label = card.preview_label();
                                let mut hint = format!("{label} · {error}");
                                if !self.settings.github_cli {
                                    hint.push_str("\nFor private repositories, see Use GitHub CLI login in Preferences.");
                                }
                                button("Retry", Intent::Once)
                                    .accessibility_label(format!("Retry {label} · {error}"))
                                    .tooltip(hint)
                            } else {
                                let failed = matches!(other, Some(State::Failed(_)));
                                button(if failed { "Retry" } else { "Load once" }, Intent::Once)
                                    .tooltip(format!(
                                        "Fetch this preview from {} without changing preferences",
                                        card.host()
                                    ))
                            };
                            if manual_github || item.auto(Some(&chat.id), &self.settings) {
                                line.child(action)
                            } else {
                                let allow = button(card.allow_label(), Intent::Always)
                                    .tooltip(card.allow_hint_for(&chat.id, &self.settings));
                                line.child(control_strip(
                                    cx,
                                    [
                                        accent_segment(action, cx)
                                            .font_weight(FontWeight::SEMIBOLD),
                                        segment(allow),
                                    ],
                                ))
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

fn parse_issue_card(title: &str) -> Option<(&str, &str, &str)> {
    let mut parts = title.splitn(3, " · ");
    let reference = parts.next()?.trim();
    let status = parts.next()?.trim();
    let subject = parts.next()?.trim();
    if reference.is_empty() || status.is_empty() || subject.is_empty() {
        return None;
    }
    Some((reference, status, subject))
}

fn issue_status_color(status: &str, theme: &gpui_kit::component::Theme) -> Hsla {
    match status.to_ascii_lowercase().as_str() {
        "open" | "done" | "completed" => theme.green,
        "merged" => theme.magenta,
        "closed" | "canceled" | "cancelled" | "duplicate" => theme.red,
        "in progress" | "started" => theme.yellow,
        "in review" | "review" => theme.blue,
        _ => theme.muted_foreground,
    }
}

fn format_status_label(status: &str) -> String {
    let mut chars = status.chars();
    match chars.next() {
        Some(first) => {
            let mut label = String::with_capacity(status.len());
            label.extend(first.to_uppercase());
            label.push_str(chars.as_str());
            label
        }
        None => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::{Backend, Card, Inbox, Item, State, format_status_label, parse_issue_card};
    use crate::{init, preview};
    use gpui_kit::{
        AppContext, RenderImage, TestAppContext, base::Root, px, size, test::TestWindowExt,
    };
    use std::sync::Arc;

    #[test]
    fn issue_card_parser_extracts_reference_status_and_subject() {
        assert_eq!(
            parse_issue_card("PR #42 · merged · Add theme support · extra"),
            Some(("PR #42", "merged", "Add theme support · extra"))
        );
        assert_eq!(format_status_label("merged"), "Merged");
        assert_eq!(format_status_label("In Progress"), "In Progress");
        assert_eq!(parse_issue_card("Plain web page title"), None);
    }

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
                let frame = image::Frame::new(image::RgbaImage::new(1800, 1000));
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
            // The old collapse state must not leave a control behind when cards are off.
            assert!(w.try_find("toggle-preview").is_none());
            assert!(w.try_find(("media", 0usize)).is_none());
            assert_eq!(view.read(cx).media.loading(), 0);
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn github_bot_posts_keep_status_and_retry_without_repeating_title_or_login(
        cx: &mut TestAppContext,
    ) {
        cx.update(init);
        let window = cx.open_window(size(px(940.), px(620.)), |window, cx| {
            let view = cx.new(|cx| {
                let mut chats = preview::conversations();
                let messages = &mut chats[0].messages;
                messages.truncate(2);
                messages[0].body =
                    "Approved: Fix navigation\nhttps://github.com/acme/dev/pull/7".into();
                messages[1].body = "https://github.com/acme/dev/pull/8".into();
                let first = Item::for_message(&messages[0], "").remove(0);
                let second = Item::for_message(&messages[1], "").remove(0);
                let mut inbox = Inbox::new(chats, window, cx);
                inbox.backend = Some(Backend("unused".into()));
                inbox.selected = Some("api".into());
                inbox.history.reset(2);
                inbox.sync_media(cx);
                inbox.media.set(
                    super::CacheKey::Once(first),
                    State::Ready(Card::Title("PR #7 · open · Fix navigation".into())),
                    cx,
                );
                inbox.media.set(
                    super::CacheKey::Once(second),
                    State::Failed("Private or missing repository or item"),
                    cx,
                );
                inbox
            });
            Root::new(view, window, cx)
        });
        cx.update_window(window.into(), |_, w, cx| {
            w.render_frame(cx);
            let first = ("message", 1usize);
            assert!(w.within(first).find("preview-status").visible());
            assert!(w.within(first).try_find("preview-title").is_none());
            let second = ("message", 2usize);
            assert_eq!(
                w.within(second).find("Retry").label(),
                Some("Retry GitHub · acme/dev#8 · Private or missing repository or item")
            );
            assert!(w.within(second).find("preview-error").visible());
            assert!(w.within(second).try_find("Enable GitHub").is_none());
            assert!(w.try_find("Use GitHub CLI login").is_none());
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn github_controls_stay_available_in_dms_and_posts_without_actions(cx: &mut TestAppContext) {
        cx.update(init);
        for (dm, failed) in [(true, false), (true, true), (false, false)] {
            let window = cx.open_window(size(px(720.), px(620.)), |window, cx| {
                let view = cx.new(|cx| {
                    let mut chat = preview::conversations().remove(if dm { 1 } else { 0 });
                    chat.messages.truncate(1);
                    chat.messages[0].meta.text = dm;
                    chat.messages[0].body = "https://github.com/acme/dev/pull/7".into();
                    let id = chat.id.clone();
                    let mut inbox = Inbox::new(vec![chat], window, cx);
                    inbox.backend = Some(Backend("unused".into()));
                    inbox.selected = Some(id);
                    inbox.sync_media(cx);
                    if failed {
                        let item = Item::for_message(&inbox.chats[0].messages[0], "").remove(0);
                        inbox.media.set(
                            super::CacheKey::Once(item),
                            State::Failed("Private or missing repository or item"),
                            cx,
                        );
                    }
                    inbox
                });
                Root::new(view, window, cx)
            });
            cx.update_window(window.into(), |_, w, cx| {
                w.render_frame(cx);
                let action = w.find(if failed { "Retry" } else { "Load once" });
                assert!(action.visible());
                if dm {
                    let allow = w.find("Enable GitHub").bounds();
                    assert_eq!(action.bounds().top(), allow.top());
                    assert_eq!(action.bounds().right() + px(1.), allow.left());
                    assert!(allow.right() <= px(720.));
                }
                assert_eq!(w.try_find("Enable GitHub").is_some(), dm);
            })
            .unwrap();
        }
    }

    #[gpui_kit::test]
    fn disabled_github_cards_offer_each_link_in_message_actions_only(cx: &mut TestAppContext) {
        cx.update(init);
        let repo = "org/long-repository-name-that-cannot-fit-next-to-the-issue-number";
        let mut entity = None;
        let window = cx.open_window(size(px(940.), px(620.)), |window, cx| {
            let view = cx.new(|cx| {
                let mut chats = preview::conversations();
                let messages = &mut chats[0].messages;
                messages.truncate(2);
                messages[0].body = format!("https://github.com/{repo}/pull/12345 and #12346");
                messages[1].body = "https://github.com/acme/dev/pull/7".into();
                let mut inbox = Inbox::new(chats, window, cx);
                inbox.backend = Some(Backend("unused".into()));
                inbox.selected = Some("api".into());
                inbox.status = super::super::Status::Ready {
                    thread_offline: false,
                };
                inbox.settings.github = true;
                inbox.settings.repository = repo.into();
                inbox.settings.bots.insert("maya".into());
                inbox
                    .settings
                    .update_channel("api", |c| c.compact_bots = true);
                inbox.settings.sidebar_width_rem = 19.25;
                inbox.detail.members_loaded.insert("api".into());
                inbox.detail.open = true;
                inbox
                    .settings
                    .update_channel("api", |c| c.github = Some(false));
                inbox.history.reset(2);
                inbox.sync_media(cx);
                inbox
            });
            entity = Some(view.clone());
            Root::new(view, window, cx)
        });
        let view = entity.unwrap();
        cx.update_window(window.into(), |_, w, cx| {
            w.render_frame(cx);
            assert!(w.try_find(("media", 0usize)).is_none());
            assert!(w.try_find("Load once").is_none());
            assert!(w.try_find("Enable GitHub").is_none());
            w.within(("message", 1usize)).hover("compact-post", cx);
            let row = w.within(("message", 1usize));
            let reply = row.find("message-reply").bounds();
            assert!(reply.left() >= row.find("compact-post").bounds().right());
            assert!(
                row.find("message-actions").bounds().right()
                    <= w.find("detail-pane").bounds().left()
            );
            w.within(("message", 1usize)).click("message-actions", cx);
            w.render_frame(cx);
            // At the docking threshold only the repository may truncate.
            let left = w.find("sidebar").bounds().right();
            let right = w.find("detail-pane").bounds().left();
            assert_eq!(right - left, w.rem_size() * 22.);
            for (index, number) in [(0usize, 12345), (1, 12346)] {
                let label = format!("Preview once · GitHub · {repo}#{number}");
                let id = ("preview-once", index);
                let button = w.find(id);
                assert_eq!(button.label(), Some(label.as_str()));
                let bounds = button.bounds();
                let suffix = w.within(id).find("preview-number").bounds();
                assert!(left <= bounds.left() && bounds.right() <= right);
                assert!(suffix.right() <= bounds.right() && suffix.size.width > px(0.));
            }
            assert_eq!(view.read(cx).media.loading(), 0);
            // Exercise the real click without contacting GitHub.
            view.update(cx, |s, cx| {
                let mut items = Item::for_message(&s.chats[0].messages[0], repo);
                // A previously collapsed card should reopen on an explicit request.
                s.media.toggle_preview(&items[1]);
                let mut pending = items.remove(0);
                for id in (10..).take(super::MAX_MEDIA_LOADS) {
                    pending.message = id;
                    let task = cx.background_spawn(std::future::pending());
                    s.media.set(
                        super::CacheKey::Once(pending.clone()),
                        State::Loading { _task: task },
                        cx,
                    );
                }
            });
            assert!(w.try_find("compact-post").is_some());
            w.click(("preview-once", 1usize), cx);
            w.render_frame(cx);
            assert!(w.try_find("collapse-bot").is_some());
            let first = ("message", 1usize);
            assert!(w.try_find(("preview-once", 1usize)).is_none());
            assert!(w.within(first).try_find(("media", 0usize)).is_none());
            assert!(w.within(first).find(("media", 1usize)).visible());
            assert!(w.within(first).find("Retry").visible());
            assert!(w.try_find("Enable GitHub").is_none());
            let settings = &view.read(cx).settings;
            assert!(settings.github && !settings.github_for(Some("api")));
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
        cx.simulate_window_resize(window.into(), size(px(720.), px(620.)));
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            assert!(window.find("Load once").visible());
            assert!(window.find("Always allow").visible());
            let once = window.find("Load once").bounds();
            let allow = window.find("Always allow").bounds();
            assert_eq!(once.top(), allow.top());
            assert_eq!(once.bottom(), allow.bottom());
            assert_eq!(once.right() + px(1.), allow.left());
            assert!(allow.right() <= window.find(("message", 1usize)).bounds().right());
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
            window.click("kb-find", cx);
            assert!(view.read(cx).video.as_ref().unwrap().is_playing(cx));
            // Opening a full-pane overlay pauses playback without discarding the decoder.
            window.click("kb-settings", cx);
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

    fn picture_inbox(
        cx: &TestAppContext,
        main: gpui_kit::WindowHandle<Root>,
    ) -> gpui_kit::Entity<Inbox> {
        cx.read(|cx| {
            main.read(cx)
                .unwrap()
                .view()
                .clone()
                .downcast::<Inbox>()
                .unwrap()
        })
    }

    #[gpui_kit::test]
    fn quit_confirmation_replaces_lightbox_and_restores_keyboard_focus(cx: &mut TestAppContext) {
        let main = with_picture(
            cx,
            serde_json::json!({
                "object":{"mimeType":"image/png","size":512},
                "preview":{"mimeType":"image/png","size":128}
            }),
        );
        let view = picture_inbox(cx, main);
        cx.update_window(main.into(), |_, w, cx| {
            w.render_frame(cx);
            w.click("composer", cx);
            w.input("unfinished note", cx);
            w.click("image", cx);
            assert!(w.find("viewer-image").visible());
            assert!(!view.update(cx, Inbox::can_close));
            w.render_frame(cx);
            assert!(w.try_find("viewer-image").is_none());
            w.click("stay", cx);
            assert!(view.read(cx).focus.contains_focused(w, cx));
            assert!(view.read(cx).has_unsent_drafts(cx));
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn double_click_before_the_next_frame_still_pops_out(cx: &mut TestAppContext) {
        check_fast_double_click(cx, false);
    }

    #[gpui_kit::test]
    fn redraw_during_the_second_click_still_pops_out(cx: &mut TestAppContext) {
        check_fast_double_click(cx, true);
    }

    fn check_fast_double_click(cx: &mut TestAppContext, redraw: bool) {
        use gpui_kit::{InputEvent, MouseButton, MouseDownEvent, MouseUpEvent};
        let main = with_picture(
            cx,
            serde_json::json!({
                "object":{"mimeType":"image/png","size":512},
                "preview":{"mimeType":"image/png","size":128}
            }),
        );
        cx.update_window(main.into(), |_, w, cx| {
            w.render_frame(cx);
            w.hover("image", cx);
            let position = w.find("image").bounds().center();
            let button = MouseButton::Left;
            let modifiers = w.modifiers();
            for click_count in 1..=2 {
                w.dispatch_event(
                    MouseDownEvent {
                        button,
                        position,
                        modifiers,
                        click_count,
                        first_mouse: false,
                    }
                    .to_platform_input(),
                    cx,
                );
                if redraw && click_count == 2 {
                    w.render_frame(cx);
                }
                w.dispatch_event(
                    MouseUpEvent {
                        button,
                        position,
                        modifiers,
                        click_count,
                    }
                    .to_platform_input(),
                    cx,
                );
            }
        })
        .unwrap();
        cx.run_until_parked();
        assert_eq!(cx.windows().len(), 2);
        cx.update_window(main.into(), |_, w, cx| {
            w.render_frame(cx);
            assert!(w.try_find("viewer-image").is_none());
        })
        .unwrap();
    }

    fn preview_only_picture(cx: &mut TestAppContext) -> gpui_kit::WindowHandle<Root> {
        with_picture(
            cx,
            serde_json::json!({
                "object":{"mimeType":"image/png","size":crate::media::MAX_BYTES + 1},
                "preview":{"mimeType":"image/png","size":512}
            }),
        )
    }

    #[gpui_kit::test]
    fn thumbnail_hint_closes_when_lightbox_opens(cx: &mut TestAppContext) {
        let hint = std::rc::Rc::new(std::cell::RefCell::new(None));
        let _observer = cx.update(|cx| {
            let hint = hint.clone();
            cx.observe_new::<super::Tooltip>(move |_, _, cx| {
                *hint.borrow_mut() = Some(cx.weak_entity());
            })
        });
        let main = preview_only_picture(cx);
        let view = picture_inbox(cx, main);
        cx.update_window(main.into(), |_, w, cx| {
            w.render_frame(cx);
            w.hover("image", cx);
        })
        .unwrap();
        cx.executor()
            .advance_clock(std::time::Duration::from_secs(1));
        cx.run_until_parked();
        cx.update_window(main.into(), |_, w, cx| {
            w.render_frame(cx);
            assert!(hint.borrow().as_ref().unwrap().is_upgradable());
            // Open under a stationary pointer. A simulated mouse-down would
            // dismiss the hint itself and hide a regression in the overlay.
            view.update(cx, |inbox, cx| {
                let item = Item::for_message(&inbox.chats[0].messages[1], "").remove(0);
                inbox.open_image("api", &item, w, cx);
            });
            w.render_frame(cx);
            assert!(w.find("viewer-image").visible());
        })
        .unwrap();
        cx.executor()
            .advance_clock(std::time::Duration::from_secs(1));
        cx.run_until_parked();
        assert!(!hint.borrow().as_ref().unwrap().is_upgradable());
    }

    #[gpui_kit::test]
    fn pop_out_keeps_zoom_and_pan_across_display_scales(cx: &mut TestAppContext) {
        let main = preview_only_picture(cx);
        let delta = gpui_kit::point(px(90.), px(60.));
        cx.update_window(main.into(), |_, w, cx| {
            w.set_scale_factor(1.);
            w.render_frame(cx);
            w.click("image", cx);
            w.click("200%", cx);
            let center = w.find("image-viewport").bounds().center();
            w.drag(center, center - delta, cx);
            w.render_frame(cx);
            w.click("pop-out", cx);
            assert!(w.try_find("viewer-image").is_none());
        })
        .unwrap();
        cx.run_until_parked();
        let viewer = cx
            .windows()
            .into_iter()
            .find(|w| w.window_id() != main.window_id())
            .unwrap();
        cx.update_window(viewer, |_, w, cx| {
            w.set_scale_factor(2.);
            w.render_frame(cx);
            let image = w.find("viewer-image").bounds();
            assert_eq!(image.size, size(px(1800.), px(1000.)));
            assert_eq!(
                image.origin,
                w.find("image-viewport").bounds().origin - delta * 0.5
            );
            w.set_scale_factor(1.);
            w.render_frame(cx);
            assert_eq!(
                w.find("viewer-image").bounds().origin,
                w.find("image-viewport").bounds().origin - delta
            );
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn double_click_opens_zoomable_window_and_shortcuts_only_close_it(cx: &mut TestAppContext) {
        let main = preview_only_picture(cx);
        cx.update_window(main.into(), |_, window, cx| {
            window.render_frame(cx);
            window.click("image", cx);
            assert!(window.find("viewer-image").visible());
            window.press("escape", cx);
            window.render_frame(cx);
            assert!(window.try_find("viewer-image").is_none());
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
                window.set_scale_factor(2.);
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

    #[gpui_kit::test]
    fn document_attachment_renders_file_card_and_gates_open_button(cx: &mut TestAppContext) {
        use std::os::unix::fs::PermissionsExt;
        cx.update(crate::init);
        let make = |id: u32, filename: &str, mime: &str, size_bytes: i64| {
            let att: crate::media::Attachment = serde_json::from_value(serde_json::json!({
                "object":{"filename":filename,"mimeType":mime,"size":size_bytes}
            }))
            .unwrap();
            crate::chat::Message {
                id,
                author: "maya".into(),
                time: "10:00".into(),
                body: att.label(),
                meta: crate::actions::Meta {
                    attachment: true,
                    ..Default::default()
                },
                attachment: Some(att),
                ..Default::default()
            }
        };
        let window = cx.open_window(size(px(940.), px(620.)), |window, cx| {
            let view = cx.new(|cx| {
                let mut chats = crate::preview::conversations();
                chats.truncate(1);
                chats[0].messages = vec![
                    make(10, "crash.log", "text/plain", 2048),
                    make(11, "deploy.sh", "application/x-sh", 2048),
                    make(
                        12,
                        "huge.log",
                        "text/plain",
                        crate::media::MAX_BYTES as i64 + 1,
                    ),
                ];
                let mut inbox = super::Inbox::new(chats, window, cx);
                inbox.backend = Some(super::Backend("unused".into()));
                inbox.status = crate::inbox::Status::Ready {
                    thread_offline: false,
                };
                inbox.selected = Some("api".into());
                inbox.history.reset(3);
                inbox
            });
            Root::new(view, window, cx)
        });
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            assert!(
                window
                    .within(("message", 10usize))
                    .try_find("file-card")
                    .is_some()
            );
            assert!(
                window
                    .within(("message", 10usize))
                    .try_find("save-attachment")
                    .is_some()
            );
            assert!(
                window
                    .within(("message", 10usize))
                    .try_find("open-attachment")
                    .is_some()
            );
            // Executable scripts offer Save only, never 1-click Open.
            assert!(
                window
                    .within(("message", 11usize))
                    .try_find("save-attachment")
                    .is_some()
            );
            assert!(
                window
                    .within(("message", 11usize))
                    .try_find("open-attachment")
                    .is_none()
            );
            // Oversized documents hide both Save and Open buttons.
            assert!(
                window
                    .within(("message", 12usize))
                    .try_find("file-card")
                    .is_some()
            );
            assert!(
                window
                    .within(("message", 12usize))
                    .try_find("save-attachment")
                    .is_none()
            );
            assert!(
                window
                    .within(("message", 12usize))
                    .try_find("open-attachment")
                    .is_none()
            );
        })
        .unwrap();

        // Verify FileOps allocates isolated 0700 temp subdirs without collision and cleans up.
        let mut ops = super::FileOps::default();
        let p1 = ops.next_open_path("report.pdf").unwrap();
        let p2 = ops.next_open_path("report.pdf").unwrap();
        assert_ne!(p1, p2);
        assert!(p1.is_absolute());
        let root = p1.parent().unwrap().parent().unwrap().to_path_buf();
        assert_eq!(
            std::fs::metadata(&root).unwrap().permissions().mode() & 0o777,
            0o700
        );
        assert_eq!(
            std::fs::metadata(p1.parent().unwrap())
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o700
        );
        ops.cleanup();
        assert!(!root.exists());
    }
}
