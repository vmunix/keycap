use super::{Backend, Hit, Inbox, Progress, Reason, Scan, Step};
use crate::{init, preview};
use gpui_kit::{AppContext, TestAppContext, base::Root, px, size, test::TestWindowExt};
use serde_json::json;

#[test]
fn upgrading_rescans_unread_reviews_once_and_keeps_user_choices() {
    let mut p: Progress = serde_json::from_value(json!({
        "read": 4, "through": 7, "target": 7, "quiet": false,
        "pending": {}, "dismissed": [6], "saved": {"3":{"reason":"Saved","time":50}}
    }))
    .unwrap();
    p.restore_cursor();
    assert_eq!(p.through, 4);
    p.finish(7, vec![(6, reply())]);
    assert!(p.pending.is_empty());
    assert!(p.saved.contains_key(&3));
    let mut restored: Progress = serde_json::from_value(serde_json::to_value(p).unwrap()).unwrap();
    restored.restore_cursor();
    assert_eq!(restored.through, 7);
}

#[test]
fn review_hits_require_a_bot_and_an_exact_account_match() {
    let mut msg = preview::conversations().remove(0).messages.remove(0);
    msg.body =
        "? app#4 review requested from Jo by kai: Cache\nhttps://github.com/team/app/pull/4".into();
    let bots = ["maya".into()].into();
    let hit = |msg: &crate::chat::Message, me: &str, bots: &std::collections::BTreeSet<String>| {
        Hit::from_message(msg, me, &[1], false, bots)
    };
    assert!(hit(&msg, "jo", &Default::default()).is_none());
    assert!(hit(&msg, "joe", &bots).is_none());
    let review = hit(&msg, "jo", &bots).unwrap();
    assert_eq!(review.reason, Reason::Review);
    let mut p = Progress::default();
    p.observe(0, 5, false);
    p.finish(5, vec![(5, review)]);
    p.observe(5, 5, false);
    assert!(p.pending.is_empty());
    msg.meta.bot = true;
    assert!(hit(&msg, "jo", &Default::default()).is_some());
    msg.body = msg.body.replace("/pull/4", "/pull/9");
    assert!(hit(&msg, "jo", &bots).is_none());
}

#[test]
fn identity_and_reason_are_explicit() {
    let mut msg = preview::conversations().remove(0).messages.remove(0);
    let bots = ["maya".into()].into();
    let reason = |m: &crate::chat::Message, quiet, extra| {
        Hit::from_message(m, "you", &[1], quiet, extra).map(|h| h.reason)
    };
    let none = Default::default();
    assert_eq!(reason(&msg, false, &none), None);
    assert_eq!(reason(&msg, true, &none), Some(Reason::Feed));
    assert_eq!(reason(&msg, true, &bots), None);
    // Revoked-device suffixes must still match the bot list and self checks.
    msg.author = "maya (revoked device)".into();
    assert_eq!(reason(&msg, true, &bots), None);
    let mut progress = Progress::default();
    progress.observe(0, 1, true);
    progress.finish(
        1,
        vec![(
            1,
            Hit::from_message(&msg, "you", &[1], true, &none).unwrap(),
        )],
    );
    assert!(progress.exclude_bots(&bots));
    assert!(progress.pending.is_empty());
    msg.author = "you (revoked device)".into();
    assert_eq!(reason(&msg, true, &none), None);
    msg.author = "maya".into();
    msg.meta.bot = true;
    assert_eq!(reason(&msg, true, &none), None);
    msg.meta.mentions.push(vec![1]);
    assert_eq!(reason(&msg, true, &bots), Some(Reason::Mention));
    msg.meta.reply_uid = Some(vec![1]);
    assert_eq!(reason(&msg, false, &none), Some(Reason::Reply));
    msg.author = "you".into();
    assert_eq!(reason(&msg, true, &none), None);
    msg.author = "maya".into();
    msg.meta.text = false;
    assert_eq!(reason(&msg, true, &none), None);
}

fn reply() -> Hit {
    Hit {
        reason: Reason::Reply,
        time: 50,
        summary: "private".into(),
        author: "private username".into(),
    }
}

