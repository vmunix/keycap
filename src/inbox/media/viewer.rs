use super::*;
use crate::inbox::choice_segment;
use crate::{CloseWindow, media};
use gpui_kit::{
    base::FocusTrapElement,
    component::scroll::{Scrollbar, ScrollbarMode},
};
use std::{
    collections::{HashMap, VecDeque},
    path::PathBuf,
    sync::Arc,
};

pub(super) type Source = (PathBuf, String, u32, bool);

#[derive(Clone)]
pub(super) struct Slide {
    pub preview: Arc<RenderImage>,
    pub source: Option<Source>,
    pub filename: Option<String>,
}

type WindowSlot = Option<(AnyWindowHandle, WeakEntity<Viewer>)>;

// Each open window owns the shared picture. Retain a few recently used
// originals after close, but never keep a download alive just for the cache.
#[derive(Default)]
struct Originals {
    active: HashMap<Source, WeakEntity<Picture>>,
    windows: HashMap<Source, WindowSlot>,
    recent: VecDeque<(Entity<Picture>, usize)>,
}
impl Global for Originals {}

impl Originals {
    fn lookup(&mut self, key: &Source) -> Option<Entity<Picture>> {
        self.active.retain(|_, picture| picture.is_upgradable());
        let picture = self.active.get(key)?.upgrade()?;
        if let Some(i) = self.recent.iter().position(|(p, _)| p == &picture) {
            let entry = self.recent.remove(i).unwrap();
            self.recent.push_back(entry);
        }
        Some(picture)
    }

    fn remember(&mut self, picture: Entity<Picture>, bytes: usize) {
        self.recent.push_back((picture, bytes));
        // 128 MiB covers a max-size decoded image (96 MiB) plus raw bytes (24 MiB).
        while self.recent.len() > 4
            || (self.recent.len() > 1
                && self.recent.iter().map(|(_, n)| n).sum::<usize>() > 128 * 1024 * 1024)
        {
            self.recent.pop_front();
        }
    }
}

struct Picture {
    image: Arc<RenderImage>,
    raw: Option<Arc<Vec<u8>>>,
    status: Option<&'static str>,
    failed: bool,
    _load: Option<Task<()>>,
}

impl Picture {
    fn get(preview: Arc<RenderImage>, source: Option<Source>, cx: &mut App) -> Entity<Self> {
        let Some(key) = source else {
            return cx.new(|_| Self {
                image: preview,
                raw: None,
                status: Some("Preview only · over 24 MiB"),
                failed: false,
                _load: None,
            });
        };
        if let Some(picture) = cx.default_global::<Originals>().lookup(&key) {
            return picture;
        }
        cx.new(|cx: &mut Context<Self>| {
            let weak = cx.weak_entity();
            cx.default_global::<Originals>()
                .active
                .insert(key.clone(), weak);
            cx.on_release(|picture, cx| {
                if picture.status.is_none() {
                    cx.drop_image(picture.image.clone(), None);
                }
            })
            .detach();
            let preview_only = key.3;
            let task = if preview_only {
                let job =
                    cx.background_spawn(media::preview_image(key.0.clone(), key.1.clone(), key.2));
                cx.spawn(async move |picture, cx| {
                    let result = job.await;
                    let _ = picture.update(cx, |picture, cx| {
                        match result {
                            Ok(image) => {
                                picture.image = image;
                                picture.status = Some("Preview only · over 24 MiB");
                                picture.failed = false;
                            }
                            Err(error) => {
                                picture.status = Some(error);
                                picture.failed = true;
                                cx.default_global::<Originals>().active.remove(&key);
                            }
                        }
                        cx.notify();
                    });
                })
            } else {
                let job = cx.background_spawn(media::original(key.0.clone(), key.1.clone(), key.2));
                cx.spawn(async move |picture, cx| {
                    let result = job.await;
                    let _ = picture.update(cx, |picture, cx| {
                        match result {
                            Ok((image, raw)) => {
                                let decoded_bytes: usize = (0..image.frame_count())
                                    .filter_map(|i| image.as_bytes(i))
                                    .map(<[u8]>::len)
                                    .sum();
                                let total = decoded_bytes.saturating_add(raw.len());
                                picture.image = image;
                                picture.raw = Some(raw);
                                picture.status = None;
                                picture.failed = false;
                                let entity = cx.entity();
                                cx.default_global::<Originals>().remember(entity, total);
                            }
                            Err(error) => {
                                picture.status = Some(error);
                                picture.failed = true;
                                cx.default_global::<Originals>().active.remove(&key);
                            }
                        }
                        cx.notify();
                    });
                })
            };
            Self {
                image: preview,
                raw: None,
                status: Some(if preview_only {
                    "Loading preview…"
                } else {
                    "Loading original…"
                }),
                failed: false,
                _load: Some(task),
            }
        })
    }
}

