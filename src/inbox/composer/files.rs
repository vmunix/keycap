use super::*;
use crate::{
    chat::{Gallery, MAX_UPLOADS},
    media,
};
use gpui_kit::component::Icon;
use std::{fs, io::Read, os::unix::fs::PermissionsExt, path::PathBuf, sync::Arc};

const PAPERCLIP_SVG: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="m16 6-8.414 8.586a2 2 0 0 0 2.829 2.829l8.414-8.586a4 4 0 1 0-5.657-5.657l-8.379 8.551a6 6 0 1 0 8.485 8.485l8.379-8.551"/></svg>"#;

pub(super) enum Source {
    Paths(Vec<PathBuf>),
    Clipboard(Image),
}

pub(super) fn pasted(item: &ClipboardItem) -> Option<Source> {
    let mut paths = Vec::new();
    for entry in item.entries() {
        if let ClipboardEntry::ExternalPaths(files) = entry {
            paths.extend_from_slice(files.paths());
        }
    }
    // Some platforms offer an image as well as its original path.
    if !paths.is_empty() {
        return Some(Source::Paths(paths));
    }
    item.entries().iter().find_map(|entry| match entry {
        ClipboardEntry::Image(image) => Some(Source::Clipboard(image.clone())),
        _ => None,
    })
}

struct Attachment {
    path: PathBuf,
    thumbnail: Option<Arc<RenderImage>>,
    // Keybase opens the path later. Keep the exact bytes the user previewed
    // until the post is confirmed or the draft attachment is removed.
    _snapshot: tempfile::TempDir,
}

fn private_dir() -> Result<tempfile::TempDir, &'static str> {
    tempfile::Builder::new()
        .prefix("keycap-")
        .permissions(fs::Permissions::from_mode(0o700))
        .tempdir()
        .map_err(|_| "Cannot create a temporary attachment folder")
}

async fn prepare(source: Source) -> Result<Vec<Attachment>, &'static str> {
    let mut inputs = Vec::new();
    match source {
        Source::Paths(paths) => {
            for source in paths {
                media::validate_upload(&source)?;
                let dir = private_dir()?;
                let path = dir.path().join(source.file_name().ok_or("Choose a file")?);
                let mut input = fs::File::open(&source)
                    .map_err(|_| "Cannot open attachment")?
                    .take(media::MAX_BYTES as u64 + 1);
                let mut output =
                    fs::File::create_new(&path).map_err(|_| "Cannot stage attachment")?;
                let bytes =
                    std::io::copy(&mut input, &mut output).map_err(|_| "Cannot copy attachment")?;
                if bytes > media::MAX_BYTES as u64 {
                    return Err("Files must be 24 MiB or smaller");
                }
                inputs.push((path, dir));
            }
        }
        Source::Clipboard(image) => {
            let name = match image.format {
                ImageFormat::Png => "paste.png",
                ImageFormat::Jpeg => "paste.jpg",
                ImageFormat::Webp => "paste.webp",
                ImageFormat::Gif => "paste.gif",
                _ => return Err("Paste a PNG, JPEG, WebP or GIF image"),
            };
            if image.bytes.len() > media::MAX_BYTES {
                return Err("Images must be 24 MiB or smaller");
            }
            let dir = private_dir()?;
            let path = dir.path().join(name);
            fs::write(&path, image.bytes).map_err(|_| "Cannot save the pasted image")?;
            inputs.push((path, dir));
        }
    }
    let mut attachments = Vec::new();
    for (path, dir) in inputs {
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or_default()
            .to_ascii_lowercase();
        let thumbnail = if matches!(ext.as_str(), "png" | "jpg" | "jpeg" | "webp" | "gif") {
            // Large phone images may exceed the preview decoder's pixel budget.
            // A failed thumbnail should not drop the other selected files.
            media::draft_thumbnail(path.clone()).await.ok()
        } else {
            None
        };
        attachments.push(Attachment {
            path,
            thumbnail,
            _snapshot: dir,
        });
    }
    Ok(attachments)
}

