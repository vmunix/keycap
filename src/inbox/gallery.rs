//! Keep each attachment's own Keybase ID for search, reads and message actions.
//! A gallery is a presentation range. Only its first row takes vertical space.
use super::{media::Intent, *};
use crate::{
    chat::{MAX_UPLOADS, Message},
    media::{Card, Item, State},
};
use gpui_kit::component::tooltip::Tooltip;
use std::ops::Range;

#[derive(Default)]
pub(super) struct Galleries(HashMap<usize, Range<usize>>);

impl Galleries {
    pub fn row(&self, i: usize) -> usize {
        self.0.get(&i).map_or(i, |group| group.start)
    }
    pub fn range(&self, i: usize) -> Range<usize> {
        self.0.get(&i).cloned().unwrap_or(i..i + 1)
    }

    // A prepend can change the grouping of a whole sequence of photos,
    // including rows that were previously measured at zero height.
    pub fn seam_end(messages: &[Message], first: usize) -> usize {
        let mut end = first + 1;
        while end < messages.len() && together(&messages[end - 1], &messages[end]) {
            end += 1;
        }
        end
    }

    pub fn layout(&mut self, messages: &[Message]) {
        self.0.clear();
        let mut i = 0;
        while i < messages.len() {
            let mut end = i + 1;
            while end < messages.len()
                && end - i < MAX_UPLOADS
                && together(&messages[end - 1], &messages[end])
            {
                end += 1;
            }
            if end > i + 1 {
                for tile in i..end {
                    self.0.insert(tile, i..end);
                }
            }
            i = end;
        }
    }
}

fn together(a: &Message, b: &Message) -> bool {
    let (Some(first), Some(next)) = (&a.attachment, &b.attachment) else {
        return false;
    };
    if a.author != b.author
        || a.day != b.day
        || !first.gallery_image()
        || !next.gallery_image()
        || !next.title().is_empty()
        || b.meta.quote.is_some()
    {
        return false;
    }
    match (first.group, next.group) {
        (Some(x), Some(y)) => x.batch == y.batch && x.count == y.count && x.index + 1 == y.index,
        // Stock Keybase sends photos separately, without a batch tag.
        (None, None) => (0..=60_000).contains(&b.timestamp.saturating_sub(a.timestamp)),
        _ => false,
    }
}

impl Inbox {
    pub(super) fn gallery(
        &self,
        chat: &Conversation,
        group: &[Message],
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let mut grid = div()
            .flex()
            .flex_col()
            .gap_1()
            .mt_1()
            .max_w(px(640.))
            .w_full();
        let first = &group[0];
        if first
            .attachment
            .as_ref()
            .is_some_and(|file| !file.title().is_empty())
        {
            grid = grid.child(self.message_content(first, cx));
        }
        let split = if group.len() > 3 { 2 } else { group.len() };
        for row in [&group[..split], &group[split..]] {
            if row.is_empty() {
                continue;
            }
            let height = if row.len() == 3 { 132. } else { 168. };
            grid = grid.child(
                div()
                    .flex()
                    .gap_1()
                    .w_full()
                    .children(row.iter().map(|msg| self.tile(chat, msg, px(height), cx))),
            );
        }
        grid
    }

    fn tile(
        &self,
        chat: &Conversation,
        msg: &Message,
        height: Pixels,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let item = Item::for_message(msg, "")
            .pop()
            .expect("supported gallery image");
        let state = self.media.state(&item);
        let tile = div()
            .id(("tile", msg.id as usize))
            .test_support()
            .relative()
            .flex_1()
            .min_w_0()
            .when(msg.can_react() && self.has_composer(), |tile| {
                let chat = chat.id.clone();
                let target = msg.id;
                tile.on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |s, e: &MouseDownEvent, window, cx| {
                        cx.stop_propagation();
                        s.pick_emoji(
                            &chat,
                            super::reactions::Origin::Message(target, e.position),
                            window,
                            cx,
                        );
                    }),
                )
            })
            .when(self.find_hit == Some(msg.id), |el| {
                el.border_2().border_color(cx.theme().primary).rounded_md()
            });
        let mut frame = div()
            .relative()
            .flex()
            .items_center()
            .justify_center()
            .h(height)
            .rounded_md()
            .overflow_hidden()
            .bg(cx.theme().muted);
        let trigger = |label: &'static str, intent| {
            let id = chat.id.clone();
            let key = item.clone();
            Button::new(label).xsmall().label(label).on_click(
                cx.listener(move |s, _, _, cx| s.dispatch_media(&id, key.clone(), intent, cx)),
            )
        };
        match state {
            Some(State::Ready(Card::Picture(image))) => {
                let id = chat.id.clone();
                let key = item.clone();
                let hint = format!(
                    "{} · Double-click to enlarge",
                    msg.attachment.as_ref().unwrap().filename()
                );
                frame = frame.child(
                    img(image.clone())
                        .id("image")
                        .object_fit(ObjectFit::Contain)
                        .test_support()
                        .cursor_pointer()
                        .size_full()
                        .tooltip(move |window, cx| Tooltip::new(hint.clone()).build(window, cx))
                        .on_click(cx.listener(move |s, event: &ClickEvent, w, cx| {
                            if event.click_count() == 2 {
                                s.open_image(&id, &key, w, cx);
                            }
                        })),
                );
                if item.motion() {
                    frame = frame.child(div().absolute().bottom_1().left_1().child(
                        if image.frame_count() > 1 {
                            trigger("Stop", Intent::Stop)
                        } else {
                            trigger("Play", Intent::Once)
                        },
                    ));
                }
            }
            Some(State::Loading { .. }) => {
                frame = frame
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child("Loading…")
            }
            None if item.auto(&self.settings) => {
                let this = cx.weak_entity();
                let id = chat.id.clone();
                let key = item.clone();
                frame = frame.child(
                    canvas(
                        |_, _, _| (),
                        move |bounds, _, window, cx| {
                            if bounds.intersects(&window.content_mask().bounds) {
                                window.defer(cx, move |_, cx| {
                                    let _ = this.update(cx, |s, cx| {
                                        s.dispatch_media(&id, key, Intent::Auto, cx)
                                    });
                                });
                            }
                        },
                    )
                    .size_full(),
                );
            }
            other => {
                let label = if matches!(other, Some(State::Failed(_))) {
                    "Retry"
                } else {
                    "Load image"
                };
                frame =
                    frame.child(trigger(label, Intent::Once).when_some(
                        other,
                        |b, state| match state {
                            State::Failed(error) => b.tooltip(*error),
                            _ => b,
                        },
                    ));
            }
        }
        frame = frame.child(
            div()
                .absolute()
                .top_1()
                .right_1()
                .bg(cx.theme().background)
                .rounded_md()
                .child(self.message_actions(chat, msg, cx)),
        );
        tile.children(self.reaction_highlight(chat, msg, cx))
            .child(frame)
            .children(self.message_footer(chat, msg, cx))
    }
}