fn suggested_save_name(raw_name: Option<&str>, bytes: &[u8]) -> String {
    let ext = match ::image::guess_format(bytes) {
        Ok(::image::ImageFormat::Jpeg) => "jpg",
        Ok(::image::ImageFormat::WebP) => "webp",
        Ok(::image::ImageFormat::Gif) => "gif",
        _ => "png",
    };
    let fallback = format!("image.{ext}");
    let sanitized = media::sanitize_filename(raw_name.unwrap_or_default(), &fallback);
    if std::path::Path::new(&sanitized).extension().is_none() {
        format!("{sanitized}.{ext}")
    } else {
        sanitized
    }
}

#[derive(Clone, Copy, Default)]
struct Viewport {
    zoom: Option<u8>,
    // An existing gallery window may be on a different display.
    offset: Point<ScaledPixels>,
}

impl Viewport {
    fn apply(self, viewer: &mut Viewer) {
        viewer.zoom = self.zoom;
        viewer
            .scroll
            .set_offset(self.offset.map(|v| px(v.as_f32() / viewer.scroll_scale)));
    }
}

pub(in crate::inbox) struct Viewer {
    host: Option<(WeakEntity<Inbox>, Option<FocusHandle>)>,
    first_mouse_down: bool,
    focus: FocusHandle,
    slides: Vec<Slide>,
    index: usize,
    pictures: Vec<Option<Entity<Picture>>>,
    _observers: Vec<Subscription>,
    zoom: Option<u8>,
    scroll: ScrollHandle,
    scroll_scale: f32,
    drag: Option<Point<Pixels>>,
    notice: Option<String>,
    _notice_timer: Option<Task<()>>,
}

impl Viewer {
    pub(super) fn new(
        slides: Vec<Slide>,
        index: usize,
        host: Option<WeakEntity<Inbox>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let host = host.map(|owner| (owner, window.focused(cx)));
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        let len = slides.len();
        let mut viewer = Self {
            host,
            first_mouse_down: true,
            focus,
            slides,
            index: index.min(len.saturating_sub(1)),
            pictures: vec![None; len],
            _observers: Vec::new(),
            zoom: None,
            scroll: ScrollHandle::new(),
            scroll_scale: window.scale_factor(),
            drag: None,
            notice: None,
            _notice_timer: None,
        };
        viewer.ensure_loaded(viewer.index, cx);
        viewer.update_title(window);
        viewer
    }

    fn close(&self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some((host, previous)) = &self.host {
            let _ = host.update(cx, |inbox, cx| {
                inbox.lightbox = None;
                previous.as_ref().unwrap_or(&inbox.focus).focus(window, cx);
                cx.notify();
            });
        } else {
            window.remove_window();
        }
    }

    pub(super) fn detach(&self, window: &mut Window, cx: &mut Context<Self>) {
        let viewport = Viewport {
            zoom: self.zoom,
            offset: self.scroll.offset().scale(self.scroll_scale),
        };
        open(self.slides.clone(), self.index, viewport, window, cx);
        self.close(window, cx);
    }

