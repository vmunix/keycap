use crate::chat::Message;

// Foreground and badge background for the light and dark message surfaces.
pub(in crate::inbox) const OWN: [(u32, u32); 2] = [(0x436310, 0xe9f8cb), (0xbaf370, 0x30451c)];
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

pub(in crate::inbox) fn username(author: &str) -> &str {
    // A revoked-device warning belongs in the label, not the identity.
    author.split_whitespace().next().unwrap_or_default()
}

fn preferred(name: &str) -> usize {
    let hash = name.bytes().fold(2166136261_u32, |hash, byte| {
        (hash ^ u32::from(byte.to_ascii_lowercase())).wrapping_mul(16777619)
    });
    hash as usize % PALETTE.len()
}

#[derive(Default)]
pub(super) struct SenderColors {
    owners: [Option<String>; PALETTE.len()],
    overflow: Option<String>,
}

impl SenderColors {
    fn assigned(&self, name: &str) -> Option<usize> {
        self.owners
            .iter()
            .position(|owner| owner.as_ref().is_some_and(|s| s.eq_ignore_ascii_case(name)))
    }

    // Assign on page arrival, independent of which rows the list paints first.
    // Keep the most recent speakers distinct when opening a busy channel.
    pub(super) fn observe(&mut self, messages: &[Message]) {
        if self.overflow.is_some() {
            return;
        }
        for message in messages.iter().rev() {
            let name = username(&message.author);
            if name.is_empty() || name == "Keybase" || self.assigned(name).is_some() {
                continue;
            }
            let start = preferred(name);
            let Some(slot) = (0..PALETTE.len())
                .map(|offset| (start + offset) % PALETTE.len())
                .find(|&i| self.owners[i].is_none())
            else {
                self.overflow = Some(name.to_owned());
                break;
            };
            self.owners[slot] = Some(name.to_owned());
        }
    }

    pub(super) fn colors(&self, name: &str, account: Option<&str>, dark: bool) -> (u32, u32) {
        let theme = usize::from(dark);
        if let Some(me) = account {
            if me.eq_ignore_ascii_case(name) {
                return OWN[theme];
            }
            // The account lookup can finish after history loads. Give the
            // ninth speaker our unused slot without reassigning the others.
            if self
                .overflow
                .as_ref()
                .is_some_and(|s| s.eq_ignore_ascii_case(name))
                && let Some(slot) = self.assigned(me)
            {
                return PALETTE[slot][theme];
            }
        }
        let slot = self.assigned(name).unwrap_or_else(|| preferred(name));
        PALETTE[slot][theme]
    }
}

pub(in crate::inbox) fn initials(name: &str) -> String {
    let mut letters = if name.contains(',') {
        name.split(',')
            .filter_map(|part| part.trim().chars().next())
            .collect::<Vec<_>>()
            .into_iter()
    } else {
        name.split(['_', ' ', '-'])
            .filter_map(|word| word.chars().next())
            .collect::<Vec<_>>()
            .into_iter()
    };
    let mut out = String::new();
    for ch in letters.by_ref().take(2) {
        out.extend(ch.to_uppercase());
    }
    if out.is_empty() {
        out.push('?');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::{Message, OWN, PALETTE, SenderColors, initials, preferred};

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
    fn collisions_stay_resolved_through_older_pages_and_refreshes() {
        let message = |name: &str| Message {
            author: name.into(),
            ..Default::default()
        };
        let mut senders = SenderColors::default();
        assert_eq!(preferred("maya"), preferred("alex"));
        assert_eq!(preferred("maya"), preferred("lee"));
        let recent = [message("Maya (revoked device)"), message("alex")];
        senders.observe(&recent);
        let maya = senders.colors("maya", None, false);
        let alex = senders.colors("alex", None, false);
        assert_ne!(maya, alex);
        assert_eq!(maya, senders.colors("Maya", None, false));
        senders.observe(&[message("lee")]);
        senders.observe(&[message("alex"), message("maya")]);
        assert_eq!(maya, senders.colors("maya", None, false));
        assert_eq!(alex, senders.colors("alex", None, false));
        assert_ne!(maya, senders.colors("lee", None, false));
        assert_ne!(alex, senders.colors("lee", None, false));
        for dark in [true, false] {
            let me = senders.colors("maya", Some("MAYA"), dark);
            assert_eq!(me, OWN[usize::from(dark)]);
            assert_ne!(me, senders.colors("alex", Some("maya"), dark));
        }
    }

    #[test]
    fn only_other_senders_share_colors_in_a_full_chat() {
        let names = ["ted", "kim", "bob", "rob", "maya", "alex", "lee", "eli"];
        let mut senders = SenderColors::default();
        let messages = names
            .into_iter()
            .chain(["you"])
            .map(|name| Message {
                author: name.into(),
                ..Default::default()
            })
            .collect::<Vec<_>>();
        senders.observe(&messages);
        senders.observe(&[Message {
            author: "new".into(),
            ..Default::default()
        }]);
        for dark in [true, false] {
            let color = |name| senders.colors(name, Some("you"), dark);
            let others = names.map(color);
            assert_eq!(
                others
                    .into_iter()
                    .collect::<std::collections::HashSet<_>>()
                    .len(),
                PALETTE.len()
            );
            assert!(!others.contains(&color("you")));
            assert!(others.contains(&color("new")));
        }
    }

    #[test]
    fn initials_are_short() {
        assert_eq!(initials("maya"), "M");
        assert_eq!(initials("_ada__dev_ops"), "AD");
        assert_eq!(initials("alice, bob, carol"), "AB");
        assert_eq!(initials("alice, bob_jones"), "AB");
        assert_eq!(initials("Notes to Self"), "NT");
        assert_eq!(initials("émile"), "É");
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
        for pair in PALETTE.into_iter().chain([OWN]) {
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