#[test]
fn read_position_prunes_saved_activity_and_keeps_newer_hits_and_dismissals() {
    let mut p = Progress::default();
    p.observe(2, 6, false);
    p.finish(
        6,
        vec![(3, reply()), (4, reply()), (5, reply()), (6, reply())],
    );
    p.done(3);
    p.done(5);
    let mut saved = serde_json::to_value(&p).unwrap();
    assert!(!saved.to_string().contains("private"));
    // An existing installation has no saved read position.
    saved.as_object_mut().unwrap().remove("read");
    let mut p: Progress = serde_json::from_value(saved).unwrap();
    assert!(p.observe(4, 6, false));
    assert_eq!(p.pending.keys().copied().collect::<Vec<_>>(), [6]);
    assert_eq!(p.dismissed, [5].into());
    assert!(!p.observe(4, 6, false));
    // Marking unread rescans the gap, without undoing Done for unread items.
    assert!(p.observe(2, 6, false));
    assert_eq!(p.through, 2);
    p.finish(6, vec![(4, reply()), (5, reply())]);
    assert_eq!(p.pending.keys().copied().collect::<Vec<_>>(), [4, 6]);
    assert!(p.observe(6, 6, false));
    assert!(p.pending.is_empty() && p.dismissed.is_empty());
}

#[test]
fn reading_during_a_scan_discards_stale_pages_and_queues_only_unread_work() {
    let mut state = super::Attention {
        uid: vec![1],
        ..Default::default()
    };
    let mut chat = preview::conversations().remove(0);
    chat.read = 2;
    chat.latest = 6;
    let settings = crate::settings::Settings::default();
    state.observe([&chat], &settings);
    let id = state.queue.pop_front().unwrap();
    let mut scan = Scan::new(id.clone(), 2, 6, false);
    scan.hits.push((4, reply()));
    state.apply_page(id.clone(), scan, Step::More);
    chat.read = 4;
    state.observe([&chat], &settings);
    assert!(state.index[&id].walk.is_none());
    assert_eq!(state.index[&id].through, 4);
    assert_eq!(state.queue.pop_front(), Some(id.clone()));
    let mut scan = Scan::new(id.clone(), 4, 6, false);
    scan.hits.push((6, reply()));
    chat.read = 6;
    state.observe([&chat], &settings);
    state.apply_page(id.clone(), scan, Step::Complete(6));
    assert!(state.index[&id].pending.is_empty());
    assert!(state.queue.is_empty());
}

// Exercise both real RPC request frames and the history cursor. A control event
// and a hundred bot posts come after a person in a quiet channel.
#[derive(Clone, Copy)]
enum LastPage {
    Complete,
    Offline,
    Cancelled,
}
fn scan(last: LastPage) -> Option<Vec<(u32, Hit)>> {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("s");
    let listener = std::os::unix::net::UnixListener::bind(&path).unwrap();
    let server = std::thread::spawn(move || {
        for page in 0..2 {
            let (mut peer, _) = listener.accept().unwrap();
            let frame = crate::rpc::read_test_frame(&mut peer);
            #[derive(serde::Deserialize)]
            struct Args {
                query: serde_json::Value,
                pagination: Cursor,
            }
            #[derive(serde::Deserialize)]
            struct Cursor {
                next: Option<serde_bytes::ByteBuf>,
            }
            let (_, seq, method, [args]): (u8, u32, String, [Args; 1]) =
                rmp_serde::from_slice(&frame).unwrap();
            assert_eq!(method, "chat.1.local.getThreadLocal");
            assert_eq!(args.query["markAsRead"], false);
            assert_eq!(
                args.pagination.next.map(|n| n.into_vec()),
                (page == 1).then_some(vec![1])
            );
            let row = |id: u32, bot: u8| {
                json!({"state":1,"valid":{"clientHeader":{"sender":[2],"b":[bot]},"senderUsername":"sam",
                "serverHeader":{"messageID":id,"ctime":200},
                "messageBody":{"messageType":1,"text":{"body":"sample"}}}})
            };
            let rows = if page == 0 {
                (6..=105)
                    .rev()
                    .map(|id| row(id, 2))
                    .chain([json!({"state":3})])
                    .collect::<Vec<_>>()
            } else {
                vec![row(5, 3), row(4, 3)]
            };
            let thread = if page == 1 && matches!(last, LastPage::Cancelled) {
                json!({"messages":null})
            } else {
                json!({"pagination":{"next":[page+1]},"messages":rows})
            };
            let offline = page == 1 && matches!(last, LastPage::Offline);
            let data = rmp_serde::to_vec(&json!([1,seq,null,{"offline":offline,"thread":thread}]))
                .unwrap();
            crate::rpc::write_test_frame(&mut peer, &data);
        }
    });
    let mut scan = Scan::new("dead".into(), 4, 105, true);
    let backend = Backend(path.clone());
    let step = |walk: &mut Scan| {
        futures_lite::future::block_on(walk.step(&backend, "you", &[1], &Default::default()))
    };
    assert_eq!(step(&mut scan), Step::More);
    let result = matches!(step(&mut scan), Step::Complete(105)).then(|| {
        assert_eq!(scan.digest.counts(), "1 human post · 100 bot posts");
        scan.hits
    });
    drop(std::os::unix::net::UnixStream::connect(path));
    server.join().unwrap();
    result
}