    fn update_title(&self, window: &mut Window) {
        if self.host.is_some() {
            return;
        }
        let name = self.slides[self.index]
            .filename
            .as_deref()
            .map(|f| media::sanitize_filename(f, ""))
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "Image".to_owned());
        let title = if self.slides.len() > 1 {
            format!(
                "{name} ({} / {}) — Keycap",
                self.index + 1,
                self.slides.len()
            )
        } else {
            format!("{name} — Keycap")
        };
        window.set_window_title(&title);
    }

    fn ensure_loaded(&mut self, idx: usize, cx: &mut Context<Self>) {
        let should_load = match &self.pictures[idx] {
            None => true,
            Some(pic) => pic.read(cx).failed && self.slides[idx].source.is_some(),
        };
        if should_load {
            let slide = &self.slides[idx];
            let picture = Picture::get(slide.preview.clone(), slide.source.clone(), cx);
            let sub = cx.observe(&picture, |_, _, cx| cx.notify());
            self.pictures[idx] = Some(picture);
            self._observers.push(sub);
        }
    }

    fn sync_slides(
        &mut self,
        slides: Vec<Slide>,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if slides.is_empty() {
            return;
        }
        let mut by_source: HashMap<Source, Entity<Picture>> = HashMap::new();
        for (slide, pic) in self.slides.drain(..).zip(self.pictures.drain(..)) {
            if let (Some(src), Some(pic)) = (slide.source, pic) {
                by_source.insert(src, pic);
            }
        }
        let handle = window.window_handle();
        let weak = cx.weak_entity();
        let windows = &mut cx.default_global::<Originals>().windows;
        windows.retain(|_, slot| !matches!(slot, Some((h, _)) if *h == handle));
        for slide in &slides {
            if let Some(src) = &slide.source {
                windows.insert(src.clone(), Some((handle, weak.clone())));
            }
        }
        self.pictures = slides
            .iter()
            .map(|s| s.source.as_ref().and_then(|src| by_source.remove(src)))
            .collect();
        self.slides = slides;
        let target = index.min(self.slides.len() - 1);
        self.jump_to(target, window, cx);
    }

    fn current_picture(&self) -> &Entity<Picture> {
        self.pictures[self.index].as_ref().expect("loaded slide")
    }

    fn jump_to(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        if index >= self.slides.len() {
            return;
        }
        self.index = index;
        self.ensure_loaded(self.index, cx);
        self.zoom = None;
        self.scroll.set_offset(Point::default());
        self.drag = None;
        self.notice = None;
        self._notice_timer = None;
        self.update_title(window);
        cx.notify();
    }

    fn step(&mut self, delta: isize, window: &mut Window, cx: &mut Context<Self>) {
        if self.slides.len() <= 1 {
            return;
        }
        let len = self.slides.len() as isize;
        let next = (self.index as isize + delta).rem_euclid(len) as usize;
        self.jump_to(next, window, cx);
    }

    fn flash_notice(&mut self, message: impl Into<String>, cx: &mut Context<Self>) {
        self.notice = Some(message.into());
        let delay = cx
            .background_executor()
            .timer(std::time::Duration::from_millis(1800));
        self._notice_timer = Some(cx.spawn(async move |this, cx| {
            delay.await;
            let _ = this.update(cx, |v, cx| {
                v.notice = None;
                v._notice_timer = None;
                cx.notify();
            });
        }));
        cx.notify();
    }

    // gpui_platform_linux 0.3.0 only writes text to X11/Wayland clipboards, so
    // image copy is macOS-only to avoid wiping the user's clipboard on Linux.
    #[cfg(target_os = "macos")]
    fn copy_image(&mut self, cx: &mut Context<Self>) {
        let Some(raw) = self.current_picture().read(cx).raw.clone() else {
            return;
        };
        match ::image::guess_format(&raw) {
            Ok(::image::ImageFormat::Png) => {
                let image = Image::from_bytes(ImageFormat::Png, raw.as_ref().clone());
                cx.write_to_clipboard(ClipboardItem {
                    entries: vec![ClipboardEntry::Image(image)],
                });
                self.flash_notice("Copied", cx);
            }
            Ok(
                ::image::ImageFormat::Jpeg | ::image::ImageFormat::WebP | ::image::ImageFormat::Gif,
            ) => {
                // Transcode to PNG so every macOS paste target receives public.png
                // with EXIF orientation applied.
                cx.spawn(async move |this, cx| {
                    let encoded = cx
                        .background_spawn(async move { media::encode_clipboard_png(&raw) })
                        .await;
                    let _ = this.update(cx, |viewer, cx| match encoded {
                        Ok(png) => {
                            let image = Image::from_bytes(ImageFormat::Png, png);
                            cx.write_to_clipboard(ClipboardItem {
                                entries: vec![ClipboardEntry::Image(image)],
                            });
                            viewer.flash_notice("Copied", cx);
                        }
                        Err(_) => viewer.flash_notice("Could not copy image", cx),
                    });
                })
                .detach();
            }
            _ => self.flash_notice("Unsupported clipboard image format", cx),
        }
    }

    fn save_image(&mut self, cx: &mut Context<Self>) {
        let Some(raw) = self.current_picture().read(cx).raw.clone() else {
            return;
        };
        let suggested = suggested_save_name(self.slides[self.index].filename.as_deref(), &raw);
        let dir = std::env::home_dir()
            .map(|h| h.join("Downloads"))
            .filter(|d| d.is_dir())
            .or_else(std::env::home_dir)
            .unwrap_or_else(std::env::temp_dir);
        let receiver = cx.prompt_for_new_path(&dir, Some(&suggested));
        cx.spawn(async move |this, cx| {
            let dest = match receiver.await {
                Ok(Ok(Some(path))) => path,
                Ok(Ok(None)) => return,
                Ok(Err(_)) | Err(_) => {
                    let _ = this.update(cx, |viewer, cx| {
                        viewer.flash_notice("Could not open save dialog", cx);
                    });
                    return;
                }
            };
            let result = cx
                .background_spawn(
                    async move { media::write_quarantined_atomic(&dest, raw.as_ref()) },
                )
                .await;
            let _ = this.update(cx, |viewer, cx| {
                if result.is_ok() {
                    viewer.flash_notice("Saved", cx);
                } else {
                    viewer.flash_notice("Could not save image", cx);
                }
            });
        })
        .detach();
    }
}

