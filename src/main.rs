mod actions;
mod backend;
mod chat;
mod content;
mod inbox;
#[cfg(target_os = "macos")]
mod macos;
mod media;
mod preview;
mod rpc;
mod settings;
mod timing;
mod worker;

use gpui_kit::*;
use inbox::Inbox;

actions!(
    keycap,
    [
        Quit,
        CloseWindow,
        FindChat,
        NextChat,
        PreviousChat,
        NextUnread,
        NeedsMe,
        NextEmojiCategory,
        PreviousEmojiCategory,
        Refresh,
        Commands,
        Preferences,
        FindMessage,
        SearchInbox,
        FindNext,
        FindPrevious,
        Latest
    ]
);

const ICON: &[u8] = include_bytes!("../packaging/keycap.png");
const APP_ID: &str = "app.keycap.chat";

// Cargo launches a bare executable. Packaged builds use the bundle icon.
#[cfg(all(target_os = "macos", not(keycap_bundled)))]
fn set_dock_icon() {
    use objc2::{AllocAnyThread, MainThreadMarker};
    use objc2_app_kit::{NSApplication, NSImage};
    use objc2_foundation::NSData;

    let app = NSApplication::sharedApplication(MainThreadMarker::new().unwrap());
    let icon = NSImage::initWithData(NSImage::alloc(), &NSData::with_bytes(ICON)).unwrap();
    // SAFETY: AppKit requires a non-null NSImage here.
    unsafe { app.setApplicationIconImage(Some(&icon)) };
}

fn init(cx: &mut App) {
    gpui_kit::init(cx);
    let mac = cfg!(target_os = "macos");
    cx.bind_keys([
        KeyBinding::new(
            if mac { "cmd-shift-p" } else { "ctrl-shift-p" },
            Commands,
            None,
        ),
        KeyBinding::new(if mac { "cmd-," } else { "ctrl-," }, Preferences, None),
        KeyBinding::new(if mac { "cmd-f" } else { "ctrl-f" }, FindMessage, None),
        KeyBinding::new(
            if mac { "cmd-shift-f" } else { "ctrl-shift-f" },
            SearchInbox,
            None,
        ),
        KeyBinding::new(if mac { "cmd-g" } else { "ctrl-g" }, FindNext, None),
        KeyBinding::new(
            if mac { "cmd-shift-g" } else { "ctrl-shift-g" },
            FindPrevious,
            None,
        ),
        KeyBinding::new(
            if mac { "cmd-shift-i" } else { "ctrl-shift-i" },
            NeedsMe,
            None,
        ),
        KeyBinding::new("alt-shift-down", NextUnread, None),
        // Override gpui-base's Linux Input AddCursorBelow binding.
        KeyBinding::new("alt-shift-down", NextUnread, Some("Input")),
        KeyBinding::new(if mac { "cmd-end" } else { "ctrl-end" }, Latest, None),
        #[cfg(target_os = "macos")]
        KeyBinding::new("cmd-q", Quit, None),
        #[cfg(target_os = "macos")]
        KeyBinding::new("cmd-w", CloseWindow, None),
        #[cfg(target_os = "macos")]
        KeyBinding::new("cmd-k", FindChat, None),
        #[cfg(not(target_os = "macos"))]
        KeyBinding::new("ctrl-q", Quit, None),
        #[cfg(not(target_os = "macos"))]
        KeyBinding::new("ctrl-k", FindChat, None),
        #[cfg(target_os = "macos")]
        KeyBinding::new("cmd-r", Refresh, None),
        #[cfg(not(target_os = "macos"))]
        KeyBinding::new("ctrl-r", Refresh, None),
        KeyBinding::new("escape", CloseWindow, Some("ImageViewer")),
        #[cfg(not(target_os = "macos"))]
        KeyBinding::new("ctrl-w", CloseWindow, Some("ImageViewer")),
        KeyBinding::new("tab", NextEmojiCategory, Some("EmojiPicker")),
        KeyBinding::new("shift-tab", PreviousEmojiCategory, Some("EmojiPicker")),
        KeyBinding::new("ctrl-tab", NextChat, None),
        KeyBinding::new("ctrl-shift-tab", PreviousChat, None),
    ]);
    #[cfg(target_os = "macos")]
    macos::install_menus(cx);
}

fn main() {
    if let Err(error) = run() {
        eprintln!("{error}");
        // A desktop launcher has no terminal for login or startup diagnostics.
        if cfg!(keycap_bundled) && std::env::args_os().len() == 1 {
            gpui_kit::application()
                .with_assets(assets::Assets)
                .with_quit_mode(QuitMode::LastWindowClosed)
                .run(move |cx| {
                    init(cx);
                    cx.on_action(|_: &Quit, cx| cx.quit())
                        .on_action(|_: &CloseWindow, cx| cx.quit());
                    let bounds = Bounds::centered(None, size(px(520.), px(210.)), cx);
                    let options = WindowOptions {
                        app_id: Some(APP_ID.into()),
                        window_bounds: Some(WindowBounds::Windowed(bounds)),
                        ..Default::default()
                    };
                    gpui_kit::open_window(options, cx, move |window, cx| {
                        window.set_window_title("Keycap");
                        cx.activate(true);
                        cx.new(|_| StartupError(error))
                    })
                    .detach();
                });
        }
        std::process::exit(1);
    }
}

struct StartupError(&'static str);

impl Render for StartupError {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .p_6()
            .flex()
            .flex_col()
            .gap_3()
            .child("Keycap could not start")
            .child(self.0)
    }
}