#[test]
fn scans_past_bot_bursts_and_does_not_commit_partial_offline_pages() {
    let hits = scan(LastPage::Complete).unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].0, 5);
    assert_eq!(hits[0].1.reason, Reason::Feed);
    assert!(scan(LastPage::Offline).is_none());
    assert!(scan(LastPage::Cancelled).is_none());
}

#[gpui_kit::test]
fn view_and_done_are_independent(cx: &mut TestAppContext) {
    cx.update(init);
    let mut entity = None;
    let window = cx.open_window(size(px(940.), px(620.)), |window, cx| {
        let inbox = cx.new(|cx| {
            let mut s = Inbox::new(preview::conversations(), window, cx);
            s.chats[0].read = 2;
            s.chats[1].read = 0;
            s.preview_attention();
            s
        });
        entity = Some(inbox.clone());
        Root::new(inbox, window, cx)
    });
    let entity = entity.unwrap();
    cx.update_window(window.into(), |_, w, cx| {
        w.render_frame(cx);
        w.click("kb-needs-me", cx);
        assert!(
            w.find("open-api-5")
                .label()
                .unwrap()
                .contains("Reply to you")
        );
        assert_eq!(
            w.find("open-dm-1-1")
                .label()
                .unwrap()
                .matches("maya")
                .count(),
            1
        );
        assert!(w.find("open-api-5").bounds().size.height <= px(54.));
        entity.update(cx, |inbox, cx| {
            inbox.selected = Some("api".into());
            inbox.status = crate::inbox::Status::Ready {
                thread_offline: false,
            };
            inbox.timeline.cursor = Some(3);
            inbox.history.reset(inbox.chats[0].messages.len());
            let hit = inbox
                .attention
                .index
                .get_mut("api")
                .unwrap()
                .pending
                .get_mut(&5)
                .unwrap();
            assert_eq!(hit.author, "maya");
            hit.summary.clear();
            cx.notify();
        });
        w.render_frame(cx);
        let row = w.find("open-api-5");
        let label = row.label().unwrap();
        assert!(label.ends_with("Message #5"));
        assert!(!label.contains("maya"));
        w.click("open-api-5", cx);
        assert_eq!(entity.read(cx).find_hit, Some(5));
        assert!(entity.read(cx).timeline.cursor.is_none());
        assert_eq!(w.find("thread").label(), Some("forge #api"));
        w.click("kb-needs-me", cx);
        w.click("done-api-5", cx);
        assert!(w.try_find("open-api-5").is_none());
        assert!(w.find("open-dm-1-1").visible());
        assert_eq!(entity.read(cx).chats[0].read, 2);
        assert_eq!(w.find("open-dm-1-1").selected(), Some(true));
        assert!(w.try_find("D").is_some());
        w.press("d", cx);
        w.render_frame(cx);
        assert_eq!(entity.read(cx).chats[1].read, 0);
        assert!(w.try_find("D").is_none());
        assert!(w.try_find("open-dm-1-1").is_none());
    })
    .unwrap();
}