#[derive(Default)]
pub(super) struct Files {
    items: Vec<Attachment>,
    pub(super) staging: Option<Task<()>>,
    pending: usize,
    pub(super) error: Option<&'static str>,
    group: Option<Gallery>,
}

impl Files {
    pub(super) fn empty(&self) -> bool {
        self.items.is_empty() && self.staging.is_none()
    }

    pub(super) fn mid_batch(&self) -> bool {
        self.group.is_some_and(|group| group.index > 0)
    }

    fn remove(&mut self, index: usize, cx: &mut App) {
        if let Some(image) = self.items.remove(index).thumbnail {
            cx.drop_image(image, None);
        }
    }

    fn request(&mut self, id: &str, title: &str) -> Request {
        if self.group.is_none() {
            self.group = Gallery::new(self.items.len());
        }
        Request::Upload {
            id: id.to_owned(),
            path: self.items[0].path.clone(),
            title: title.to_owned(),
            group: self.group,
        }
    }

    pub(super) fn confirm_first(&mut self, cx: &mut App) -> bool {
        self.remove(0, cx);
        if self.items.is_empty() {
            self.group = None;
            return false;
        }
        if let Some(group) = &mut self.group {
            group.index += 1;
        }
        true
    }
}

impl Inbox {
    pub(in crate::inbox) fn stage_files(
        &mut self,
        id: &str,
        paths: Vec<PathBuf>,
        cx: &mut Context<Self>,
    ) {
        self.stage(id, Source::Paths(paths), cx);
    }