fn run() -> Result<(), &'static str> {
    use backend::Backend;
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    let mut service = match args.as_slice() {
        [] => Some(rpc::service::Service::start()?),
        [arg] if arg == "--preview" => None,
        [arg] if arg == "--service-check" => return rpc::service::check(),
        [arg] if arg == "--login" => return rpc::service::login(),
        _ => return Err("Usage: keycap [--preview | --login | --service-check]"),
    };
    let backend = service.as_ref().map(|helper| Backend(helper.path()));
    gpui_kit::application()
        .with_assets(assets::Assets)
        .with_quit_mode(QuitMode::Explicit)
        .run(move |cx| {
            init(cx);
            if service.is_some() {
                // macOS can terminate the process without unwinding run().
                cx.on_app_quit(move |_| {
                    let helper = service.take();
                    async move { drop(helper) }
                })
                .detach();
            }
            #[cfg(all(target_os = "macos", not(keycap_bundled)))]
            set_dock_icon();
            cx.set_app_identity(APP_ID, "Keycap");
            let bounds = Bounds::centered(None, size(px(940.), px(620.)), cx);
            let options = WindowOptions {
                app_id: Some(APP_ID.into()),
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                window_min_size: Some(size(px(720.), px(440.))),
                ..Default::default()
            };
            let opening = gpui_kit::open_window(options, cx, move |window, cx| {
                window.set_window_title("Keycap");
                cx.activate(true);
                let inbox = cx.new(|cx| {
                    let mut inbox = match backend {
                        None => Inbox::new(preview::conversations(), window, cx),
                        Some(backend) => Inbox::live(backend, window, cx),
                    };
                    inbox.load_settings(window, cx);
                    inbox
                });
                // Closing the inbox also closes any remaining image windows.
                let main = window.window_handle();
                cx.on_window_closed(move |cx, id| {
                    if id == main.window_id() {
                        cx.quit();
                    }
                })
                .detach();
                let handle = inbox.downgrade();
                window.on_window_should_close(cx, move |_, cx| {
                    handle.update(cx, Inbox::can_close).unwrap_or(true)
                });
                let handle = inbox.downgrade();
                cx.on_action(move |_: &Quit, cx| {
                    if handle.update(cx, Inbox::can_close).unwrap_or(true) {
                        cx.quit();
                    } else {
                        // A larger image window can cover the pending-send notice.
                        cx.defer(move |cx| {
                            let _ = main.update(cx, |_, window, _| window.activate_window());
                        });
                    }
                });
                inbox
            });
            cx.spawn(async move |_| {
                opening.await.expect("could not open the Keycap window");
            })
            .detach();
        });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{Inbox, init, preview};
    use gpui_kit::{AppContext, TestAppContext, base::Root, px, size, test::TestWindowExt};

    #[gpui_kit::test]
    fn browse_filter_and_copy(cx: &mut TestAppContext) {
        cx.update(init);
        let window = cx.open_window(size(px(940.), px(620.)), |window, cx| {
            let inbox = cx.new(|cx| Inbox::new(preview::conversations(), window, cx));
            Root::new(inbox, window, cx)
        });
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            assert_eq!(window.find("thread").label(), Some("forge #api"));
            window.press("ctrl-tab", cx);
            assert_eq!(window.find("thread").label(), Some("forge #builds"));
            window.press("ctrl-shift-tab", cx);
            assert_eq!(window.find("thread").label(), Some("forge #api"));

            window.click("dm-2", cx);
            assert_eq!(window.find("thread").label(), Some("eli"));
            let find = if cfg!(target_os = "macos") {
                "cmd-k"
            } else {
                "ctrl-k"
            };
            window.press(find, cx);
            window.input("FORGE", cx);
            assert_eq!(window.find("thread").label(), Some("forge #api"));
            window.input("x", cx);
            assert!(window.try_find("thread").is_none());
            window.press("escape", cx);
            assert_eq!(window.find("thread").label(), Some("eli"));
            window.input("forge", cx);
            window.press("ctrl-tab", cx);
            assert_eq!(window.find("thread").label(), Some("forge #builds"));
            window.press("enter", cx);
        })
        .unwrap();
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            assert_eq!(window.find("search").value(), Some(""));
            assert_eq!(window.find("thread").label(), Some("forge #builds"));

            assert!(window.try_find("format").is_none());
            for enabled in [false, true] {
                window.click("settings", cx);
                window.click("Code blocks", cx);
                window.click("close-panel", cx);
                assert_eq!(window.try_find("copy").is_some(), enabled);
            }
            window.click("copy", cx);
            assert_eq!(
                cx.read_from_clipboard().unwrap().text().as_deref(),
                Some("cargo test -p gateway pagination")
            );
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn long_code_and_keyboard_focus(cx: &mut TestAppContext) {
        use gpui_kit::{ScrollDelta, point};
        cx.update(init);
        let window = cx.open_window(size(px(940.), px(620.)), |window, cx| {
            let mut chats = preview::conversations();
            chats[0].messages[2].body = format!("```sh\n{}\n```", "word ".repeat(50));
            let inbox = cx.new(|cx| Inbox::new(chats, window, cx));
            Root::new(inbox, window, cx)
        });
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            let left = window.find("snippet").bounds().left();
            window.scroll("code", ScrollDelta::Pixels(point(px(-100.), px(0.))), cx);
            assert!(window.find("snippet").bounds().left() < left);
            for _ in 0..6 {
                window.press("tab", cx);
                if window.find("copy").focused() == Some(true) {
                    break;
                }
            }
            assert_eq!(window.find("copy").focused(), Some(true));
            window.press("ctrl-tab", cx);
            assert_eq!(window.find("thread").label(), Some("forge #builds"));
            window.press("ctrl-tab", cx);
            assert_eq!(window.find("thread").label(), Some("maya"));
        })
        .unwrap();
    }
}
