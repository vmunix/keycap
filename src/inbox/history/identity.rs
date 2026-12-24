// Foreground and badge background for the light and dark message surfaces.
const PALETTE: [[(u32, u32); 2]; 8] = [
    [(0x235697, 0xe1eeff), (0x9fcbff, 0x203753)],
    [(0x8c451e, 0xffeadb), (0xffbd8e, 0x4d3020)],
    [(0x256531, 0xe4f4e4), (0x9ddb9e, 0x213d29)],
    [(0x893667, 0xfce6f2), (0xffacd9, 0x4b243d)],
    [(0x5145aa, 0xebe8ff), (0xbebaff, 0x302b52)],
    [(0x09675d, 0xdaf4ec), (0x80decb, 0x173e39)],
    [(0x9b3542, 0xffe6e8), (0xffaeb5, 0x50262d)],
    [(0x785113, 0xffefce), (0xf2cd80, 0x45351b)],
];

pub(super) fn colors(name: &str, dark: bool) -> (u32, u32) {
    // FNV-1a keeps a sender's color independent of chat order and app restarts.
    let hash = name.bytes().fold(2166136261_u32, |hash, byte| {
        (hash ^ u32::from(byte.to_ascii_lowercase())).wrapping_mul(16777619)
    });
    PALETTE[hash as usize % PALETTE.len()][usize::from(dark)]
}

pub(super) fn initials(name: &str) -> String {
    let mut letters = name.split('_').filter_map(|word| word.chars().next());
    let first = letters.next().unwrap_or('?');
    std::iter::once(first)
        .chain(letters.take(1))
        .map(|ch| ch.to_ascii_uppercase())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::{PALETTE, colors, initials};

    #[gpui_kit::test]
    fn continuations_align_with_the_group_and_unread_starts_a_new_header(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        use crate::{inbox::Inbox, init, preview};
        use gpui_kit::{AppContext, base::Root, px, size, test::TestWindowExt};

        cx.update(init);
        let window = cx.open_window(size(px(940.), px(620.)), |window, cx| {
            let mut chats = preview::conversations();
            let chat = &mut chats[0];
            chat.messages.truncate(3);
            chat.read = 2;
            chat.latest = 3;
            for message in &mut chat.messages {
                message.author = "maya".into();
                message.body = "Same line".into();
            }
            let view = cx.new(|cx| Inbox::new(chats, window, cx));
            Root::new(view, window, cx)
        });
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            let [first, continuation, unread] = [1usize, 2, 3].map(|id| {
                let row = window.find(("message", id)).bounds();
                let text = window
                    .within(("message", id))
                    .find(("part", 0usize))
                    .bounds();
                (text.left(), row.bottom() - row.top())
            });
            assert_eq!(first.0, continuation.0);
            assert_eq!(first.0, unread.0);
            assert!(first.1 > continuation.1);
            assert!(unread.1 > continuation.1);
            assert!(window.within(("message", 3usize)).find("unread").visible());
        })
        .unwrap();
    }

    #[test]
    fn sender_style_is_stable_and_initials_are_short() {
        assert_eq!(colors("Maya", false), colors("maya", false));
        assert_ne!(colors("maya", false), colors("eli", false));
        assert_eq!(initials("maya"), "M");
        assert_eq!(initials("_ada__dev_ops"), "AD");
        assert_eq!(initials("雪_山"), "雪山");
        assert_eq!(initials(""), "?");
    }

    #[test]
    fn sender_text_has_contrast_on_badge_and_message_backgrounds() {
        fn luminance(rgb: u32) -> f64 {
            let linear = |byte: u32| {
                let c = f64::from(byte & 255) / 255.;
                if c <= 0.04045 {
                    c / 12.92
                } else {
                    ((c + 0.055) / 1.055).powf(2.4)
                }
            };
            0.2126 * linear(rgb >> 16) + 0.7152 * linear(rgb >> 8) + 0.0722 * linear(rgb)
        }
        for pair in PALETTE {
            for ((ink, badge), background) in pair.into_iter().zip([0xffffff, 0x181818]) {
                let fg = luminance(ink);
                for bg in [luminance(badge), luminance(background)] {
                    assert!(
                        (fg.max(bg) + 0.05) / (fg.min(bg) + 0.05) >= 4.5,
                        "{ink:06x}"
                    );
                }
            }
        }
    }
}
