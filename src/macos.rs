use super::*;
use gpui_kit::component::input;

actions!(
    keycap,
    [About, Hide, HideOthers, ShowAll, Minimize, Zoom, Help]
);

pub(super) fn install_menus(cx: &mut App) {
    cx.on_action(|_: &Hide, cx| cx.hide())
        .on_action(|_: &HideOthers, cx| cx.hide_other_apps())
        .on_action(|_: &ShowAll, cx| cx.unhide_other_apps())
        .on_action(|_: &Help, cx| cx.open_url(env!("CARGO_PKG_REPOSITORY")));

    cx.bind_keys([
        KeyBinding::new("cmd-h", Hide, None),
        KeyBinding::new("cmd-alt-h", HideOthers, None),
        KeyBinding::new("cmd-m", Minimize, None),
    ]);

    // GPUI reads the keymap when it builds the native menu.
    cx.set_menus([
        Menu::new("Keycap").items([
            MenuItem::action("About Keycap", About),
            MenuItem::Separator,
            MenuItem::action("Settings…", Preferences),
            MenuItem::Separator,
            MenuItem::os_submenu("Services", SystemMenuType::Services),
            MenuItem::Separator,
            MenuItem::action("Hide Keycap", Hide),
            MenuItem::action("Hide Others", HideOthers),
            MenuItem::action("Show All", ShowAll),
            MenuItem::Separator,
            MenuItem::action("Quit Keycap", Quit),
        ]),
        Menu::new("File").items([MenuItem::action("Close Window", CloseWindow)]),
        Menu::new("Edit").items([
            MenuItem::os_action("Undo", input::Undo, OsAction::Undo),
            MenuItem::os_action("Redo", input::Redo, OsAction::Redo),
            MenuItem::Separator,
            MenuItem::os_action("Cut", input::Cut, OsAction::Cut),
            MenuItem::os_action("Copy", input::Copy, OsAction::Copy),
            MenuItem::os_action("Paste", input::Paste, OsAction::Paste),
            MenuItem::os_action("Select All", input::SelectAll, OsAction::SelectAll),
            MenuItem::Separator,
            MenuItem::action("Find in Conversation…", FindMessage),
            MenuItem::action("Search All Conversations…", SearchInbox),
            MenuItem::action("Find Next", FindNext),
            MenuItem::action("Find Previous", FindPrevious),
        ]),
        Menu::new("View").items([
            MenuItem::action("Command Palette…", Commands),
            MenuItem::action("Toggle Sidebar", ToggleSidebar),
            MenuItem::action("Conversation Inspector", ToggleDetails),
            MenuItem::action("Refresh", Refresh),
        ]),
        Menu::new("Go").items([
            MenuItem::action("Back", NavigateBack),
            MenuItem::action("Forward", NavigateForward),
            MenuItem::Separator,
            MenuItem::action("Switch Conversation…", FindChat),
            MenuItem::action("Needs Me…", NeedsMe),
            MenuItem::action("Next Unread Conversation", NextUnread),
            MenuItem::action("Next Conversation", NextChat),
            MenuItem::action("Previous Conversation", PreviousChat),
            MenuItem::Separator,
            MenuItem::action("Jump to Latest Message", Latest),
        ]),
        Menu::new("Window").items([
            MenuItem::action("Minimize", Minimize),
            MenuItem::action("Zoom", Zoom),
        ]),
        Menu::new("Help").items([MenuItem::action("Keycap on GitHub", Help)]),
    ]);
}

pub(super) fn window_actions(view: Div) -> Div {
    view.on_action(|_: &About, window, cx| {
        drop(window.prompt(
            PromptLevel::Info,
            concat!("Keycap ", env!("CARGO_PKG_VERSION")),
            Some("A keyboard-first Keybase chat client for macOS and Linux."),
            &["OK"],
            cx,
        ));
    })
    .on_action(|_: &Minimize, window, _| window.minimize_window())
    .on_action(|_: &Zoom, window, _| window.zoom_window())
}

#[cfg(test)]
mod tests {
    use crate::{Inbox, Quit, init, preview};
    use gpui_kit::{
        AppContext, OwnedMenuItem, TestAppContext, base::Root, px, size, test::TestWindowExt,
    };
    use std::{cell::Cell, rc::Rc};

    #[gpui_kit::test]
    fn menus_route_to_the_focused_inbox(cx: &mut TestAppContext) {
        cx.update(init);
        let quit = Rc::new(Cell::new(false));
        let observed = quit.clone();
        cx.update(|cx| {
            cx.on_action(move |_: &Quit, _| observed.set(true));
        });
        let window = cx.open_window(size(px(940.), px(620.)), |window, cx| {
            let inbox = cx.new(|cx| Inbox::new(preview::conversations(), window, cx));
            Root::new(inbox, window, cx)
        });
        let run = |label: &str, cx: &mut TestAppContext| {
            cx.update_window(window.into(), |_, w, cx| {
                w.render_frame(cx);
                let action = cx
                    .get_menus()
                    .unwrap()
                    .into_iter()
                    .flat_map(|m| m.items)
                    .find_map(|item| match item {
                        OwnedMenuItem::Action { name, action, .. } if name == label => Some(action),
                        _ => None,
                    })
                    .unwrap();
                assert!(w.is_action_available(action.as_ref(), cx));
                w.dispatch_action(action, cx);
            })
            .unwrap();
        };
        run("Next Conversation", cx);
        cx.update_window(window.into(), |_, w, cx| {
            w.render_frame(cx);
            assert_eq!(w.find("thread").label(), Some("forge #builds"));
        })
        .unwrap();
        run("Settings…", cx);
        cx.update_window(window.into(), |_, w, cx| {
            w.render_frame(cx);
            assert!(w.find("Code blocks").visible());
        })
        .unwrap();
        run("Close Window", cx);
        assert!(quit.get());
    }
}
