use super::catalog::{CATALOG, CATEGORIES, COMMON, browse, glyph, results};
use super::picker::{CELL, COLUMNS, MAX_ROWS};
use crate::{
    backend::Backend,
    inbox::{Inbox, Status},
    init, preview,
};
use gpui_kit::{AppContext, TestAppContext, base::Root, px, size, test::TestWindowExt};

#[test]
fn service_catalog_maps_shortcodes_aliases_and_common_reactions() {
    assert!(CATALOG.len() > 1500);
    assert_eq!(glyph(":raised_hands:"), "🙌");
    assert_eq!(glyph(":man-running:"), glyph(":runner:"));
    assert_eq!(glyph(":custom:"), ":custom:");
    assert!(
        COMMON
            .iter()
            .all(|&code| CATALOG.iter().any(|e| e.code == code))
    );
    assert_eq!(results("Germany")[0].code, ":de:");
    assert_eq!(results("running")[0].code, ":runner:");
    assert_eq!(results("party popper")[0].code, ":tada:");
    assert_eq!(results(":thumbsup:")[0].code, ":+1:");
    assert_eq!(results("🚀")[0].code, ":rocket:");
}

#[test]
fn every_supported_reaction_is_in_one_category() {
    let mut expected = CATALOG
        .iter()
        .map(|e| e.code)
        .filter(|code| !code.starts_with(":skin-tone-"))
        .collect::<Vec<_>>();
    let mut actual = Vec::new();
    for &(group, _, _) in &CATEGORIES[1..] {
        let entries = browse(group, &[]);
        assert!(!entries.is_empty());
        actual.extend(entries.iter().map(|e| e.code));
    }
    actual.sort_unstable();
    expected.sort_unstable();
    assert_eq!(actual, expected);
}

#[test]
fn frequent_reactions_preserve_service_order_and_fill_one_grid() {
    let frequent = [
        ":man-running:",
        ":heart:",
        ":runner:",
        ":custom:",
        ":skin-tone-2:",
        ":wave:",
    ]
    .map(String::from);
    let choices = browse(None, &frequent);
    let codes = choices.iter().map(|e| e.code).collect::<Vec<_>>();
    assert_eq!(&codes[..4], &[":runner:", ":heart:", ":wave:", ":+1:"]);
    assert_eq!(codes.len(), COLUMNS * MAX_ROWS);
    assert_eq!(codes.iter().filter(|&&c| c == ":heart:").count(), 1);
}

#[test]
fn common_phrases_rank_ahead_of_partial_matches_without_changing_shortcodes() {
    for (query, expected) in [
        ("LOL", ":joy:"),
        ("lollipop", ":lollipop:"),
        ("thanks", ":pray:"),
        ("  thank   you ", ":pray:"),
        ("thx", ":pray:"),
        ("sounds_good", ":+1:"),
        ("lgtm", ":+1:"),
        ("ship it", ":rocket:"),
        ("ship", ":ship:"),
        ("mind blown", ":exploding_head:"),
        ("high five", ":raised_hands:"),
        ("love", ":heart:"),
        ("jo", ":joy:"),
        ("hands raised", ":raised_hands:"),
    ] {
        assert_eq!(results(query)[0].code, expected, "{query}");
    }
    assert_eq!(glyph(":lol:"), ":lol:");
    assert!(results("not-an-emoji").is_empty());
}

fn fixture(cx: &mut TestAppContext) -> (gpui_kit::WindowHandle<Root>, gpui_kit::Entity<Inbox>) {
    let mut entity = None;
    let window = cx.open_window(size(px(800.), px(520.)), |window, cx| {
        let view = cx.new(|cx| {
            let mut inbox = Inbox::new(preview::conversations(), window, cx);
            inbox.backend = Some(Backend("unused".into()));
            inbox.settings.mark_read = false;
            inbox.settings.enter_sends = true;
            inbox.status = Status::Ready {
                thread_offline: false,
            };
            inbox.selected = Some("api".into());
            let msg = &mut inbox.chats[0].messages[0];
            msg.id = 31;
            msg.body = "React to this message".into();
            msg.meta.text = true;
            inbox.username = Some("sam".into());
            msg.meta.reactions = vec![
                (":man-running:".into(), vec!["sam".into()]),
                (":runner:".into(), vec!["eli".into()]),
            ];
            inbox.history.reset(1);
            inbox
                .draft("api", window, cx)
                .input
                .update(cx, |i, cx| i.set_value("draft", window, cx));
            inbox
        });
        entity = Some(view.clone());
        Root::new(view, window, cx)
    });
    cx.update_window(window.into(), |_, w, _| w.activate_window())
        .unwrap();
    cx.run_until_parked();
    (window, entity.unwrap())
}

#[gpui_kit::test]
fn composer_picker_replaces_selection_and_restores_focus(cx: &mut TestAppContext) {
    cx.update(init);
    let (window, view) = fixture(cx);
    cx.update_window(window.into(), |_, w, cx| {
        w.render_frame(cx);
        w.click("composer", cx);
        view.read(cx).drafts["api"]
            .input
            .clone()
            .update(cx, |input, cx| {
                input.set_value("👋 hello!", w, cx);
                input.set_selected_range("👋 ".len().."👋 hello".len(), cx);
            });
        w.click("insert-emoji", cx);
        let picker = w.find("emoji-picker").bounds();
        assert_eq!(picker.left(), w.find("insert-emoji").bounds().left());
        assert!(picker.left() >= w.find("sidebar").bounds().right());
        assert!(picker.bottom() <= w.find("composer").bounds().top());
        assert!(w.try_find("reaction-highlight").is_none());
        w.input("thanks", cx);
    })
    .unwrap();
    cx.update_window(window.into(), |_, w, cx| {
        w.render_frame(cx);
        w.press("enter", cx);
    })
    .unwrap();
    cx.update_window(window.into(), |_, w, cx| {
        w.render_frame(cx);
        assert!(w.try_find("emoji-picker").is_none());
        let draft = &view.read(cx).drafts["api"];
        assert!(draft.sending.is_none());
        assert_eq!(draft.input.read(cx).value(), "👋 🙏!");
        assert_eq!(draft.label(), Some("Draft"));
        w.input(" again", cx);
        assert_eq!(
            view.read(cx).drafts["api"].input.read(cx).value(),
            "👋 🙏 again!"
        );
        w.click("insert-emoji", cx);
        w.click("insert-emoji", cx);
        assert!(w.try_find("emoji-picker").is_none());
    })
    .unwrap();
}