#[cfg(test)]
mod tests {
    use super::{Galleries, Inbox, Message};
    use crate::{
        backend::Backend,
        chat::{Gallery, ThreadPage},
        init, preview,
    };
    use gpui_kit::{AppContext, TestAppContext, base::Root, px, size, test::TestWindowExt};
    use serde_json::json;

    fn image(id: u32, group: Option<Gallery>, title: &str) -> Message {
        let attachment: crate::media::Attachment = serde_json::from_value(json!({
            "object":{"mimeType":"image/png","filename":format!("{id}.png"),"title":title},
            "preview":{"mimeType":"image/png"},
            "metadata":group.map(Gallery::metadata)
        }))
        .unwrap();
        assert_eq!(attachment.group, group);
        Message {
            id,
            body: attachment.label(),
            author: "sam".into(),
            timestamp: i64::from(id) * 1000,
            meta: crate::actions::Meta {
                attachment: true,
                ..Default::default()
            },
            attachment: Some(attachment),
            ..Default::default()
        }
    }

    #[test]
    fn stock_photos_respect_sender_time_caption_and_batch_boundaries() {
        let mut rows: Vec<_> = (1..=10).map(|i| image(i, None, "")).collect();
        rows[6].author = "other".into();
        rows[7] = image(8, None, "Caption");
        rows[8].timestamp = 999999;
        rows[9] = image(10, Gallery::new(2), "");
        let mut layout = Galleries::default();
        layout.layout(&rows);
        assert_eq!(Galleries::seam_end(&rows, 1), 6);
        assert_eq!(layout.range(4), 0..5);
        for i in 5..10 {
            assert_eq!(layout.range(i), i..i + 1);
        }
        rows[6] = image(7, None, "");
        layout.layout(&rows);
        assert_eq!(layout.range(5), 5..7);
        assert_eq!(layout.row(7), 7);
    }

    #[gpui_kit::test]
    fn five_photo_gallery_keeps_five_targets_with_one_caption(cx: &mut TestAppContext) {
        cx.update(init);
        let group = Gallery::new(5).unwrap();
        let window = cx.open_window(size(px(940.), px(720.)), |window, cx| {
            let view = cx.new(|cx| {
                let mut chats = preview::conversations();
                chats.truncate(1);
                chats[0].messages.clear();
                chats[0].read = 2;
                chats[0].latest = 5;
                let mut s = Inbox::new(chats, window, cx);
                s.selected = Some("api".into());
                s.backend = Some(Backend("unused".into()));
                s.settings.images = false;
                s.reset_history(cx);
                let mut messages: Vec<_> = (0..5)
                    .map(|index| {
                        image(
                            u32::from(index) + 1,
                            Some(Gallery { index, ..group }),
                            if index == 0 { "Five shots" } else { "" },
                        )
                    })
                    .collect();
                messages[1].meta.reactions = vec![(":+1:".into(), vec!["eli".into()])];
                s.accept_history(
                    ThreadPage {
                        newest: 5,
                        messages,
                        next: Some(vec![1]),
                        events: 5,
                        offline: false,
                    },
                    cx,
                );
                assert_eq!(s.timeline.galleries.row(4), 0);
                s
            });
            Root::new(view, window, cx)
        });
        cx.update_window(window.into(), |_, w, cx| {
            w.render_frame(cx);
            assert!(w.find("unread").visible());
            for i in 1..=5 {
                assert!(w.find(("tile", i as usize)).visible());
            }
            let tile = |i: usize| w.find(("tile", i)).bounds();
            assert_eq!(tile(1).top(), tile(2).top());
            assert!(tile(3).top() >= tile(1).bottom());
            assert_eq!(tile(3).top(), tile(5).top());
            assert!(tile(5).left() > tile(4).left());
            assert!(tile(1).size.width > tile(3).size.width);
            let second = tile(2);
            let photo = w.within(("tile", 2usize));
            let chip = photo.find(("reaction", 0usize)).bounds();
            assert_eq!(chip.left(), second.left());
            assert!(chip.top() >= photo.find("Load image").bounds().bottom());
            assert!(chip.bottom() <= second.bottom());
            w.right_click(("tile", 2usize), cx);
            w.render_frame(cx);
            assert!(w.find("emoji-picker").visible());
            assert!(
                w.within(("tile", 2usize))
                    .find("reaction-highlight")
                    .visible()
            );
        })
        .unwrap();
    }
}
