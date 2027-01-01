//! Main window geometry is local to this machine and independent of chat history.
use crate::settings;
use gpui_kit::{App, Bounds, Pixels, Point, Size, Window, WindowBounds, WindowOptions, px, size};
use serde::{Deserialize, Serialize};

const FILE: &str = "window.json";

#[derive(Serialize, Deserialize)]
struct Placement {
    display: Option<String>,
    bounds: Bounds<Pixels>,
    maximized: bool,
}

pub fn save(window: &Window, cx: &App) {
    let state = window.window_bounds();
    let placement = Placement {
        display: window
            .display(cx)
            .and_then(|d| d.uuid().ok())
            .map(|id| id.to_string()),
        // Reopen fullscreen windows normally. GPUI reports the restore frame
        // on macOS and Wayland, but only the current frame on X11.
        bounds: state.get_bounds(),
        maximized: matches!(state, WindowBounds::Maximized(_)),
    };
    if settings::save_state(FILE, &placement).is_err() {
        eprintln!("Could not save window placement");
    }
}

fn minimum() -> Size<Pixels> {
    size(px(720.), px(440.))
}

pub fn options(live: bool, cx: &App) -> WindowOptions {
    let saved = if live {
        settings::load_state::<Option<Placement>>(FILE).unwrap_or_default()
    } else {
        None
    };
    restore(saved, cx)
}

fn restore(saved: Option<Placement>, cx: &App) -> WindowOptions {
    let mut options = WindowOptions {
        window_min_size: Some(minimum()),
        ..Default::default()
    };
    let saved = saved.filter(|p| !p.bounds.is_empty()).unwrap_or(Placement {
        display: None,
        bounds: Bounds::new(Point::default(), size(px(940.), px(620.))),
        maximized: false,
    });
    let display = saved.display.and_then(|id| {
        // X11 screens share a placeholder UUID. Prefer the selected root.
        cx.primary_display()
            .into_iter()
            .chain(cx.displays())
            .find(|d| d.uuid().is_ok_and(|uuid| uuid.to_string() == id))
    });
    let bounds = if let Some(display) = display {
        options.display_id = Some(display.id());
        fit(saved.bounds, display.visible_bounds())
    } else {
        // A half-point origin can cause AppKit to grow the frame by a point.
        Bounds::centered(None, saved.bounds.size.max(&minimum()), cx).map_origin(|v| v.round())
    };
    options.window_bounds = Some(if saved.maximized {
        WindowBounds::Maximized(bounds)
    } else {
        WindowBounds::Windowed(bounds)
    });
    options
}

fn fit(bounds: Bounds<Pixels>, visible: Bounds<Pixels>) -> Bounds<Pixels> {
    let size = bounds.size.max(&minimum()).min(&visible.size);
    let last = visible.bottom_right() - Point::from(size);
    Bounds::new(bounds.origin.clamp(&visible.origin, &last), size)
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::{TestAppContext, point};

    fn frame(x: f32, y: f32, w: f32, h: f32) -> Bounds<Pixels> {
        Bounds::new(point(px(x), px(y)), size(px(w), px(h)))
    }

    #[gpui_kit::test]
    fn larger_window_keeps_its_size_and_location(cx: &mut TestAppContext) {
        cx.update(|cx| {
            let display = cx.primary_display().unwrap();
            let saved = Placement {
                display: Some(display.uuid().unwrap().to_string()),
                bounds: frame(165., 70., 1536., 990.),
                maximized: false,
            };
            let bytes = serde_json::to_vec(&saved).unwrap();
            let options = restore(serde_json::from_slice(&bytes).unwrap(), cx);
            assert_eq!(options.display_id, Some(display.id()));
            assert_eq!(
                options.window_bounds,
                Some(WindowBounds::Windowed(saved.bounds))
            );
        });
    }

    #[gpui_kit::test]
    fn disconnected_display_recenters_on_the_primary_screen(cx: &mut TestAppContext) {
        cx.update(|cx| {
            let saved = Placement {
                display: Some("unplugged".into()),
                bounds: frame(3000., 50., 1201., 801.),
                maximized: true,
            };
            let options = restore(Some(saved), cx);
            assert_eq!(options.display_id, None);
            assert_eq!(
                options.window_bounds,
                Some(WindowBounds::Maximized(frame(360., 140., 1201., 801.)))
            );
        });
    }

    #[test]
    fn fit_respects_the_dock_menu_bar_and_smaller_work_area() {
        let visible = frame(65., 32., 1200., 768.);
        assert_eq!(fit(frame(200., 80., 1600., 1000.), visible), visible);
        assert_eq!(
            fit(frame(-20., 0., 940., 620.), visible),
            frame(65., 32., 940., 620.)
        );
        assert_eq!(
            fit(frame(880., 500., 20., 20.), visible),
            frame(545., 360., 720., 440.)
        );
    }
}