#[gpui_kit::test]
fn composer_completes_at_caret_without_sending(cx: &mut TestAppContext) {
    cx.update(init);
    for key in ["enter", "tab", "click"] {
        let (window, view) = fixture(cx);
        cx.update_window(window.into(), |_, w, cx| {
            w.render_frame(cx);
            w.click("composer", cx);
            view.read(cx).drafts["api"]
                .input
                .clone()
                .update(cx, |input, cx| {
                    input.set_value("🚀  end", w, cx);
                    let at = "🚀 ".len();
                    input.set_selected_range(at..at, cx);
                });
            w.input(":lol", cx);
        })
        .unwrap();
        cx.update_window(window.into(), |_, w, cx| {
            w.render_frame(cx);
            assert_eq!(w.find(("emoji-suggestion", 0usize)).label(), Some(":joy:"));
            assert!(
                w.find("emoji-suggestions").bounds().bottom() <= w.find("composer").bounds().top()
            );
            if key == "click" {
                w.click(("emoji-suggestion", 0usize), cx);
            } else {
                w.press(key, cx);
            }
        })
        .unwrap();
        cx.update_window(window.into(), |_, w, cx| {
            w.render_frame(cx);
            let draft = &view.read(cx).drafts["api"];
            assert!(draft.sending.is_none());
            assert_eq!(draft.input.read(cx).value(), "🚀 😂 end", "{key}");
            assert_eq!(draft.input.read(cx).cursor(), "🚀 😂".len());
            assert!(w.try_find("emoji-suggestions").is_none());
            w.press(
                if cfg!(target_os = "macos") {
                    "cmd-z"
                } else {
                    "ctrl-z"
                },
                cx,
            );
            assert_eq!(
                view.read(cx).drafts["api"].input.read(cx).value(),
                "🚀 :lol end"
            );
        })
        .unwrap();
    }
}

#[gpui_kit::test]
fn composer_completion_allows_navigation_and_literal_text(cx: &mut TestAppContext) {
    cx.update(init);
    let (window, view) = fixture(cx);
    cx.update_window(window.into(), |_, w, cx| {
        w.render_frame(cx);
        w.click("composer", cx);
        w.press(
            if cfg!(target_os = "macos") {
                "cmd-a"
            } else {
                "ctrl-a"
            },
            cx,
        );
        w.input(":hea", cx);
    })
    .unwrap();
    cx.update_window(window.into(), |_, w, cx| {
        w.render_frame(cx);
        w.press("down", cx);
        assert_eq!(w.find(("emoji-suggestion", 1usize)).selected(), Some(true));
        w.press("up", cx);
        assert_eq!(w.find(("emoji-suggestion", 0usize)).selected(), Some(true));
        w.press("escape", cx);
        assert!(w.try_find("emoji-suggestions").is_none());
        assert_eq!(view.read(cx).drafts["api"].input.read(cx).value(), ":hea");
        w.input("r", cx);
    })
    .unwrap();
    cx.update_window(window.into(), |_, w, cx| {
        w.render_frame(cx);
        assert!(w.find("emoji-suggestions").visible());
        w.press("left", cx);
    })
    .unwrap();
    cx.update_window(window.into(), |_, w, cx| {
        w.render_frame(cx);
        assert!(w.try_find("emoji-suggestions").is_none());
        assert!(view.read(cx).drafts["api"].sending.is_none());
    })
    .unwrap();
}

#[gpui_kit::test]
fn enter_completes_the_exact_mention_before_more_recent_prefixes(cx: &mut TestAppContext) {
    cx.update(init);
    let (window, view) = fixture(cx);
    cx.update_window(window.into(), |_, w, cx| {
        view.update(cx, |s, cx| {
            s.chats[0].participants.push(crate::chat::Participant {
                username: "alex".into(),
                full_name: None,
            });
            for (i, author) in [
                "alex1",
                "alex2",
                "alex3",
                "alex4",
                "alexander",
                "channel_bot",
            ]
            .iter()
            .enumerate()
            {
                s.chats[0].messages.push(crate::chat::Message {
                    id: 100 + i as u32,
                    author: author.to_string(),
                    ..Default::default()
                });
            }
            s.drafts.get_mut("api").unwrap().replace("", w, cx);
            cx.notify();
        });
        w.render_frame(cx);
        w.click("composer", cx);
        w.input("@Alex", cx);
    })
    .unwrap();
    cx.update_window(window.into(), |_, w, cx| {
        w.render_frame(cx);
        assert_eq!(w.find(("emoji-suggestion", 0usize)).label(), Some("@alex"));
        w.press("enter", cx);
    })
    .unwrap();
    cx.update_window(window.into(), |_, w, cx| {
        assert_eq!(view.read(cx).drafts["api"].input.read(cx).value(), "@alex ");
        w.input("@channel", cx);
    })
    .unwrap();
    cx.update_window(window.into(), |_, w, cx| {
        w.render_frame(cx);
        assert_eq!(
            w.find(("emoji-suggestion", 0usize)).label(),
            Some("@channel")
        );
    })
    .unwrap();
}