fn open(slides: Vec<Slide>, index: usize, viewport: Viewport, window: &Window, cx: &mut App) {
    if slides.get(index).is_none() {
        return;
    }
    let keys: Vec<Source> = slides.iter().filter_map(|s| s.source.clone()).collect();
    if !keys.is_empty() {
        let mut stale = Vec::new();
        for key in &keys {
            match cx.default_global::<Originals>().windows.get(key).cloned() {
                Some(None) => return,
                Some(Some((existing, weak_viewer))) => {
                    let slides_update = slides.clone();
                    if existing
                        .update(cx, |_, window, cx| {
                            window.activate_window();
                            if let Some(viewer) = weak_viewer.upgrade() {
                                viewer.update(cx, |v, cx| {
                                    v.sync_slides(slides_update, index, window, cx);
                                    viewport.apply(v);
                                });
                            }
                        })
                        .is_ok()
                    {
                        return;
                    }
                    stale.push(key.clone());
                }
                None => {}
            }
        }
        let windows = &mut cx.default_global::<Originals>().windows;
        for key in stale {
            windows.remove(&key);
        }
        for key in &keys {
            windows.insert(key.clone(), None);
        }
    }
    let display = window.display(cx).map(|d| d.id());
    let bounds = Bounds::centered(display, size(px(1080.), px(720.)), cx);
    let options = WindowOptions {
        app_id: Some(crate::APP_ID.into()),
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        window_min_size: Some(size(px(380.), px(240.))),
        is_resizable: true,
        ..Default::default()
    };
    let track = keys.clone();
    let cleanup = keys;
    // Keep an in-flight download alive between closing the lightbox and
    // constructing the new window. The active cache holds only weak handles.
    let current = slides[index]
        .source
        .as_ref()
        .and_then(|key| cx.default_global::<Originals>().lookup(key));
    let opening = gpui_kit::open_window(options, cx, move |window, cx| {
        let _current = current;
        let handle = window.window_handle();
        let view = cx.new(|cx: &mut Context<Viewer>| {
            cx.on_release(move |_, cx| {
                let windows = &mut cx.default_global::<Originals>().windows;
                windows.retain(|_, slot| !matches!(slot, Some((h, _)) if *h == handle));
            })
            .detach();
            let mut viewer = Viewer::new(slides, index, None, window, cx);
            viewport.apply(&mut viewer);
            viewer
        });
        if !track.is_empty() {
            let weak = view.downgrade();
            let windows = &mut cx.default_global::<Originals>().windows;
            for key in track {
                windows.insert(key, Some((handle, weak.clone())));
            }
        }
        view
    });
    cx.spawn(async move |cx| {
        if opening.await.is_err() && !cleanup.is_empty() {
            cx.update(|cx| {
                let windows = &mut cx.default_global::<Originals>().windows;
                for key in &cleanup {
                    if matches!(windows.get(key), Some(None)) {
                        windows.remove(key);
                    }
                }
            });
        }
    })
    .detach();
}

fn zoomed_size(pixels: Size<DevicePixels>, zoom: u8, scale_factor: f32) -> Size<Pixels> {
    pixels.to_pixels(scale_factor / f32::from(zoom))
}

