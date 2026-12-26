use super::*;
use crate::{CloseWindow, media};
use gpui_kit::base::Selectable;
use std::{
    collections::{HashMap, VecDeque},
    path::PathBuf,
    sync::Arc,
};

type Source = (PathBuf, String, u32);

// Each open window owns the shared picture. Retain a few recently used
// originals after close, but never keep a download alive just for the cache.
#[derive(Default)]
struct Originals {
    active: HashMap<Source, WeakEntity<Picture>>,
    windows: HashMap<Source, Option<AnyWindowHandle>>,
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
        while self.recent.len() > 4
            || self.recent.iter().map(|(_, n)| n).sum::<usize>() > 96 * 1024 * 1024
        {
            self.recent.pop_front();
        }
    }
}

struct Picture {
    image: Arc<RenderImage>,
    status: Option<&'static str>,
    _load: Option<Task<()>>,
}

impl Picture {
    fn get(preview: Arc<RenderImage>, source: Option<Source>, cx: &mut App) -> Entity<Self> {
        let Some(key) = source else {
            return cx.new(|_| Self {
                image: preview,
                status: Some("Preview only · over 24 MiB"),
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
            let job = cx.background_spawn(media::original(key.0.clone(), key.1.clone(), key.2));
            let task = cx.spawn(async move |picture, cx| {
                let result = job.await;
                let _ = picture.update(cx, |picture, cx| {
                    match result {
                        Ok(image) => {
                            let bytes = (0..image.frame_count())
                                .filter_map(|i| image.as_bytes(i))
                                .map(<[u8]>::len)
                                .sum();
                            picture.image = image;
                            picture.status = None;
                            let entity = cx.entity();
                            cx.default_global::<Originals>().remember(entity, bytes);
                        }
                        Err(error) => {
                            picture.status = Some(error);
                            cx.default_global::<Originals>().active.remove(&key);
                        }
                    }
                    cx.notify();
                });
            });
            Self {
                image: preview,
                status: Some("Loading original…"),
                _load: Some(task),
            }
        })
    }
}

struct Viewer {
    focus: FocusHandle,
    picture: Entity<Picture>,
    zoom: Option<u8>,
    scroll: ScrollHandle,
    drag: Option<Point<Pixels>>,
}

pub(super) fn open(
    preview: Arc<RenderImage>,
    source: Option<Source>,
    window: &Window,
    cx: &mut App,
) {
    if let Some(key) = &source {
        match cx.default_global::<Originals>().windows.get(key).copied() {
            Some(None) => return,
            Some(Some(existing)) => {
                if existing
                    .update(cx, |_, window, _| window.activate_window())
                    .is_ok()
                {
                    return;
                }
                cx.default_global::<Originals>().windows.remove(key);
            }
            None => {}
        }
        cx.default_global::<Originals>()
            .windows
            .insert(key.clone(), None);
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
    let track = source.clone();
    let cleanup = source.clone();
    let opening = gpui_kit::open_window(options, cx, move |window, cx| {
        window.set_window_title("Keycap Image");
        let handle = window.window_handle();
        if let Some(key) = &track {
            cx.default_global::<Originals>()
                .windows
                .insert(key.clone(), Some(handle));
        }
        cx.new(|cx: &mut Context<Viewer>| {
            if let Some(key) = track {
                cx.on_release(move |_, cx| {
                    let windows = &mut cx.default_global::<Originals>().windows;
                    if windows.get(&key) == Some(&Some(handle)) {
                        windows.remove(&key);
                    }
                })
                .detach();
            }
            let focus = cx.focus_handle();
            focus.focus(window, cx);
            let picture = Picture::get(preview, source, cx);
            cx.observe(&picture, |_, _, cx| cx.notify()).detach();
            Viewer {
                focus,
                picture,
                zoom: None,
                scroll: ScrollHandle::new(),
                drag: None,
            }
        })
    });
    cx.spawn(async move |cx| {
        if opening.await.is_err()
            && let Some(key) = cleanup
        {
            cx.update(|cx| {
                let windows = &mut cx.default_global::<Originals>().windows;
                if windows.get(&key) == Some(&None) {
                    windows.remove(&key);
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
        let picture = self.picture.read(cx);
        let pixels = picture.image.size(0);
        let info = picture
            .status
            .map(str::to_owned)
            .unwrap_or_else(|| format!("{} × {}", pixels.width.0, pixels.height.0));
        let image = img(picture.image.clone())
            .id("viewer-image")
            .object_fit(ObjectFit::Contain)
            .test_support();
        let toolbar = div()
            .flex()
            .items_center()
            .gap_2()
            .px_3()
            .py_2()
            .border_b_1()
            .border_color(cx.theme().border)
            .child(div().flex_1().min_w_0().truncate().text_xs().child(info))
            .children(
                [("Fit", None), ("100%", Some(1)), ("200%", Some(2))]
                    .into_iter()
                    .map(|(label, zoom)| {
                        Button::new(label)
                            .small()
                            .label(label)
                            .selected(self.zoom == zoom)
                            .on_click(cx.listener(move |viewer, _, _, cx| {
                                viewer.zoom = zoom;
                                viewer.scroll.set_offset(Point::default());
                                viewer.drag = None;
                                cx.notify();
                            }))
                    }),
            )
            .child(
                Button::new("Close")
                    .small()
                    .label("Close")
                    .on_click(|_, window, _| window.remove_window()),
            );
        let viewport = div()
            .id("image-viewport")
            .test_support()
            .flex_1()
            .min_h_0()
            .w_full()
            .bg(cx.theme().muted);
        let viewport = if let Some(zoom) = self.zoom {
            let dimensions = zoomed_size(pixels, zoom, window.scale_factor());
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
            viewport.child(image.size_full())
        };
        let view = div();
        #[cfg(target_os = "macos")]
        let view = crate::macos::window_actions(view);
        view.track_focus(&self.focus)
            .key_context("ImageViewer")
            .on_action(|_: &CloseWindow, window, _| window.remove_window())
            .size_full()
            .flex()
            .flex_col()
            .bg(cx.theme().background)
            .child(toolbar)
            .child(viewport)
    }
}

#[cfg(test)]
mod tests {
    use super::{Originals, Picture, zoomed_size};
    use gpui_kit::{AppContext, DevicePixels, RenderImage, TestAppContext, px, size};
    use std::sync::Arc;

    fn thumbnail() -> Arc<RenderImage> {
        Arc::new(RenderImage::new(vec![image::Frame::new(
            image::RgbaImage::new(1, 1),
        )]))
    }

    #[gpui_kit::test]
    fn viewers_share_only_the_same_original_and_forget_failed_loads(cx: &mut TestAppContext) {
        let key = ("".into(), "aa".into(), 2);
        let picture = cx.update(|cx| {
            let first = Picture::get(thumbnail(), Some(key.clone()), cx);
            let second = Picture::get(thumbnail(), Some(key.clone()), cx);
            assert_eq!(first, second);
            let cache = cx.default_global::<Originals>();
            assert!(cache.lookup(&("other".into(), "aa".into(), 2)).is_none());
            assert!(cache.lookup(&("".into(), "bb".into(), 2)).is_none());
            assert!(cache.lookup(&("".into(), "aa".into(), 1)).is_none());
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
        let key = |i| ("path".into(), "aa".into(), i);
        for i in 0..5 {
            let picture = cx.update(|cx| Picture::get(thumbnail(), None, cx));
            cache.active.insert(key(i), picture.downgrade());
            cache.remember(picture, 4);
            assert!(cache.lookup(&key(0)).is_some());
        }
        assert_eq!(cache.recent.len(), 4);
        assert!(cache.lookup(&key(1)).is_none());
        cache.remember(
            cx.update(|cx| Picture::get(thumbnail(), None, cx)),
            96 * 1024 * 1024,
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

    #[gpui_kit::test]
    fn viewer_deduplicates_open_window_per_source_and_cleans_up_on_close(cx: &mut TestAppContext) {
        cx.update(crate::init);
        let main = cx.open_window(size(px(600.), px(400.)), |window, cx| {
            gpui_kit::base::Root::new(cx.new(|_| gpui_kit::Empty), window, cx)
        });
        let source = ("".into(), "aa".into(), 9);
        cx.update_window(main.into(), |_, window, cx| {
            super::open(thumbnail(), Some(source.clone()), window, cx);
            super::open(thumbnail(), Some(source.clone()), window, cx);
        })
        .unwrap();
        cx.run_until_parked();
        assert_eq!(cx.windows().len(), 2);

        // Opening again while open activates instead of spawning a duplicate.
        cx.update_window(main.into(), |_, window, cx| {
            super::open(thumbnail(), Some(source.clone()), window, cx);
        })
        .unwrap();
        cx.run_until_parked();
        assert_eq!(cx.windows().len(), 2);

        // Closing removes the entry so the image can be opened again.
        let viewer = cx
            .windows()
            .into_iter()
            .find(|w| w.window_id() != main.window_id())
            .unwrap();
        cx.update_window(viewer, |_, window, _| window.remove_window())
            .unwrap();
        cx.run_until_parked();
        assert_eq!(cx.windows().len(), 1);
        cx.update(|cx| {
            assert!(
                !cx.default_global::<Originals>()
                    .windows
                    .contains_key(&source)
            )
        });
    }
}