#[gpui_kit::test]
fn composer_completes_frequent_emoji_closed_shortcodes_mentions_and_channels(
    cx: &mut TestAppContext,
) {
    cx.update(init);
    let (window, view) = fixture(cx);
    cx.update_window(window.into(), |_, w, cx| {
        view.update(cx, |s, cx| {
            s.username = Some("you".into());
            s.frequent_reactions = vec![":rocket:".into()];
            s.chats[0].messages.push(crate::chat::Message {
                id: 90,
                author: "rachel".into(),
                body: "hi".into(),
                ..Default::default()
            });
            s.chats[0].messages.push(crate::chat::Message {
                id: 91,
                author: "maya (revoked device)".into(),
                body: "hi".into(),
                ..Default::default()
            });
            s.chats[0].messages.push(crate::chat::Message {
                id: 92,
                author: "Keybase".into(),
                body: "notice".into(),
                ..Default::default()
            });
            s.drafts.get_mut("api").unwrap().replace("", w, cx);
            cx.notify();
        });
        w.render_frame(cx);
        w.click("composer", cx);
        w.input(":ro", cx);
    })
    .unwrap();
    cx.update_window(window.into(), |_, w, cx| {
        w.render_frame(cx);
        assert_eq!(
            w.find(("emoji-suggestion", 0usize)).label(),
            Some(":rocket:")
        );
        w.press("escape", cx);
        view.update(cx, |s, cx| {
            s.drafts.get_mut("api").unwrap().replace("", w, cx);
        });
        w.input(":wave", cx);
    })
    .unwrap();
    cx.update_window(window.into(), |_, w, cx| {
        w.input(":", cx);
    })
    .unwrap();
    cx.update_window(window.into(), |_, w, cx| {
        assert_eq!(view.read(cx).drafts["api"].input.read(cx).value(), "👋");
        // Prefix match @channel beats substring author match rachel.
        w.input(" @ch", cx);
    })
    .unwrap();
    cx.update_window(window.into(), |_, w, cx| {
        w.render_frame(cx);
        assert_eq!(
            w.find(("emoji-suggestion", 0usize)).label(),
            Some("@channel")
        );
        view.update(cx, |s, cx| {
            s.drafts.get_mut("api").unwrap().replace("", w, cx);
        });
        // "Keybase" system notices must not appear in @mention suggestions.
        w.input("@keyb", cx);
    })
    .unwrap();
    cx.update_window(window.into(), |_, w, cx| {
        w.render_frame(cx);
        assert!(w.try_find("emoji-suggestions").is_none());
        view.update(cx, |s, cx| {
            s.drafts.get_mut("api").unwrap().replace("", w, cx);
        });
        w.input("@ma", cx);
    })
    .unwrap();
    cx.update_window(window.into(), |_, w, cx| {
        w.render_frame(cx);
        assert_eq!(w.find(("emoji-suggestion", 0usize)).label(), Some("@maya"));
        assert!(w.try_find(("emoji-suggestion", 1usize)).is_none());
        w.press("tab", cx);
    })
    .unwrap();
    cx.update_window(window.into(), |_, w, cx| {
        assert_eq!(view.read(cx).drafts["api"].input.read(cx).value(), "@maya ");
        w.input("#bu", cx);
    })
    .unwrap();
    cx.update_window(window.into(), |_, w, cx| {
        w.render_frame(cx);
        assert_eq!(
            w.find(("emoji-suggestion", 0usize)).label(),
            Some("#builds")
        );
        w.press("tab", cx);
    })
    .unwrap();
    cx.update_window(window.into(), |_, _, cx| {
        assert_eq!(
            view.read(cx).drafts["api"].input.read(cx).value(),
            "@maya #builds "
        );
    })
    .unwrap();
}