#[gpui_kit::test]
fn compact_rows_keep_done_separate_at_large_scale(cx: &mut TestAppContext) {
    cx.update(init);
    let window = cx.open_window(size(px(720.), px(440.)), |window, cx| {
        let inbox = cx.new(|cx| {
            let mut chats = preview::conversations();
            chats[0].name = "forge.longteam #build-results-and-deployment-notifications".into();
            chats[0].messages[4].body = "x".repeat(200);
            let mut s = Inbox::new(chats, window, cx);
            s.settings.compact = true;
            s.settings.quiet.insert("builds".into());
            s.preview_attention();
            s
        });
        Root::new(inbox, window, cx)
    });
    cx.update_window(window.into(), |_, w, cx| {
        gpui_kit::component::Theme::update(cx, |theme| theme.font_size = px(19.2));
        w.render_frame(cx);
        w.click("kb-needs-me", cx);
        let open = w.find("open-api-5").bounds();
        let save = w.find("save-api-5").bounds();
        let done = w.find("done-api-5").bounds();
        assert!(open.size.height <= px(56.));
        assert!(open.right() <= save.left() && done.right() <= px(720.));
        assert_eq!(save.right() + px(1.), done.left());
        assert_eq!(save.size, done.size);
        w.click("save-api-5", cx);
        assert_eq!(w.find("save-api-5").label(), Some("Remove from saved"));
        assert_eq!(w.find("done-api-5").bounds(), done);
        assert_eq!(w.find("open-builds-3").bounds().right(), open.right());
        assert!(
            w.find("open-builds-3")
                .label()
                .unwrap()
                .contains("Person in a quiet feed")
        );
        w.click("done-builds-3", cx);
        assert_eq!(w.find("open-api-5").selected(), Some(true));
        w.press("down", cx);
        w.click("done-dm-1-1", cx);
        assert_eq!(w.find("open-builds-1").selected(), Some(true));
        gpui_kit::component::Theme::update(cx, |theme| theme.font_size = px(16.));
    })
    .unwrap();
}

#[gpui_kit::test]
fn external_read_keeps_triage_near_the_selected_row(cx: &mut TestAppContext) {
    cx.update(init);
    let mut entity = None;
    let window = cx.open_window(size(px(940.), px(620.)), |window, cx| {
        let inbox = cx.new(|cx| {
            let mut s = Inbox::new(preview::conversations(), window, cx);
            s.settings.quiet.insert("builds".into());
            s.preview_attention();
            s
        });
        entity = Some(inbox.clone());
        Root::new(inbox, window, cx)
    });
    let entity = entity.unwrap();
    cx.update_window(window.into(), |_, w, cx| {
        w.render_frame(cx);
        w.click("kb-needs-me", cx);
        w.press("down", cx);
        w.render_frame(cx);
        assert_eq!(w.find("open-dm-1-1").selected(), Some(true));
        entity.update(cx, |s, cx| {
            s.attention
                .index
                .get_mut("dm-1")
                .unwrap()
                .observe(1, 1, false);
            cx.notify();
        });
        w.render_frame(cx);
        assert_eq!(w.find("open-builds-3").selected(), Some(true));
        w.press("escape", cx);
        w.click("kb-needs-me", cx);
        assert_eq!(w.find("open-builds-3").selected(), Some(true));
    })
    .unwrap();
}

#[gpui_kit::test]
fn slow_identity_uses_the_latest_read_position(cx: &mut TestAppContext) {
    cx.update(init);
    cx.open_window(size(px(800.), px(620.)), |window, cx| {
        let view = cx.new(|cx| {
            let mut s = Inbox::new(preview::conversations(), window, cx);
            s.backend = Some(Backend("unused".into()));
            s.chats[0].read = 2;
            s.scan_attention(cx);
            s.chats[0].read = 5;
            s.scan_attention(cx);
            s.username = Some("you".into());
            s.attention_account(vec![1], cx);
            assert!(!s.attention.index.contains_key("api"));
            assert!(s.attention.active.is_none());
            s
        });
        Root::new(view, window, cx)
    });
}