impl Render for Viewer {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let picture = self.current_picture().read(cx);
        let has_raw = picture.raw.is_some();
        let pixels = picture.image.size(0);
        let dims = picture
            .status
            .map(str::to_owned)
            .unwrap_or_else(|| format!("{} × {}", pixels.width.0, pixels.height.0));
        let info = match &self.notice {
            Some(note) => format!("{dims} · {note}"),
            None => dims,
        };
        let total = self.slides.len();
        let current = self.index + 1;
        let image = img(picture.image.clone())
            .id("viewer-image")
            .object_fit(ObjectFit::Contain)
            .test_support();
        let toolbar = div()
            .flex_shrink_0()
            .flex_wrap()
            .flex()
            .items_center()
            .gap_2()
            .px_3()
            .py_2()
            .border_b_1()
            .border_color(cx.theme().border)
            .when(total > 1, |bar| {
                bar.child(
                    Button::new("prev-slide")
                        .small()
                        .label("←")
                        .accessibility_label("Previous image")
                        .on_click(cx.listener(|v, _, window, cx| v.step(-1, window, cx))),
                )
                .child(
                    div()
                        .id("slide-counter")
                        .test_support()
                        .aria_label(format!("{current} / {total}"))
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(format!("{current} / {total}")),
                )
                .child(
                    Button::new("next-slide")
                        .small()
                        .label("→")
                        .accessibility_label("Next image")
                        .on_click(cx.listener(|v, _, window, cx| v.step(1, window, cx))),
                )
            })
            .child(div().flex_1().min_w_0().truncate().text_xs().child(info))
            .child(control_strip(
                cx,
                [("Fit", None), ("100%", Some(1)), ("200%", Some(2))]
                    .into_iter()
                    .map(|(label, zoom)| {
                        choice_segment(Button::new(label).small().label(label), self.zoom == zoom)
                            .on_click(cx.listener(move |viewer, _, _, cx| {
                                viewer.zoom = zoom;
                                viewer.scroll.set_offset(Point::default());
                                viewer.drag = None;
                                cx.notify();
                            }))
                    }),
            ));
        #[cfg(target_os = "macos")]
        let toolbar = toolbar.child(
            Button::new("copy-image")
                .small()
                .label("Copy")
                .disabled(!has_raw)
                .on_click(cx.listener(|v, _, _, cx| v.copy_image(cx))),
        );
        let toolbar = toolbar
            .when(self.host.is_some(), |bar| {
                bar.child(
                    Button::new("pop-out")
                        .small()
                        .label("Pop out")
                        .tooltip("Open this image in a separate window")
                        .on_click(cx.listener(|viewer, _, window, cx| viewer.detach(window, cx))),
                )
            })
            .child(
                Button::new("save-image")
                    .small()
                    .label("Save…")
                    .disabled(!has_raw)
                    .on_click(cx.listener(|v, _, _, cx| v.save_image(cx))),
            )
            .child(
                Button::new("Close")
                    .small()
                    .label("Close")
                    .on_click(cx.listener(|v, _, window, cx| v.close(window, cx))),
            );
        let viewport = div()
            .id("image-viewport")
            .test_support()
            .absolute()
            .inset_0()
            .bg(cx.theme().muted);
        let viewport = if let Some(zoom) = self.zoom {
            // Wayland can supply the display scale after the first frame.
            let scale = window.scale_factor();
            if scale != self.scroll_scale {
                self.scroll
                    .set_offset(self.scroll.offset() * (self.scroll_scale / scale));
                self.scroll_scale = scale;
                self.drag = None;
            }
            let dimensions = zoomed_size(pixels, zoom, scale);
            viewport
                .overflow_scroll()
                .track_scroll(&self.scroll)
                .cursor(CursorStyle::OpenHand)
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|viewer, event: &MouseDownEvent, _, _| {
                        viewer.drag = Some(event.position - viewer.scroll.offset());
                    }),
                )
                .on_mouse_up(
                    MouseButton::Left,
                    cx.listener(|viewer, _, _, _| viewer.drag = None),
                )
                .on_mouse_up_out(
                    MouseButton::Left,
                    cx.listener(|viewer, _, _, _| viewer.drag = None),
                )
                .on_mouse_move(cx.listener(|viewer, event: &MouseMoveEvent, _, cx| {
                    if event.dragging()
                        && let Some(start) = viewer.drag
                    {
                        viewer.scroll.set_offset(event.position - start);
                        cx.notify();
                    } else {
                        viewer.drag = None;
                    }
                }))
                .child(image.w(dimensions.width).h(dimensions.height))
        } else {
            // Keep the intrinsic image ratio out of the flex layout. Contain
            // scales the image inside this exact viewport after layout.
            viewport
                .overflow_hidden()
                .child(image.absolute().inset_0().size_full())
        };
        let view = div();
        #[cfg(target_os = "macos")]
        let view = crate::macos::window_actions(view);
        view.focus_trap("image-viewer", &self.focus)
            .key_context("ImageViewer")
            .capture_key_down(cx.listener(|v, e: &KeyDownEvent, window, cx| {
                if e.keystroke.modifiers != Modifiers::default() {
                    return;
                }
                match e.keystroke.key.as_str() {
                    "left" => {
                        v.step(-1, window, cx);
                        cx.stop_propagation();
                    }
                    "right" => {
                        v.step(1, window, cx);
                        cx.stop_propagation();
                    }
                    "escape" => {
                        v.close(window, cx);
                        cx.stop_propagation();
                    }
                    _ => {}
                }
            }))
            .on_action(cx.listener(|v, _: &CloseWindow, window, cx| v.close(window, cx)))
            .when(self.host.is_some(), |view| {
                view.capture_any_mouse_down(cx.listener(|v, e: &MouseDownEvent, w, cx| {
                    // The lightbox covers the thumbnail after click one. Only
                    // intercept its second click, not rapid gallery navigation.
                    if std::mem::take(&mut v.first_mouse_down)
                        && e.button == MouseButton::Left
                        && e.click_count == 2
                    {
                        v.detach(w, cx);
                        cx.stop_propagation();
                    }
                }))
                .on_mouse_down_out(cx.listener(
                    |v, e: &MouseDownEvent, w, cx| {
                        if e.button == MouseButton::Left {
                            if e.click_count == 2 && v.first_mouse_down {
                                v.detach(w, cx);
                            } else {
                                v.close(w, cx);
                            }
                            cx.stop_propagation();
                        }
                    },
                ))
            })
            .size_full()
            .flex()
            .flex_col()
            .bg(cx.theme().background)
            .child(toolbar)
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .child(viewport)
                    .when(self.zoom.is_some(), |pane| {
                        let theme = cx.theme();
                        pane.child(
                            Scrollbar::new(&self.scroll)
                                .mode(ScrollbarMode::Always)
                                .styles(|style| {
                                    style
                                        .track(|t| t.bg(theme.background.opacity(0.85)))
                                        .thumb(|t| t.bg(theme.foreground.opacity(0.75)))
                                }),
                        )
                    }),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::{Originals, Picture, Slide, Viewer, zoomed_size};
    use gpui_kit::{
        AppContext, DevicePixels, RenderImage, TestAppContext, base::Root, px, size,
        test::TestWindowExt,
    };
    use std::sync::Arc;

    fn thumbnail() -> Arc<RenderImage> {
        Arc::new(RenderImage::new(vec![image::Frame::new(
            image::RgbaImage::new(1, 1),
        )]))
    }

    #[gpui_kit::test]
    fn viewers_share_only_the_same_original_and_forget_failed_loads(cx: &mut TestAppContext) {
        let key = ("".into(), "aa".into(), 2, false);
        let picture = cx.update(|cx| {
            let first = Picture::get(thumbnail(), Some(key.clone()), cx);
            let second = Picture::get(thumbnail(), Some(key.clone()), cx);
            assert_eq!(first, second);
            let cache = cx.default_global::<Originals>();
            assert!(
                cache
                    .lookup(&("other".into(), "aa".into(), 2, false))
                    .is_none()
            );
            assert!(cache.lookup(&("".into(), "bb".into(), 2, false)).is_none());
            assert!(cache.lookup(&("".into(), "aa".into(), 1, false)).is_none());
            first
        });
        // Empty socket path fails locally. The old viewer retains its preview.
        cx.run_until_parked();
        cx.update(|cx| {
            assert!(cx.default_global::<Originals>().lookup(&key).is_none());
            assert!(picture.read(cx).status.is_some());
        });
    }

    #[gpui_kit::test]
    fn cached_originals_expire_by_recency_and_decoded_size(cx: &mut TestAppContext) {
        let mut cache = Originals::default();
        let key = |i| ("path".into(), "aa".into(), i, false);
        for i in 0..5 {
            let picture = cx.update(|cx| Picture::get(thumbnail(), None, cx));
            cache.active.insert(key(i), picture.downgrade());
            cache.remember(picture, 4);
            assert!(cache.lookup(&key(0)).is_some());
        }
        assert_eq!(cache.recent.len(), 4);
        assert!(cache.lookup(&key(1)).is_none());
        // A max-size image (120 MiB) fits under the 128 MiB cap alongside small entries,
        // while an entry over the cap evicts older entries without evicting itself.
        cache.remember(
            cx.update(|cx| Picture::get(thumbnail(), None, cx)),
            128 * 1024 * 1024,
        );
        assert_eq!(cache.recent.len(), 1);
        assert!(cache.lookup(&key(0)).is_none());
    }

    #[test]
    fn actual_size_maps_one_image_pixel_to_one_retina_pixel() {
        let original = size(DevicePixels(1440), DevicePixels(900));
        assert_eq!(zoomed_size(original, 1, 2.), size(px(720.), px(450.)));
        assert_eq!(zoomed_size(original, 2, 2.), size(px(1440.), px(900.)));
    }

    #[test]
    fn suggested_save_name_uses_format_fallback_when_empty_or_extensionless() {
        let mut jpg = Vec::new();
        ::image::DynamicImage::ImageRgb8(::image::RgbImage::new(2, 2))
            .write_to(
                &mut std::io::Cursor::new(&mut jpg),
                ::image::ImageFormat::Jpeg,
            )
            .unwrap();
        assert_eq!(super::suggested_save_name(None, &jpg), "image.jpg");
        assert_eq!(super::suggested_save_name(Some(".."), &jpg), "image.jpg");
        assert_eq!(super::suggested_save_name(Some("photo"), &jpg), "photo.jpg");
        assert_eq!(
            super::suggested_save_name(Some("diagram.png"), &jpg),
            "diagram.png"
        );
    }

    #[gpui_kit::test]
    fn viewer_deduplicates_open_window_across_gallery_slides_and_cleans_up(
        cx: &mut TestAppContext,
    ) {
        cx.update(crate::init);
        let main = cx.open_window(size(px(600.), px(400.)), |window, cx| {
            Root::new(cx.new(|_| gpui_kit::Empty), window, cx)
        });
        let s0 = ("".into(), "aa".into(), 9, false);
        let s1 = ("".into(), "aa".into(), 10, false);
        let slides = || {
            vec![
                Slide {
                    preview: thumbnail(),
                    source: Some(s0.clone()),
                    filename: Some("first.png".into()),
                },
                Slide {
                    preview: thumbnail(),
                    source: Some(s1.clone()),
                    filename: Some("second.png".into()),
                },
            ]
        };
        cx.update_window(main.into(), |_, window, cx| {
            super::open(slides(), 0, Default::default(), window, cx);
            super::open(slides(), 0, Default::default(), window, cx);
        })
        .unwrap();
        cx.run_until_parked();
        assert_eq!(cx.windows().len(), 2);

        // Opening slide 1 of the same gallery reuses the existing window and jumps to slide 1.
        cx.update_window(main.into(), |_, window, cx| {
            super::open(slides(), 1, Default::default(), window, cx);
        })
        .unwrap();
        cx.run_until_parked();
        assert_eq!(cx.windows().len(), 2);

        // Growing the gallery refreshes the existing viewer's slides and lands on the new slide.
        let s2 = ("".into(), "aa".into(), 11, false);
        let mut grown = slides();
        grown.push(Slide {
            preview: Arc::new(RenderImage::new(vec![image::Frame::new(
                image::RgbaImage::new(1800, 1000),
            )])),
            source: Some(s2.clone()),
            filename: Some("third.png".into()),
        });
        cx.update_window(main.into(), |_, window, cx| {
            let viewport = super::Viewport {
                zoom: Some(2),
                offset: gpui_kit::point(px(-90.), px(-60.)).scale(2.),
            };
            super::open(grown, 2, viewport, window, cx);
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
            assert_eq!(window.find("slide-counter").label(), Some("3 / 3"));
            let (_, weak) = cx.default_global::<Originals>().windows[&s2]
                .clone()
                .unwrap();
            let view = weak.upgrade().unwrap();
            assert_eq!(view.read(cx).zoom, Some(2));
            assert_eq!(
                view.read(cx).scroll.offset(),
                gpui_kit::point(px(-180.), px(-120.))
            );
            window.press("left", cx);
            assert_eq!(view.read(cx).zoom, None);
            assert_eq!(view.read(cx).scroll.offset(), Default::default());
            window.remove_window();
        })
        .unwrap();
        cx.run_until_parked();
        assert_eq!(cx.windows().len(), 1);
        cx.update(|cx| {
            let windows = &cx.default_global::<Originals>().windows;
            assert!(!windows.contains_key(&s0));
            assert!(!windows.contains_key(&s1));
            assert!(!windows.contains_key(&s2));
        });
    }

    #[gpui_kit::test]
    fn portrait_fits_the_viewport_and_zoom_scrolls_on_both_axes(cx: &mut TestAppContext) {
        cx.update(crate::init);
        let window = cx.open_window(size(px(380.), px(240.)), |window, cx| {
            let frame = image::Frame::new(image::RgbaImage::new(600, 1400));
            let slide = Slide {
                preview: Arc::new(RenderImage::new(vec![frame])),
                source: None,
                filename: None,
            };
            let view = cx.new(|cx| Viewer::new(vec![slide], 0, None, window, cx));
            Root::new(view, window, cx)
        });
        cx.update_window(window.into(), |_, w, cx| {
            use gpui_kit::point;
            w.set_scale_factor(1.);
            w.render_frame(cx);
            let area = w.find("image-viewport").bounds();
            assert!(area.bottom() <= px(240.));
            assert_eq!(w.find("viewer-image").bounds(), area);
            let fit = w.find("Fit").bounds();
            let actual = w.find("100%").bounds();
            let double = w.find("200%").bounds();
            assert_eq!(fit.top(), double.top());
            assert!(double.right() <= px(380.));
            assert_eq!(fit.right() + px(1.), actual.left());
            assert_eq!(actual.right() + px(1.), double.left());
            assert_eq!(w.find("Fit").checked(), Some(true));
            w.click("200%", cx);
            assert_eq!(w.find("Fit").checked(), Some(false));
            assert_eq!(w.find("200%").checked(), Some(true));
            assert_eq!(w.find("200%").bounds(), double);
            let vertical = point(area.right() - px(6.), area.top() + px(15.));
            w.drag(vertical, vertical + point(px(0.), px(80.)), cx);
            let horizontal = point(area.left() + px(16.), area.bottom() - px(6.));
            w.drag(horizontal, horizontal + point(px(100.), px(0.)), cx);
            w.render_frame(cx);
            let zoomed = w.find("viewer-image").bounds();
            assert!(zoomed.top() < area.top() && zoomed.left() < area.left());
            w.click("Fit", cx);
            assert_eq!(w.find("viewer-image").bounds(), area);
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn viewer_steps_gallery_with_arrows_and_handles_copy_and_oversized_state(
        cx: &mut TestAppContext,
    ) {
        cx.update(crate::init);
        let mut entity = None;
        let window = cx.open_window(size(px(800.), px(500.)), |window, cx| {
            let slides = vec![
                Slide {
                    preview: thumbnail(),
                    source: None,
                    filename: Some("first.png".into()),
                },
                Slide {
                    preview: thumbnail(),
                    source: None,
                    filename: Some("second.jpg".into()),
                },
            ];
            let view = cx.new(|cx| Viewer::new(slides, 0, None, window, cx));
            entity = Some(view.clone());
            Root::new(view, window, cx)
        });
        let view = entity.unwrap();
        let mut png = Vec::new();
        ::image::DynamicImage::ImageRgba8(::image::RgbaImage::new(2, 2))
            .write_to(
                &mut std::io::Cursor::new(&mut png),
                ::image::ImageFormat::Png,
            )
            .unwrap();
        let mut jpg = Vec::new();
        ::image::DynamicImage::ImageRgb8(::image::RgbImage::new(2, 2))
            .write_to(
                &mut std::io::Cursor::new(&mut jpg),
                ::image::ImageFormat::Jpeg,
            )
            .unwrap();
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            assert!(window.find("prev-slide").visible());
            assert!(window.find("next-slide").visible());
            // Oversized / preview-only slide disables Save (and Copy on macOS).
            assert_eq!(window.find("save-image").disabled(), Some(true));
            #[cfg(target_os = "macos")]
            assert_eq!(window.find("copy-image").disabled(), Some(true));
            assert_eq!(view.read(cx).index, 0);
            window.press("right", cx);
            assert_eq!(view.read(cx).index, 1);
            window.press("left", cx);
            assert_eq!(view.read(cx).index, 0);

            let pic = view.read(cx).current_picture().clone();
            pic.update(cx, |p, _| p.raw = Some(Arc::new(png.clone())));
            window.render_frame(cx);
            assert_ne!(window.find("save-image").disabled(), Some(true));
            #[cfg(target_os = "macos")]
            {
                window.click("copy-image", cx);
                assert_eq!(view.read(cx).notice.as_deref(), Some("Copied"));
                assert!(cx.read_from_clipboard().is_some());
            }
            // Non-PNG still on slide 1 transcodes to PNG on macOS.
            window.press("right", cx);
            let pic1 = view.read(cx).current_picture().clone();
            pic1.update(cx, |p, _| p.raw = Some(Arc::new(jpg.clone())));
            window.render_frame(cx);
            #[cfg(target_os = "macos")]
            window.click("copy-image", cx);
        })
        .unwrap();
        #[cfg(target_os = "macos")]
        {
            cx.run_until_parked();
            cx.read(|cx| assert_eq!(view.read(cx).notice.as_deref(), Some("Copied")));
        }
    }
}