#[gpui_kit::test]
fn composer_suggestions_follow_typing_and_clear_on_blur(cx: &mut TestAppContext) {
    cx.update(init);
    let (window, view) = fixture(cx);
    cx.update_window(window.into(), |_, w, cx| {
        view.update(cx, |s, cx| {
            s.settings.enter_sends = false;
            s.drafts.get_mut("api").unwrap().replace("", w, cx);
            cx.notify();
        });
        w.render_frame(cx);
        w.click("composer", cx);
        w.input(":", cx);
    })
    .unwrap();
    for ch in ["t", "h", "u"] {
        cx.update_window(window.into(), |_, w, cx| {
            w.render_frame(cx);
            if ch != "u" {
                assert!(w.try_find("emoji-suggestions").is_none());
            }
            w.input(ch, cx);
        })
        .unwrap();
    }
    cx.update_window(window.into(), |_, w, cx| {
        w.render_frame(cx);
        assert_eq!(
            w.find(("emoji-suggestion", 0usize)).label(),
            Some(":thumbsup:")
        );
        w.press("down", cx);
        w.press("enter", cx);
        assert_eq!(view.read(cx).drafts["api"].input.read(cx).value(), "👎");
        w.input(" :wave", cx);
    })
    .unwrap();
    cx.update_window(window.into(), |_, w, cx| {
        w.render_frame(cx);
        assert!(w.find("emoji-suggestions").visible());
        w.press("shift-enter", cx);
    })
    .unwrap();
    cx.update_window(window.into(), |_, w, cx| {
        w.render_frame(cx);
        assert!(w.try_find("emoji-suggestions").is_none());
        assert_eq!(
            view.read(cx).drafts["api"].input.read(cx).value(),
            "👎 :wave\n"
        );
        w.input(":joy", cx);
    })
    .unwrap();
    cx.update_window(window.into(), |_, w, cx| {
        w.render_frame(cx);
        assert!(w.find("emoji-suggestions").visible());
        let search = view.read(cx).search.clone();
        search.update(cx, |state, cx| state.focus(w, cx));

        w.render_frame(cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(window.into(), |_, w, cx| {
        w.render_frame(cx);
        assert!(w.try_find("emoji-suggestions").is_none());
        assert!(view.read(cx).drafts["api"].sending.is_none());
    })
    .unwrap();
}

#[gpui_kit::test]
fn a_new_ranking_waits_for_the_next_picker(cx: &mut TestAppContext) {
    cx.update(init);
    let (window, view) = fixture(cx);
    cx.update_window(window.into(), |_, w, cx| {
        w.render_frame(cx);
        w.right_click("reaction-target", cx);
        assert_eq!(w.find(("emoji", 0usize)).label(), Some(":+1:"));
        view.update(cx, |s, cx| {
            s.frequent_reactions = vec![":wave:".into()];
            cx.notify();
        });
        w.render_frame(cx);
        assert_eq!(w.find(("emoji", 0usize)).label(), Some(":+1:"));
        w.press("escape", cx);
        w.right_click("reaction-target", cx);
        assert_eq!(w.find(("emoji", 0usize)).label(), Some(":wave:"));
    })
    .unwrap();
}

#[gpui_kit::test]
fn category_navigation_search_and_clear(cx: &mut TestAppContext) {
    cx.update(init);
    let (window, view) = fixture(cx);
    cx.update_window(window.into(), |_, w, cx| {
        w.render_frame(cx);
        w.right_click("reaction-target", cx);
        let initial = w.find("emoji-picker").bounds();
        w.press("shift-tab", cx);
        assert_eq!(w.find(("emoji-category", 9usize)).selected(), Some(true));
        w.press("tab", cx);
        assert_eq!(w.find(("emoji-category", 0usize)).selected(), Some(true));
        w.press("right", cx);
        w.click(("emoji-category", 1usize), cx);
        assert_eq!(w.find("emoji-picker").bounds(), initial);
        assert_eq!(w.find(("emoji", 0usize)).selected(), Some(true));
        assert_eq!(w.find(("emoji", 0usize)).label(), Some(":grinning:"));
        w.input("thanks", cx);
    })
    .unwrap();
    cx.update_window(window.into(), |_, w, cx| {
        w.render_frame(cx);
        assert_eq!(w.find(("emoji", 0usize)).label(), Some(":pray:"));
        assert!(w.try_find(("emoji-category", 1usize)).is_none());
        for _ in 0..6 {
            w.press("backspace", cx);
        }
    })
    .unwrap();
    cx.update_window(window.into(), |_, w, cx| {
        w.render_frame(cx);
        assert_eq!(w.find(("emoji-category", 1usize)).selected(), Some(true));
        assert_eq!(w.find(("emoji", 0usize)).label(), Some(":grinning:"));
        w.press("escape", cx);
        assert!(view.read(cx).drafts["api"].sending.is_none());
    })
    .unwrap();
}

#[gpui_kit::test]
fn keyboard_and_mouse_dispatch_and_restore_the_draft(cx: &mut TestAppContext) {
    cx.update(init);
    for keyboard in [true, false] {
        let (window, view) = fixture(cx);
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            window.hover("reaction-target", cx);
            window.click("message-actions", cx);
            window.click("more-reactions", cx);
            window.input("running", cx);
        })
        .unwrap();
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            assert_eq!(window.find(("emoji", 0usize)).label(), Some(":runner:"));
            if keyboard {
                window.press("enter", cx);
            } else {
                window.click(("emoji", 0usize), cx);
            }
        })
        .unwrap();
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            assert!(view.read(cx).picker.is_none());
            assert_eq!(
                view.read(cx).reactions.pending_for("api"),
                Some((31, ":man-running:"))
            );
            let draft = &view.read(cx).drafts["api"];
            assert!(draft.sending.is_none());
            assert!(draft.target.is_none());
            assert_eq!(draft.input.read(cx).value(), "draft");
            window.input("!", cx);
            assert!(
                view.read(cx).drafts["api"]
                    .input
                    .read(cx)
                    .value()
                    .contains('!')
            );
        })
        .unwrap();
    }
}

#[gpui_kit::test]
fn reaction_ownership_is_independent_of_hover(cx: &mut TestAppContext) {
    use gpui_kit::component::ActiveTheme;

    cx.update(init);
    let (window, view) = fixture(cx);
    cx.update_window(window.into(), |_, w, cx| {
        let message = ("message", 31usize);
        let mine = ("reaction", 0usize);
        let other = ("reaction", 1usize);
        let bounds = w.within(message).find(mine).bounds();
        let paint = |w: &gpui_kit::Window| {
            // GPUI paints the button fill and border separately.
            let quads = w.painted_quads();
            let mut button = quads
                .iter()
                .filter(|q| q.bounds == bounds.scale(w.scale_factor()));
            let fill = button.clone().find(|q| q.border_color.a == 0.).unwrap();
            let edge = button.find(|q| q.border_color.a > 0.).unwrap();
            (edge.border_color, fill.background)
        };
        let idle = paint(w);
        assert_eq!(idle.0, cx.theme().primary);
        w.within(message).hover(mine, cx);
        assert_ne!(paint(w).1, idle.1);
        assert_eq!(paint(w).0, idle.0);
        w.within(message).hover(other, cx);
        assert_eq!(paint(w), idle);
        assert_eq!(w.within(message).find(mine).checked(), Some(true));
        assert_eq!(w.within(message).find(other).checked(), Some(false));
        view.update(cx, |s, cx| {
            s.inbox_offline = true;
            cx.notify();
        });
        w.render_frame(cx);
        assert_eq!(paint(w).0, cx.theme().primary.opacity(0.5));
        assert_eq!(w.within(message).find(mine).checked(), Some(true));
        view.update(cx, |s, cx| {
            s.inbox_offline = false;
            s.chats[0].messages[0].meta.reactions[0].1 = vec!["eli".into()];
            cx.notify();
        });
        w.render_frame(cx);
        let chip = w.within(message).find(mine);
        assert_eq!(chip.checked(), Some(false));
        assert_eq!(chip.bounds(), bounds);
        assert_eq!(paint(w).1, idle.1);
        assert_ne!(paint(w).0, idle.0);
    })
    .unwrap();
}