#[test]
fn large_backlogs_yield_and_stale_pages_cannot_overwrite_current_rules() {
    let mut state = super::Attention::default();
    state.index.insert(
        "feed".into(),
        Progress {
            target: 105,
            quiet: true,
            ..Default::default()
        },
    );
    state.queue.push_back("other".into());
    let scan = Scan::new("feed".into(), 0, 105, true);
    state.apply_page("feed".into(), scan, Step::More);
    assert_eq!(state.queue.pop_front().as_deref(), Some("other"));
    let p = state.index.get_mut("feed").unwrap();
    let walk = p.walk.take().unwrap();
    p.observe(0, 108, false);
    state.apply_page("feed".into(), walk, Step::Complete(105));
    assert_eq!(state.index["feed"].through, 0);
    assert_eq!(state.index["feed"].target, 108);
}

#[test]
fn extra_bot_names_hide_routine_posts_but_keep_explicit_requests() {
    let mut p = Progress::default();
    for (id, reason) in [(1, Reason::Mention), (2, Reason::Reply), (3, Reason::Feed)] {
        p.pending.insert(
            id,
            Hit {
                reason,
                time: 0,
                summary: "sample".into(),
                author: "buildbot".into(),
            },
        );
    }
    assert!(p.exclude_bots(&["buildbot".into()].into()));
    assert_eq!(p.pending.keys().copied().collect::<Vec<_>>(), [1, 2]);
}

#[test]
fn new_activity_while_a_walk_is_queued_gets_its_own_scan() {
    let mut state = super::Attention::default();
    state.index.insert(
        "busy".into(),
        Progress {
            target: 105,
            ..Default::default()
        },
    );
    let scan = Scan::new("busy".into(), 0, 105, false);
    state.apply_page("busy".into(), scan, Step::More);
    let p = state.index.get_mut("busy").unwrap();
    p.observe(0, 106, false);
    let scan = p.walk.take().unwrap();
    let id = state.queue.pop_front().unwrap();
    state.apply_page(id, scan, Step::Complete(105));
    assert_eq!(state.index["busy"].through, 105);
    assert_eq!(state.queue.pop_front().as_deref(), Some("busy"));
    let scan = Scan::new("busy".into(), 105, 106, false);
    state.apply_page("busy".into(), scan, Step::Complete(106));
    assert!(state.queue.is_empty());
}

#[test]
fn changing_bot_accounts_rescans_unread_feed_hits_after_restart() {
    let mut p = Progress {
        through: 12,
        target: 12,
        quiet: true,
        ..Default::default()
    };
    for (id, reason) in [(3, Reason::Feed), (10, Reason::Mention), (12, Reason::Feed)] {
        p.pending.insert(
            id,
            Hit {
                reason,
                time: 0,
                summary: "sample".into(),
                author: "reporter".into(),
            },
        );
    }
    let mut p: Progress = serde_json::from_slice(&serde_json::to_vec(&p).unwrap()).unwrap();
    p.observe(4, 12, true);
    p.reclassify(&["reporter".into()].into(), &Default::default());
    assert_eq!(p.pending.keys().copied().collect::<Vec<_>>(), [10]);
    assert_eq!((p.through, p.target), (4, 12));
}

#[gpui_kit::test]
fn unrelated_bot_changes_keep_unread_reviews_offline(cx: &mut TestAppContext) {
    cx.update(init);
    cx.open_window(size(px(940.), px(620.)), |window, cx| {
        let view = cx.new(|cx| {
            let mut inbox = Inbox::new(preview::conversations(), window, cx);
            inbox.inbox_offline = true;
            inbox.settings.bots = ["reporter".into()].into();
            let p = inbox.attention.index.entry("api".into()).or_default();
            p.observe(0, 4, false);
            for (id, author) in [(1, "reporter"), (2, "other"), (3, "")] {
                p.pending.insert(
                    id,
                    Hit {
                        reason: Reason::Review,
                        author: author.into(),
                        ..reply()
                    },
                );
            }
            p.through = 3;
            inbox.apply_bots(["reporter".into(), "added".into()].into(), cx);
            assert_eq!(inbox.attention.index["api"].pending.len(), 3);
            inbox.apply_bots(["added".into()].into(), cx);
            let p = &inbox.attention.index["api"];
            assert_eq!(p.pending.keys().copied().collect::<Vec<_>>(), [2]);
            assert_eq!((p.through, p.target), (0, 4));
            inbox
        });
        Root::new(view, window, cx)
    });
}

