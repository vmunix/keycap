use super::{Backend, Hit, Inbox, Progress, Reason, Scan};
use crate::{init, preview};
use gpui_kit::{AppContext, TestAppContext, base::Root, px, size, test::TestWindowExt};
use serde_json::json;
use std::io::{Read, Write};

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

#[test]
fn read_receipts_and_restart_preserve_work_without_persisting_text() {
    let mut p = Progress::default();
    let mut chat = preview::conversations().remove(0);
    chat.read = 2;
    chat.latest = 5;
    p.observe(chat.read, chat.latest, true);
    chat.latest = 105;
    chat.read = 105;
    p.observe(chat.read, chat.latest, true);
    assert_eq!((p.through, p.target), (2, 105));
    let hit = || Hit {
        reason: Reason::Reply,
        time: 50,
        summary: "private".into(),
    };
    p.finish(5, vec![(4, hit())]);
    p.observe(chat.read, chat.latest, true);
    assert_eq!(p.through, 5);
    let saved = serde_json::to_string(&p).unwrap();
    assert!(!saved.contains("private"));
    let mut restored: Progress = serde_json::from_str(&saved).unwrap();
    assert_eq!(restored.pending[&4].reason, Reason::Reply);
    restored.done(4);
    restored.finish(105, vec![(4, hit())]);
    assert!(restored.pending.is_empty());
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
            let n: usize = rmp_serde::from_read(&mut peer).unwrap();
            let mut frame = vec![0; n];
            peer.read_exact(&mut frame).unwrap();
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
            peer.write_all(&rmp_serde::to_vec(&data.len()).unwrap())
                .unwrap();
            peer.write_all(&data).unwrap();
        }
    });
    let scan = Scan {
        id: "dead".into(),
        uid: vec![1],
        me: "you".into(),
        bots: Default::default(),
        start: 4,
        end: 105,
        quiet: true,
    };
    let result = futures_lite::future::block_on(scan.run(Backend(path.clone())));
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
            s.preview_attention();
            s
        });
        entity = Some(inbox.clone());
        Root::new(inbox, window, cx)
    });
    let entity = entity.unwrap();
    cx.update_window(window.into(), |_, w, cx| {
        w.render_frame(cx);
        w.click("needs-me", cx);
        w.click("open-api-5", cx);
        assert_eq!(entity.read(cx).find_hit, Some(5));
        assert_eq!(w.find("thread").label(), Some("forge #api"));
        w.click("needs-me", cx);
        w.click("done-api-5", cx);
        assert!(w.try_find("open-api-5").is_none());
        assert!(w.find("open-dm-1-1").visible());
        assert_eq!(entity.read(cx).chats[0].read, 100);
    })
    .unwrap();
}

#[gpui_kit::test]
fn slow_identity_keeps_initial_unread_position(cx: &mut TestAppContext) {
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
            assert_eq!(s.attention.index["api"].through, 2);
            assert!(s.attention.active.is_some());
            s
        });
        Root::new(view, window, cx)
    });
}