#[gpui_kit::test]
fn reactions_stay_closer_to_their_message_than_the_next_line(cx: &mut TestAppContext) {
    cx.update(init);
    let (window, view) = fixture(cx);
    cx.update_window(window.into(), |_, window, cx| {
        view.update(cx, |s, _| {
            let messages = &mut s.chats[0].messages;
            messages[0].meta.quote = Some("Earlier message".into());
            messages[1].id = 32;
            messages[1].author = messages[0].author.clone();
            messages[1].body = "Another thought".into();
            s.history.reset(2);
        });
        for compact in [false, true] {
            view.update(cx, |s, cx| {
                s.settings.compact = compact;
                cx.notify();
            });
            window.render_frame(cx);
            let first = ("message", 31usize);
            let quote = window.within(first).find("message-quote").bounds();
            let body = window.within(first).find("reaction-target").bounds();
            let chip = window.within(first).find(("reaction", 0usize)).bounds();
            let next = window
                .within(("message", 32usize))
                .find("reaction-target")
                .bounds();
            assert!(quote.bottom() <= body.top());
            assert_eq!(chip.left(), body.left());
            assert!(chip.top() >= body.bottom());
            assert!(chip.top() - body.bottom() < next.top() - chip.bottom());
        }
        window
            .within(("message", 31usize))
            .click(("reaction", 0usize), cx);
        assert_eq!(
            view.read(cx).reactions.pending_for("api"),
            Some((31, ":man-running:"))
        );
        assert!(view.read(cx).drafts["api"].sending.is_none());
    })
    .unwrap();
}

#[gpui_kit::test]
fn scrolling_a_right_clicked_message_away_dismisses_the_picker(cx: &mut TestAppContext) {
    cx.update(init);
    let (window, view) = fixture(cx);
    cx.update_window(window.into(), |_, w, cx| {
        view.update(cx, |s, cx| {
            s.chats[0].messages[0].body = "Earlier text\n".repeat(50);
            s.history.reset(5);
            cx.notify();
        });
        w.render_frame(cx);
        w.within(("message", 4usize)).hover("reaction-target", cx);
        w.within(("message", 4usize)).click("message-actions", cx);
        w.within(("message", 5usize))
            .right_click("reaction-target", cx);
        assert!(w.find("emoji-picker").visible());
        view.read(cx).history.scroll_to(Default::default());
        w.render_frame(cx);
        assert!(w.try_find("emoji-picker").is_none());
    })
    .unwrap();
    cx.run_until_parked();
    cx.update(|cx| assert!(view.read(cx).picker.is_none()));
}

#[gpui_kit::test]
fn picker_tracks_the_message_above_and_below_without_covering_it(cx: &mut TestAppContext) {
    cx.update(init);
    let (window, view) = fixture(cx);
    cx.update_window(window.into(), |_, w, cx| {
        view.update(cx, |s, cx| {
            let messages = &mut s.chats[0].messages;
            for (i, msg) in messages.iter_mut().enumerate() {
                msg.id = i as u32 + 1;
                msg.body = "Test message".into();
            }
            s.history.reset(messages.len());
            cx.notify();
        });
        w.render_frame(cx);
        for id in [1usize, 3, 5] {
            let row = ("message", id);
            let text = w.within(row).find("reaction-target").bounds();
            w.within(row).right_click("reaction-target", cx);
            w.click(("emoji-category", 1usize), cx);
            let target = w.within(row).find("reaction-highlight").bounds();
            let picker = w.find("emoji-picker").bounds();
            assert!(target.contains(&text.center()));
            assert_eq!(picker.left(), text.left());
            assert!(picker.top() >= px(8.) && picker.bottom() <= w.viewport_size().height - px(8.));
            if target.center().y < w.viewport_size().height / 2. {
                assert!(picker.top() > target.bottom(), "{picker:?} {target:?}");
            } else {
                assert!(picker.bottom() < target.top(), "{picker:?} {target:?}");
            }
            for _ in 0..MAX_ROWS {
                w.press("down", cx);
            }
            let current = w.find(("emoji", COLUMNS * MAX_ROWS));
            assert!(current.visible() && current.selected() == Some(true));
            w.press("escape", cx);
            assert!(w.try_find("reaction-highlight").is_none());
        }
    })
    .unwrap();
}

#[gpui_kit::test]
fn more_keeps_a_visible_target_clear_at_minimum_height(cx: &mut TestAppContext) {
    cx.update(init);
    let (window, view) = fixture(cx);
    cx.simulate_window_resize(window.into(), size(px(800.), px(440.)));
    cx.update_window(window.into(), |_, w, cx| {
        view.update(cx, |s, cx| {
            let messages = &mut s.chats[0].messages;
            messages[1].id = 32;
            messages[1].author = "eli".into();
            messages[1].body = "Next".into();
            s.history.reset(2);
            cx.notify();
        });
        w.render_frame(cx);
        w.within(("message", 31usize)).hover("reaction-target", cx);
        w.within(("message", 31usize)).click("message-actions", cx);
        w.click("more-reactions", cx);
        let msg = w.find("reaction-highlight").bounds();
        let picker = w.find("emoji-picker").bounds();
        assert!(
            picker.bottom() < msg.top() || picker.top() > msg.bottom(),
            "{msg:?} {picker:?}"
        );
        let first = w.find(("emoji", 0usize)).bounds();
        assert!(picker.contains(&first.center()));
        assert!(
            picker.bottom() <= w.viewport_size().height - px(7.),
            "{picker:?}"
        );
        let search = w.find("emoji-search").bounds();
        w.input("thanks", cx);
        w.render_frame(cx);
        assert_eq!(w.find("emoji-search").bounds(), search);
    })
    .unwrap();
}