#[gpui_kit::test]
fn show_hit_under_failed_status_keeps_target_position(cx: &mut TestAppContext) {
    cx.update(init);
    let mut entity = None;
    let handle = cx.open_window(size(px(940.), px(620.)), |window, cx| {
        let view = cx.new(|cx| {
            let mut inbox = Inbox::new(preview::conversations(), window, cx);
            inbox.backend = Some(Backend("unused".into()));
            inbox.selected = Some("api".into());
            inbox.status = crate::inbox::Status::Failed("Offline");
            inbox
        });
        entity = Some(view.clone());
        Root::new(view, window, cx)
    });
    let view = entity.unwrap();
    cx.update_window(handle.into(), |_, window, cx| {
        view.update(cx, |inbox, cx| {
            inbox.show_hit("api".into(), 99, window, cx);
        });
        let inbox = view.read(cx);
        assert_eq!(inbox.timeline.positions["api"].message, 99);
        assert_eq!(inbox.timeline.highlight, Some(99));
        assert!(matches!(inbox.status, crate::inbox::Status::Loading));

        // Even when the hit is already in chat.messages, Status::Failed must reload and keep highlight.
        view.update(cx, |inbox, cx| {
            inbox.chats[0].messages = preview::conversations().remove(0).messages;
            inbox.status = crate::inbox::Status::Failed("Offline");
            inbox.show_hit("api".into(), 5, window, cx);
        });
        let inbox = view.read(cx);
        assert_eq!(inbox.timeline.positions["api"].message, 5);
        assert_eq!(inbox.timeline.highlight, Some(5));
        assert!(matches!(inbox.status, crate::inbox::Status::Loading));

        // Search inside Quiet feeds panel must not close the panel on Enter or switch threads on Ctrl+Tab.
        view.update(cx, |inbox, cx| {
            inbox.show_panel(crate::inbox::PanelKind::Feeds, window, cx);
        });
        window.render_frame(cx);
        window.input("builds", cx);
        window.press("enter", cx);
        window.press("ctrl-tab", cx);
        let inbox = view.read(cx);
        assert!(inbox.panel_is(crate::inbox::PanelKind::Feeds));
        assert_eq!(inbox.selected.as_deref(), Some("api"));
    })
    .unwrap();
}

#[gpui_kit::test]
fn keyboard_triage_steps_dismisses_and_views(cx: &mut TestAppContext) {
    cx.update(init);
    let mut entity = None;
    let handle = cx.open_window(size(px(940.), px(620.)), |window, cx| {
        let view = cx.new(|cx| {
            let mut inbox = Inbox::new(preview::conversations(), window, cx);
            inbox.attention_account(vec![1], cx);
            inbox.chats[0].read = 2;
            inbox
        });
        entity = Some(view.clone());
        Root::new(view, window, cx)
    });
    let view = entity.unwrap();
    cx.update_window(handle.into(), |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(view.read(cx).attention.count(&view.read(cx).chats), 0);
        window.press(
            if cfg!(target_os = "macos") {
                "cmd-shift-i"
            } else {
                "ctrl-shift-i"
            },
            cx,
        );
        assert!(view.read(cx).panel_is(crate::inbox::PanelKind::Attention));
        assert!(view.read(cx).attention.selected.is_none());
        view.update(cx, |inbox, cx| {
            inbox.preview_attention();
            cx.notify();
        });
        window.render_frame(cx);
        let first = view.read(cx).attention.selected.clone().unwrap();
        window.press("down", cx);
        let second = view.read(cx).attention.selected.clone().unwrap();
        assert_ne!(first, second);
        window.press("up", cx);
        assert_eq!(view.read(cx).attention.selected, Some(first.clone()));
        // A newer mention arriving at row 0 must not shift selection before pressing 'd'.
        view.update(cx, |inbox, cx| {
            inbox
                .attention
                .index
                .entry("builds".into())
                .or_default()
                .finish(
                    10,
                    vec![(
                        10,
                        Hit {
                            reason: Reason::Mention,
                            time: i64::MAX,
                            summary: "brand new".into(),
                            author: "eli".into(),
                        },
                    )],
                );
            cx.notify();
        });
        assert_eq!(view.read(cx).attention.count(&view.read(cx).chats), 3);
        // Focusing sidebar search lets 'd' type into search instead of dismissing Needs me.
        window.click("search", cx);
        window.input("d", cx);
        assert_eq!(view.read(cx).attention.count(&view.read(cx).chats), 3);
        view.update(cx, |inbox, cx| {
            inbox
                .search
                .update(cx, |input, cx| input.set_value("", window, cx));
            inbox.focus.focus(window, cx);
        });
        // 'd' dismisses the originally selected item, NOT the newly arrived top mention.
        window.press("d", cx);
        assert_eq!(view.read(cx).attention.count(&view.read(cx).chats), 2);
        assert!(
            view.read(cx).attention.index["builds"]
                .pending
                .contains_key(&10)
        );
        assert!(view.read(cx).panel_is(crate::inbox::PanelKind::Attention));
        // Enter opens the next selected item and closes Needs me.
        window.press("enter", cx);
        assert!(view.read(cx).panel.is_none());
        assert!(view.read(cx).find_hit.is_some());
    })
    .unwrap();
}