    pub(super) fn stage(&mut self, id: &str, source: Source, cx: &mut Context<Self>) {
        if !self.has_composer() || self.selected.as_deref() != Some(id) {
            return;
        }
        let Some(draft) = self.drafts.get_mut(id) else {
            return;
        };
        if draft.sending.is_some() {
            return;
        }
        let count = match &source {
            Source::Paths(paths) => paths.len(),
            Source::Clipboard(_) => 1,
        };
        if count == 0 {
            return;
        }
        if draft.target.is_some()
            || draft.files.items.len() + draft.files.pending + count > MAX_UPLOADS
        {
            draft.files.error = Some(if draft.target.is_some() {
                "Finish the message action before attaching files"
            } else {
                "Attach up to five files at a time"
            });
            cx.notify();
            return;
        }

        // Reserve the slots now and decode one selection at a time, in paste order.
        let previous = draft.files.staging.take();
        if previous.is_none() {
            draft.files.error = None;
        }
        draft.files.pending += count;
        let id = id.to_owned();
        draft.files.staging = Some(cx.spawn(async move |this, cx| {
            if let Some(previous) = previous {
                previous.await;
            }
            let result = cx.background_spawn(prepare(source)).await;
            let _ = this.update(cx, |s, cx| {
                let draft = s
                    .drafts
                    .get_mut(&id)
                    .expect("staging keeps the draft alive");
                draft.files.pending -= count;
                if draft.files.pending == 0 {
                    draft.files.staging = None;
                }
                match result {
                    Ok(items) => {
                        draft.files.items.extend(items);
                        draft.files.group = None;
                    }
                    Err(error) => draft.files.error = Some(error),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    pub(super) fn upload_next(
        &mut self,
        id: &str,
        title: SharedString,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let draft = self.drafts.get_mut(id).expect("sending draft");
        draft.files.error = None;
        let request = draft.files.request(id, &title);
        self.dispatch(id, request, Some(title), window, cx);
    }

    pub(super) fn attach_button(
        &self,
        chat: &Conversation,
        draft: &Draft,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let id = chat.id.clone();
        let disabled = draft.sending.is_some()
            || draft.files.staging.is_some()
            || draft.target.is_some()
            || draft.files.items.len() >= MAX_UPLOADS;
        Button::new("attach")
            .small()
            .ghost()
            .icon(Icon::default().data(PAPERCLIP_SVG))
            .accessibility_label("Attach files")
            .tooltip("Attach up to five files · 24 MiB each")
            .disabled(disabled)
            .on_click(cx.listener(move |s, _, _, cx| s.pick_files(id.clone(), cx)))
    }

    fn pick_files(&self, id: String, cx: &mut Context<Self>) {
        let picker = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some("Attach".into()),
        });
        cx.spawn(async move |this, cx| {
            let result = picker.await;
            let _ = this.update(cx, |s, cx| match result {
                Ok(Ok(Some(paths))) => s.stage_files(&id, paths, cx),
                Ok(Ok(None)) => {}
                _ => {
                    if let Some(draft) = s.drafts.get_mut(&id) {
                        draft.files.error =
                            Some("Cannot open the picker. Drop files into the chat instead.");
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }

    pub(super) fn file_tray(
        &self,
        chat: &Conversation,
        draft: &Draft,
        cx: &Context<Self>,
    ) -> Option<Div> {
        let files = &draft.files;
        if files.empty() && files.error.is_none() {
            return None;
        }
        let theme = cx.theme();
        let mut tray = div().flex().flex_col().gap_1().text_xs();
        if let Some(reason) = files.error {
            let id = chat.id.clone();
            tray = tray.child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(div().flex_1().text_color(theme.danger).child(reason))
                    .child(
                        Button::new("dismiss-file-error")
                            .ghost()
                            .xsmall()
                            .label("Dismiss")
                            .on_click(cx.listener(move |s, _, _, cx| {
                                if let Some(draft) = s.drafts.get_mut(&id) {
                                    draft.files.error = None;
                                    cx.notify();
                                }
                            })),
                    ),
            );
        }
        if files.staging.is_some() {
            tray = tray.child("Preparing attachments…");
        } else if let Some(group) = files.group
            && draft.sending.is_some()
        {
            tray = tray.child(format!("Uploading {} of {}", group.index + 1, group.count));
        }
        if !files.items.is_empty() {
            tray = tray.child(
                div()
                    .flex()
                    .gap_2()
                    .children(files.items.iter().enumerate().map(|(i, file)| {
                        let id = chat.id.clone();
                        let name = file
                            .path
                            .file_name()
                            .unwrap()
                            .to_string_lossy()
                            .into_owned();
                        let button = Button::new(("remove-file", i))
                            .xsmall()
                            .compact()
                            .label("×")
                            .tooltip(format!("Remove {name}"))
                            .disabled(draft.sending.is_some() || files.staging.is_some())
                            .on_click(cx.listener(move |s, _, _, cx| {
                                if let Some(draft) = s.drafts.get_mut(&id)
                                    && draft.sending.is_none()
                                    && draft.files.staging.is_none()
                                    && i < draft.files.items.len()
                                {
                                    draft.files.remove(i, cx);
                                    draft.files.group = None;
                                    draft.files.error = None;
                                    if i == 0 {
                                        draft.failure = None;
                                    }
                                    cx.notify();
                                }
                            }));
                        let tile = div()
                            .relative()
                            .w(px(84.))
                            .min_w_0()
                            .rounded_md()
                            .overflow_hidden()
                            .bg(theme.muted);
                        let picture = div()
                            .flex()
                            .items_center()
                            .justify_center()
                            .w_full()
                            .h(px(52.));
                        let picture = match &file.thumbnail {
                            Some(thumb) => picture.child(
                                img(thumb.clone())
                                    .object_fit(ObjectFit::Contain)
                                    .size_full(),
                            ),
                            None => picture.child("File"),
                        };
                        tile.child(picture)
                            .child(div().px_1().truncate().child(name))
                            .child(
                                div()
                                    .absolute()
                                    .right_0()
                                    .top_0()
                                    .rounded_md()
                                    .bg(theme.background)
                                    .child(button),
                            )
                    })),
            );
        }
        Some(tray)
    }
}

#[cfg(test)]
mod tests {
    use super::{Files, Inbox, Page, Request, Source, Status, UNCONFIRMED, pasted, prepare};
    use crate::{backend::Backend, init, preview};
    use futures_lite::future::block_on;
    use gpui_kit::{
        AppContext, ClipboardItem, Image, ImageFormat, TestAppContext, base::Root, px, size,
        test::TestWindowExt,
    };
    use std::io::Cursor;

    #[test]
    fn pasted_image_lives_only_as_long_as_the_draft_file() {
        assert!(pasted(&ClipboardItem::new_string("plain text".into())).is_none());
        let mut encoded = Cursor::new(Vec::new());
        image::DynamicImage::new_rgb8(37, 19)
            .write_to(&mut encoded, image::ImageFormat::Png)
            .unwrap();
        let clipboard =
            ClipboardItem::new_image(&Image::from_bytes(ImageFormat::Png, encoded.into_inner()));
        let files = block_on(prepare(pasted(&clipboard).unwrap())).unwrap();
        assert_eq!(files.len(), 1);
        let path = files[0].path.clone();
        assert!(path.is_file());
        assert_eq!(files[0].thumbnail.as_ref().unwrap().size(0).width.0, 37);
        drop(files);
        assert!(!path.exists());
    }

    #[gpui_kit::test]
    fn picker_keeps_five_files_in_the_selected_draft(cx: &mut TestAppContext) {
        cx.update(init);
        let dir = tempfile::tempdir().unwrap();
        let paths = (0..5)
            .map(|i| {
                let p = dir.path().join(format!("{i}.mov"));
                std::fs::write(&p, b"test file").unwrap();
                p
            })
            .collect::<Vec<_>>();
        let mut view = None;
        let handle = cx.open_window(size(px(720.), px(440.)), |window, cx| {
            let entity = cx.new(|cx| {
                let mut inbox = Inbox::new(preview::conversations(), window, cx);
                inbox.backend = Some(Backend("unused".into()));
                inbox.selected = Some("api".into());
                inbox.status = Status::Ready {
                    thread_offline: false,
                };
                inbox.draft("api", window, cx);
                inbox.draft("dm-1", window, cx);
                inbox
            });
            view = Some(entity.clone());
            Root::new(entity, window, cx)
        });
        let view = view.unwrap();
        cx.update_window(handle.into(), |_, window, cx| {
            window.render_frame(cx);
            window.click("attach", cx);
        })
        .unwrap();
        assert!(cx.did_prompt_for_paths());
        cx.simulate_path_prompt_response(|opts| {
            assert!(opts.files && opts.multiple && !opts.directories);
            Some(paths[..2].to_vec())
        });
        cx.run_until_parked();
        view.update(cx, |s, cx| {
            for path in &paths[2..] {
                s.stage_files("api", vec![path.clone()], cx);
            }
            assert_eq!(s.drafts["api"].files.pending, 3);
            s.stage_files("api", vec![paths[0].clone()], cx);
            assert!(s.drafts["api"].files.error.is_some());
            s.drafts.get_mut("api").unwrap().files.error = None;
        });
        cx.run_until_parked();
        cx.update_window(handle.into(), |_, window, cx| {
            window.render_frame(cx);
            let s = view.read(cx);
            let draft = &s.drafts["api"];
            assert_eq!(draft.files.items.len(), 5);
            for (item, source) in draft.files.items.iter().zip(&paths) {
                assert_eq!(item.path.file_name(), source.file_name());
            }
            assert_eq!(draft.label(), Some("Draft"));
            assert!(!s.can_act("api", draft));
            assert!(s.can_send("api", draft));
            // Leading '/' captions (even /me) are allowed when sending file attachments.
            view.update(cx, |s, cx| {
                s.drafts
                    .get_mut("api")
                    .unwrap()
                    .replace("/me caption", window, cx);
            });
            assert!(view.read(cx).can_send("api", &view.read(cx).drafts["api"]));
            view.update(cx, |s, cx| {
                s.drafts.get_mut("api").unwrap().replace("", window, cx);
            });
            assert!(view.read(cx).drafts["dm-1"].files.empty());
            view.update(cx, |s, cx| s.stage_files("api", vec![paths[2].clone()], cx));
            window.render_frame(cx);
            assert!(view.read(cx).drafts["api"].files.error.is_some());
            window.click(("remove-file", 2usize), cx);
            let draft = &view.read(cx).drafts["api"];
            assert_eq!(draft.files.items.len(), 4);
            assert_eq!(draft.files.items[2].path.file_name(), paths[3].file_name());
            assert!(draft.files.error.is_none());
            // Pasting a copied file should stage it without leaking the path into chat text.
            window.click("composer", cx);
            cx.write_to_clipboard(ClipboardItem {
                entries: vec![gpui_kit::ClipboardEntry::ExternalPaths(
                    gpui_kit::ExternalPaths([paths[2].clone()].into_iter().collect()),
                )],
            });
            window.press(
                if cfg!(target_os = "macos") {
                    "cmd-v"
                } else {
                    "ctrl-v"
                },
                cx,
            );
        })
        .unwrap();
        cx.run_until_parked();
        cx.read(|cx| {
            let draft = &view.read(cx).drafts["api"];
            assert_eq!(draft.files.items.len(), 5);
            assert_eq!(draft.files.items[4].path.file_name(), paths[2].file_name());
            assert!(draft.input.read(cx).value().is_empty());
        });
    }

    #[gpui_kit::test]
    fn only_confirmed_files_leave_the_draft(cx: &mut TestAppContext) {
        cx.update(init);
        let dir = tempfile::tempdir().unwrap();
        let first = dir.path().join("one.mp4");
        let second = dir.path().join("two.mp4");
        for path in [&first, &second] {
            std::fs::write(path, b"test file").unwrap();
        }
        let items = block_on(prepare(Source::Paths(vec![first.clone(), second.clone()]))).unwrap();
        cx.open_window(size(px(940.), px(620.)), |window, cx| {
            let entity = cx.new(|cx| {
                let mut inbox = Inbox::new(preview::conversations(), window, cx);
                inbox.draft("api", window, cx);
                let draft = inbox.drafts.get_mut("api").unwrap();
                draft.replace("caption", window, cx);
                draft.files = Files {
                    items,
                    ..Default::default()
                };
                let Request::Upload {
                    path,
                    title,
                    group: Some(group),
                    ..
                } = draft.files.request("api", "caption")
                else {
                    panic!()
                };
                assert_eq!(path.file_name(), first.file_name());
                std::fs::write(&first, b"replaced").unwrap();
                assert_eq!(std::fs::read(&path).unwrap(), b"test file");
                assert_eq!(title, "caption");
                assert_eq!(group.index, 0);
                assert!(!draft.files.mid_batch());
                draft.finish(Some("caption"), Ok(Page::Sent), window, cx);
                assert!(draft.files.confirm_first(cx));
                assert!(draft.files.mid_batch());
                assert!(!path.exists());
                assert!(draft.input.read(cx).value().is_empty());
                draft.finish(Some(""), Err(UNCONFIRMED), window, cx);
                assert_eq!(draft.label(), Some("Unconfirmed"));
                let Request::Upload {
                    path,
                    title,
                    group: Some(next),
                    ..
                } = draft.files.request("api", "")
                else {
                    panic!()
                };
                assert_eq!(path.file_name(), second.file_name());
                assert!(title.is_empty());
                assert_eq!(next.batch, group.batch);
                assert_eq!(next.index, 1);
                assert_eq!(draft.files.items.len(), 1);
                assert!(!draft.files.confirm_first(cx));
                assert!(draft.files.empty());
                inbox
            });
            Root::new(entity, window, cx)
        });
    }

    #[test]
    fn staging_non_image_document_skips_thumbnail_generation() {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("trace.log");
        std::fs::write(&log, b"panic at src/main.rs:42\n").unwrap();
        let items = block_on(prepare(Source::Paths(vec![log]))).unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].path.file_name().unwrap(), "trace.log");
        assert!(items[0].thumbnail.is_none());
    }
}