#[gpui_kit::test]
fn picker_shrinks_for_one_result_and_expands_on_clear(cx: &mut TestAppContext) {
    cx.update(init);
    let (window, _) = fixture(cx);
    let (initial, search) = cx
        .update_window(window.into(), |_, w, cx| {
            w.render_frame(cx);
            w.right_click("reaction-target", cx);
            let bounds = w.find("emoji-picker").bounds();
            let search = w.find("emoji-search").bounds();
            w.input("raised hands", cx);
            (bounds, search)
        })
        .unwrap();
    cx.update_window(window.into(), |_, w, cx| {
        w.render_frame(cx);
        let single = w.find("emoji-picker").bounds();
        assert_eq!(w.find("emoji-search").bounds(), search);
        assert!(initial.size.height - single.size.height >= px(CELL * (MAX_ROWS - 1) as f32));
        assert_eq!(single.size.width, initial.size.width);
        assert!(w.find(("emoji", 0usize)).visible());
        assert!(w.try_find(("emoji", 1usize)).is_none());
        w.input("zzz", cx);
    })
    .unwrap();
    cx.update_window(window.into(), |_, w, cx| {
        w.render_frame(cx);
        assert!(w.try_find(("emoji", 0usize)).is_none());
        assert!(w.find("emoji-picker").bounds().size.height < initial.size.height);
        w.press(
            if cfg!(target_os = "macos") {
                "cmd-a"
            } else {
                "ctrl-a"
            },
            cx,
        );
        w.press("backspace", cx);
    })
    .unwrap();
    cx.update_window(window.into(), |_, w, cx| {
        w.render_frame(cx);
        assert_eq!(w.find("emoji-picker").bounds(), initial);
    })
    .unwrap();
}

#[gpui_kit::test]
fn code_blocks_have_balanced_spacing(cx: &mut TestAppContext) {
    cx.update(init);
    let (window, view) = fixture(cx);
    cx.update_window(window.into(), |_, w, cx| {
        for (compact, font_size) in [(false, 14), (true, 12), (false, 22)] {
            for standalone in [true, false] {
                view.update(cx, |s, cx| {
                    s.settings.compact = compact;
                    s.settings.font_size = font_size;
                    s.chats[0].messages[0].body = if standalone {
                        "```\n  echo hello\n```"
                    } else {
                        "Before\n```sh\n  echo hello\n```\nAfter"
                    }
                    .into();
                    s.history.remeasure();
                    cx.notify();
                });
                w.render_frame(cx);
                let row = w.within(("message", 31usize));
                let block = row.find("code-block").bounds();
                let (top, bottom) = if standalone {
                    let body = row.find("reaction-target").bounds();
                    (body.top(), body.bottom())
                } else {
                    (
                        row.find(("part", 0usize)).bounds().bottom(),
                        row.find(("part", 2usize)).bounds().top(),
                    )
                };
                let gap = px(if standalone { 4. } else { 8. });
                assert_eq!(block.top() - top, gap);
                assert_eq!(bottom - block.bottom(), gap);
            }
        }
    })
    .unwrap();
}

#[gpui_kit::test]
fn action_strip_aligns_with_text_below_the_timestamp(cx: &mut TestAppContext) {
    cx.update(init);
    let (window, view) = fixture(cx);
    for (width, compact, font_size) in [
        (940., false, 14),
        (720., false, 14),
        (940., true, 12),
        (720., true, 22),
    ] {
        cx.simulate_window_resize(window.into(), size(px(width), px(520.)));
        cx.update_window(window.into(), |_, w, cx| {
            view.update(cx, |s, cx| {
                s.settings.compact = compact;
                s.settings.font_size = font_size;
                s.settings.sidebar_width_rem = 17.;
                s.chats[0].messages[0].body = "Short message".into();
                s.history.remeasure();
                cx.notify();
            });
            w.hover("composer", cx);
            let time = w.find("message-time").bounds();
            let text = w.find("reaction-target").bounds();
            assert!(!w.find("message-strip").visible());
            w.hover("reaction-target", cx);
            assert_eq!(time, w.find("message-time").bounds());
            assert_eq!(text, w.find("reaction-target").bounds());
            let strip = w.find("message-strip").bounds();
            let reply = w.find("message-reply").bounds();
            let react = w.find("message-react").bounds();
            let more = w.find("message-actions").bounds();
            assert_eq!(strip.right(), time.right());
            assert!(strip.top() >= time.bottom());
            assert!(strip.left() > text.right());
            let part = w.find(("part", 0usize)).bounds();
            assert!((strip.center().y - part.center().y).abs() <= px(1.));
            assert!(part.size.height >= px(f32::from(font_size)));
            let expected = part.size.height.max(px(if compact { 24. } else { 26. }));
            assert!((strip.size.height - expected).abs() <= px(1.));
            assert!(reply.right() < react.left() && react.right() < more.left());
            assert!(more.right() <= strip.right());
            if width == 720. {
                assert!((reply.size.width - react.size.width).abs() <= px(1.));
            } else {
                assert!(reply.size.width > react.size.width * 2.);
            }
            view.update(cx, |s, cx| {
                s.chats[0].messages[0].body = "https://example.org".into();
                s.history.remeasure();
                cx.notify();
            });
            w.hover("reaction-target", cx);
            let link = w.find(("part", 0usize)).bounds();
            assert_eq!(link.size.height, part.size.height);
            assert!(
                (w.find("message-strip").bounds().center().y - link.center().y).abs() <= px(1.)
            );
            view.update(cx, |s, cx| {
                s.chats[0].messages[0].body =
                    "A longer message that wraps over several lines. ".repeat(4);
                s.history.remeasure();
                cx.notify();
            });
            w.hover("reaction-target", cx);
            let wrapped = w.find(("part", 0usize)).bounds();
            let strip = w.find("message-strip").bounds();
            assert!(wrapped.size.height > strip.size.height);
            let first_line = wrapped.top() + part.size.height / 2.;
            assert!((strip.center().y - first_line).abs() <= px(1.));
            assert!(strip.left() > wrapped.right());
        })
        .unwrap();
    }
}