#[test]
fn muted_chats_are_skipped_by_attention_and_requeued_when_unmuted() {
    let mut chats = preview::conversations();
    chats.truncate(1);
    chats[0].read = 0;
    chats[0].latest = 10;
    let settings = crate::settings::Settings::default();
    let mut state = super::Attention {
        uid: vec![1],
        ..Default::default()
    };

    // Unmuted unread chat is queued for scanning.
    state.observe(&chats, &settings);
    assert_eq!(state.queue.front().map(String::as_str), Some("api"));
    state.failed.insert("api".into());
    state.index.entry("api".into()).or_default().pending.insert(
        5,
        Hit {
            reason: Reason::Mention,
            time: 100,
            summary: "ping".into(),
            author: "maya".into(),
        },
    );
    assert_eq!(state.count(&chats), 1);

    // Muting removes it from queue, failed, and count without discarding saved progress.
    chats[0].muted = true;
    state.observe(&chats, &settings);
    assert!(state.queue.is_empty());
    assert!(!state.failed.contains("api"));
    assert_eq!(state.count(&chats), 0);

    // Unmuting restores count and re-queues scanning for unread messages.
    chats[0].muted = false;
    state.observe(&chats, &settings);
    assert_eq!(state.queue.front().map(String::as_str), Some("api"));
    assert_eq!(state.count(&chats), 1);
}

#[gpui_kit::test]
fn offscreen_shortcuts_reveal_before_acting_and_clicks_restore_place(cx: &mut TestAppContext) {
    use gpui_kit::{ScrollDelta, point};
    cx.update(init);
    let mut entity = None;
    let window = cx.open_window(size(px(800.), px(440.)), |window, cx| {
        let view = cx.new(|cx| {
            let mut s = Inbox::new(preview::conversations(), window, cx);
            s.preview_attention();
            let progress = s.attention.index.entry("builds".into()).or_default();
            for key in 1..=25 {
                progress.pending.insert(
                    key,
                    Hit {
                        time: key.into(),
                        ..reply()
                    },
                );
            }
            s
        });
        entity = Some(view.clone());
        Root::new(view, window, cx)
    });
    let view = entity.unwrap();
    cx.update_window(window.into(), |_, w, cx| {
        w.render_frame(cx);
        w.click("kb-needs-me", cx);
        let top = w.find("open-api-5").bounds().top();
        w.scroll(
            "open-api-5",
            ScrollDelta::Pixels(point(px(0.), px(-46.))),
            cx,
        );
        w.render_frame(cx);
        assert!(w.find("open-api-5").bounds().center().y < top);
        w.press("d", cx);
        w.render_frame(cx);
        assert_eq!(w.find("open-api-5").bounds().top(), top);
        for key in ["d", "enter"] {
            assert_eq!(w.find("open-api-5").selected(), Some(true));
            w.scroll(
                "open-api-5",
                ScrollDelta::Pixels(point(px(0.), px(-2400.))),
                cx,
            );
            w.render_frame(cx);
            assert!(w.try_find("open-api-5").is_none());
            assert!(w.find("open-builds-1").visible());
            w.press(key, cx);
            w.render_frame(cx);
            assert_eq!(w.find("open-api-5").selected(), Some(true));
        }
        w.scroll(
            "open-api-5",
            ScrollDelta::Pixels(point(px(0.), px(-2400.))),
            cx,
        );
        w.render_frame(cx);
        w.click("open-builds-2", cx);
        assert_eq!(view.read(cx).find_hit, Some(2));
        w.click("kb-needs-me", cx);
        assert_eq!(w.find("open-builds-2").selected(), Some(true));
        w.press("d", cx);
        w.render_frame(cx);
        assert_eq!(w.find("open-builds-1").selected(), Some(true));
        w.click("open-builds-3", cx);
        view.update(cx, |s, cx| {
            // Reading this chat removes hits above our place too. Two older
            // hits in another chat remain, so keeping the row number skips one.
            s.attention.index.get_mut("builds").unwrap().pending.clear();
            let p = s.attention.index.entry("api".into()).or_default();
            p.pending.insert(3, Hit { time: 2, ..reply() });
            p.pending.insert(2, Hit { time: 1, ..reply() });
            cx.notify();
        });
        w.click("kb-needs-me", cx);
        assert_eq!(w.find("open-api-3").selected(), Some(true));
    })
    .unwrap();
}