#[gpui_kit::test]
fn hover_actions_target_individual_grouped_messages_without_moving_them(cx: &mut TestAppContext) {
    cx.update(init);
    let (window, view) = fixture(cx);
    cx.update_window(window.into(), |_, w, cx| {
        view.update(cx, |s, cx| {
            let messages = &mut s.chats[0].messages;
            messages[1].author = messages[0].author.clone();
            messages[1].id = 32;
            s.history.reset(2);
            cx.notify();
        });
        w.render_frame(cx);
        let first = ("message", 31usize);
        let second = ("message", 32usize);
        let before = w.find(second).bounds();
        w.within(first).hover("reaction-target", cx);
        assert!(w.within(first).find("message-reply").visible());
        assert!(!w.within(second).find("message-reply").visible());
        w.within(first).click("message-reply", cx);
        let draft = &view.read(cx).drafts["api"];
        assert!(draft.target.as_ref().unwrap().is_message(31));
        assert!(draft.composing_response());
        assert_eq!(draft.input.read(cx).value(), "draft");
        w.input("!", cx);
        let text = view.read(cx).drafts["api"].input.read(cx).value();
        assert!(text.contains('!'));
        let after_reply = w.find(second).bounds();
        w.within(second).hover("reaction-target", cx);
        assert!(!w.within(first).find("message-reply").visible());
        let grouped = w.within(second);
        let part = grouped.find(("part", 0usize)).bounds();
        let strip = grouped.find("message-strip").bounds();
        let time = grouped.find("message-time").bounds();
        assert_eq!(time.center().y, strip.center().y);
        assert!((strip.center().y - part.center().y).abs() <= px(1.));
        assert_eq!(w.find(second).bounds(), after_reply);
        assert_eq!(before.size, after_reply.size);
        w.within(second).click("message-reply", cx);
        assert!(
            view.read(cx).drafts["api"]
                .target
                .as_ref()
                .unwrap()
                .is_message(32)
        );
        w.within(first).hover("reaction-target", cx);
        w.within(first).click("message-react", cx);
        assert!(w.find("emoji-picker").visible());
        assert_eq!(
            view.read(cx).picker.as_ref().unwrap().origin.message(),
            Some(31)
        );
        w.press("escape", cx);
        assert!(
            view.read(cx).drafts["api"]
                .target
                .as_ref()
                .unwrap()
                .is_message(32)
        );
        w.press("escape", cx);
        let draft = &view.read(cx).drafts["api"];
        assert!(draft.target.is_none());
        assert_eq!(draft.input.read(cx).value(), text);
    })
    .unwrap();
}

#[gpui_kit::test]
fn right_click_opens_search_without_disturbing_a_draft(cx: &mut TestAppContext) {
    cx.update(init);
    let (window, view) = fixture(cx);
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        window.click("composer", cx);
        window.click("reaction-target", cx);
        assert!(window.try_find("emoji-picker").is_none());
        let on_text =
            gpui_kit::test::ClickOptions::new().with_offset(gpui_kit::point(px(15.), px(8.)));
        window.click_with_options("reaction-target", on_text.with_count(2), cx);
        assert!(window.try_find("emoji-picker").is_none());
        assert_eq!(
            gpui_kit::base::TextSelection::selected_text(window, cx),
            "React"
        );
        window.click_with_options(
            "reaction-target",
            on_text.with_button(gpui_kit::MouseButton::Right),
            cx,
        );
        assert!(window.find("emoji-picker").visible());
        #[cfg(target_os = "macos")]
        assert!(window.is_action_available(&crate::CloseWindow, cx));
        assert_eq!(
            view.read(cx).picker.as_ref().unwrap().origin.message(),
            Some(31)
        );
        window.press("right", cx);
        assert_eq!(window.find(("emoji", 1usize)).selected(), Some(true));
    })
    .unwrap();
    cx.update_window(window.into(), |_, window, cx| {
        window.input("raised hands", cx);
    })
    .unwrap();
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(
            window.find(("emoji", 0usize)).label(),
            Some(":raised_hands:")
        );
        window.press("escape", cx);
        assert!(window.try_find("emoji-picker").is_none());
        assert_eq!(view.read(cx).drafts["api"].input.read(cx).value(), "draft");
        window.input("!", cx);
        assert!(
            view.read(cx).drafts["api"]
                .input
                .read(cx)
                .value()
                .contains('!')
        );
        window.hover("reaction-target", cx);
        window.click("message-actions", cx);
        window.click("more-reactions", cx);
        assert!(window.find("emoji-picker").visible());
        window.click("search", cx);
        window.input("api", cx);
        assert_eq!(view.read(cx).search.read(cx).value(), "api");
        assert!(window.try_find("emoji-picker").is_none());
        window.click("more-reactions", cx);
        view.update(cx, |s, _| s.chats[0].messages[0].id = 32);
        window.click(("emoji", 0usize), cx);
        assert!(view.read(cx).picker.is_none());
        assert!(view.read(cx).drafts["api"].sending.is_none());
        assert!(view.read(cx).reactions.pending_for("api").is_none());
    })
    .unwrap();
}

#[gpui_kit::test]
fn reactions_work_without_disturbing_reply_and_preserve_errors_and_quit_guard(
    cx: &mut TestAppContext,
) {
    cx.update(init);
    let (window, view) = fixture(cx);
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        window.hover("reaction-target", cx);
        window.click("message-actions", cx);
        window.click("reply", cx);
        assert!(view.read(cx).drafts["api"].composing_response());
        // Reaction chips stay enabled while composing a reply and do not occupy draft.sending.
        window
            .within(("message", 31usize))
            .click(("reaction", 0usize), cx);
        assert_eq!(
            view.read(cx).reactions.pending_for("api"),
            Some((31, ":man-running:"))
        );
        assert!(view.read(cx).drafts["api"].composing_response());
        assert!(view.read(cx).drafts["api"].sending.is_none());
        // Quitting while a reaction is in flight still prompts for confirmation.
        assert!(!view.update(cx, Inbox::can_close));
        assert!(view.read(cx).confirm_quit);
        // Clear the empty draft and switch chats before the synthetic reaction RPC fails.
        view.update(cx, |s, cx| {
            s.drafts.get_mut("api").unwrap().target = None;
            s.drafts.get_mut("api").unwrap().replace("", window, cx);
            s.select("builds".into(), window, cx);
        });
        assert!(!view.read(cx).drafts.contains_key("api"));
    })
    .unwrap();
    // Wait for the failed reaction against the synthetic "unused" socket to settle.
    for _ in 0..50 {
        cx.run_until_parked();
        if view.read_with(cx, |s, _| s.reactions.failed("api").is_some()) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    cx.update_window(window.into(), |_, window, cx| {
        assert!(view.read(cx).reactions.pending_for("api").is_none());
        assert!(view.read(cx).reactions.failed("api").is_some());
        // Returning to the chat shows the dismissible error banner and clears it on Dismiss.
        view.update(cx, |s, cx| s.select("api".into(), window, cx));
        window.render_frame(cx);
        assert!(window.try_find("dismiss-action-error").is_some());
        window.click("dismiss-action-error", cx);
        assert!(view.read(cx).reactions.failed("api").is_none());
    })
    .unwrap();
}

#[gpui_kit::test]
fn custom_picker_and_completion_keep_the_service_alias(cx: &mut TestAppContext) {
    cx.update(init);
    let (window, view) = fixture(cx);
    cx.update_window(window.into(), |_, w, cx| {
        view.update(cx, |s, _| {
            s.emojis.catalog_chat = Some("api".into());
            s.emojis.catalog = vec![crate::actions::CustomEmoji {
                alias: "partyblob#2".into(),
                source: crate::actions::EmojiSource::Stock("wave".into()),
            }];
        });
        w.render_frame(cx);
        w.click("composer", cx);
        w.press(
            if cfg!(target_os = "macos") {
                "cmd-a"
            } else {
                "ctrl-a"
            },
            cx,
        );
        w.input(":partyblob#2", cx);
    })
    .unwrap();
    cx.update_window(window.into(), |_, w, cx| {
        w.render_frame(cx);
        assert_eq!(
            w.find(("emoji-suggestion", 0usize)).label(),
            Some(":partyblob#2:")
        );
        w.press("tab", cx);
        assert_eq!(
            view.read(cx).drafts["api"].input.read(cx).value(),
            ":partyblob#2:"
        );
        w.click("insert-emoji", cx);
        w.click(("emoji-category", CATEGORIES.len()), cx);
        assert_eq!(w.find(("emoji", 0usize)).label(), Some(":partyblob#2:"));
        w.click(("emoji", 0usize), cx);
        assert_eq!(
            view.read(cx).drafts["api"].input.read(cx).value(),
            ":partyblob#2::partyblob#2:"
        );
        w.right_click("reaction-target", cx);
        w.input("partyblob", cx);
    })
    .unwrap();
    cx.update_window(window.into(), |_, w, cx| {
        w.render_frame(cx);
        assert_eq!(w.find(("emoji", 0usize)).label(), Some(":partyblob#2:"));
        w.press("enter", cx);
    })
    .unwrap();
    cx.update_window(window.into(), |_, w, cx| {
        assert_eq!(
            view.read(cx).reactions.pending_for("api").unwrap().1,
            ":partyblob#2:"
        );
        view.update(cx, |s, cx| s.select("builds".into(), w, cx));
        assert!(view.read(cx).emojis.catalog.is_empty());
    })
    .unwrap();
}

#[gpui_kit::test]
fn late_team_emoji_respect_the_current_choice_and_escape(cx: &mut TestAppContext) {
    cx.update(init);
    for dismissed in [false, true] {
        let (window, view) = fixture(cx);
        cx.update_window(window.into(), |_, w, cx| {
            w.render_frame(cx);
            w.click("composer", cx);
            w.press(
                if cfg!(target_os = "macos") {
                    "cmd-a"
                } else {
                    "ctrl-a"
                },
                cx,
            );
            w.input(":wa", cx);
        })
        .unwrap();
        cx.update_window(window.into(), |_, w, cx| {
            w.render_frame(cx);
            let first = w
                .find(("emoji-suggestion", 0usize))
                .label()
                .unwrap()
                .to_owned();
            if dismissed {
                w.press("escape", cx);
            }
            view.update(cx, |s, cx| {
                s.emojis.catalog = vec![crate::actions::CustomEmoji {
                    alias: "wave#2".into(),
                    source: crate::actions::EmojiSource::Stock("wave".into()),
                }];
                s.refresh_completion(w, cx);
                cx.notify();
            });
            w.render_frame(cx);
            if dismissed {
                assert!(!view.read(cx).drafts["api"].has_completion());
            } else {
                assert_eq!(
                    w.find(("emoji-suggestion", 1usize)).label(),
                    Some(first.as_str())
                );
                w.press("tab", cx);
                assert!(
                    !view.read(cx).drafts["api"]
                        .input
                        .read(cx)
                        .value()
                        .contains("#2")
                );
            }
            w.right_click("reaction-target", cx);
            w.input(":wave:", cx);
        })
        .unwrap();
        cx.update_window(window.into(), |_, w, cx| {
            w.render_frame(cx);
            assert_eq!(w.find(("emoji", 0usize)).label(), Some(":wave:"));
        })
        .unwrap();
    }
}