#[test]
fn hover_text_keeps_more_than_one_line_without_persisting_bodies() {
    let mut msg = preview::conversations().remove(0).messages.remove(4);
    msg.body = format!("{}\nlast word", "é".repeat(150));
    let hit = Hit::from_message(&msg, "you", &[1], false, &Default::default()).unwrap();
    assert!(hit.summary.ends_with(" last word"));
    assert!(serde_json::to_value(&hit).unwrap().get("summary").is_none());
    assert!(crate::actions::attention_preview(&"é".repeat(1024)).ends_with('…'));
}

#[gpui_kit::test]
fn saved_survives_done_reads_and_back_without_persisting_text(cx: &mut TestAppContext) {
    cx.update(init);
    let mut entity = None;
    let handle = cx.open_window(size(px(740.), px(500.)), |w, cx| {
        let v = cx.new(|cx| {
            let mut s = Inbox::new(preview::conversations(), w, cx);
            s.preview_attention();
            s
        });
        entity = Some(v.clone());
        Root::new(v, w, cx)
    });
    let v = entity.unwrap();
    cx.update_window(handle.into(), |_, w, cx| {
        w.render_frame(cx);
        w.click("kb-needs-me", cx);
        assert!(w.find("attention-context-api-5").visible());
        w.press("j", cx);
        w.press("k", cx);
        w.press("s", cx);
        assert!(v.read(cx).attention.is_saved("api", 5));
        w.press("d", cx);
        v.update(cx, |s, cx| {
            let p = s.attention.index.get_mut("api").unwrap();
            p.observe(5, 5, false);
            assert!(p.pending.is_empty());
            let stored = serde_json::to_string(&p).unwrap();
            assert!(!stored.contains("maya") && !stored.contains("PR #421"));
            let restored: Progress = serde_json::from_str(&stored).unwrap();
            assert!(restored.saved[&5].summary.is_empty());
            s.chats[0].muted = true;
            cx.notify();
        });
        w.press("v", cx);
        w.render_frame(cx);
        assert!(w.find("open-api-5").visible());
        assert_eq!(w.find("kb-needs-me").label(), Some("SAVED (1)"));
        assert!(w.try_find("done-api-5").is_none());
        w.press("enter", cx);
        assert_eq!(v.read(cx).find_hit, Some(5));
        w.press(
            if cfg!(target_os = "macos") {
                "cmd-["
            } else {
                "alt-left"
            },
            cx,
        );
        w.render_frame(cx);
        assert!(v.read(cx).attention.viewing_saved);
        w.click("save-api-5", cx);
        assert!(!v.read(cx).attention.is_saved("api", 5));
        w.click("switch-attention", cx);
        assert!(!v.read(cx).attention.viewing_saved);
        v.update(cx, |s, cx| {
            s.show_attention(true, w, cx);
            s.attention_account(vec![9], cx);
            assert!(s.attention.viewing_saved);
            assert!(s.attention.index.is_empty());
        });
    })
    .unwrap();
}
