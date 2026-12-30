//! A compact, in-memory view of unread conversation activity.
use super::*;

#[derive(Default)]
pub(super) struct Digest {
    pub(super) stale: bool,
    first: Option<u32>,
    people: usize,
    bots: usize,
    other: usize,
    mentions: usize,
    replies: usize,
    // Prefer the latest human message even if a bot has posted since.
    excerpt: Option<(bool, u32, String)>,
}

impl Digest {
    pub(super) fn invalidate(&mut self) {
        self.stale = true;
        self.excerpt = None;
        self.first = None;
    }

    pub(super) fn add(&mut self, msg: &Message, me: &str, uid: &[u8], bots: &BTreeSet<String>) {
        let author = history::username(&msg.author);
        if author.eq_ignore_ascii_case(me) {
            return;
        }
        self.first = Some(self.first.map_or(msg.id, |first| first.min(msg.id)));
        // Restricted and unavailable rows carry no reliable sender metadata.
        // Preserve their place without quoting or classifying their content.
        if !msg.can_react() {
            self.other += 1;
            return;
        }
        let bot = msg.meta.bot || bots.contains(&author.to_ascii_lowercase());
        if bot {
            self.bots += 1;
        } else {
            self.people += 1;
        }
        match directed(msg, uid) {
            Some(Reason::Reply) => self.replies += 1,
            Some(Reason::Mention) => self.mentions += 1,
            _ => {}
        }
        if self
            .excerpt
            .as_ref()
            .is_none_or(|(person, id, _)| (!bot, msg.id) > (*person, *id))
        {
            let body = if msg.body.is_empty() {
                "Attachment".into()
            } else {
                crate::actions::attention_preview(&msg.body)
            };
            self.excerpt = Some((!bot, msg.id, format!("{} · {body}", msg.author)));
        }
    }

    // Scans cover disjoint, increasing ranges. Within a scan pages arrive newest first.
    pub(super) fn append(&mut self, newer: Self) {
        self.first = self.first.or(newer.first);
        if newer.people > 0 || (self.people == 0 && newer.bots > 0) {
            self.excerpt = newer.excerpt;
        }
        self.people += newer.people;
        self.bots += newer.bots;
        self.other += newer.other;
        self.replies += newer.replies;
        self.mentions += newer.mentions;
    }

    pub(super) fn counts(&self) -> String {
        let mut parts = Vec::new();
        for (n, noun, plural) in [
            (self.people, "human post", "human posts"),
            (self.bots, "bot post", "bot posts"),
            (self.other, "other post", "other posts"),
            (self.replies, "reply", "replies"),
            (self.mentions, "mention", "mentions"),
        ] {
            if n > 0 {
                parts.push(format!("{n} {}", if n == 1 { noun } else { plural }));
            }
        }
        parts.join(" · ")
    }
}

impl Inbox {
    pub(in crate::inbox) fn start_catch_up(&mut self, cx: &mut Context<Self>) {
        if matches!(self.status, Status::Preview) {
            for c in &self.chats {
                let mut digest = Digest::default();
                for msg in &c.messages {
                    if c.read < msg.id && msg.id <= c.latest {
                        digest.add(msg, "you", &[1], &self.settings.bots);
                    }
                }
                self.attention.index.entry(c.id.clone()).or_default().digest = Some(digest);
            }
        } else {
            self.attention.catch_failed.clear();
            self.scan_attention(cx);
        }
        let items = self.catch_items();
        if let Some(i) = items
            .iter()
            .position(|c| Some(&c.id) == self.attention.catch_selection.as_ref())
        {
            self.attention
                .catch_scroll
                .scroll_to_item(i, ScrollStrategy::Nearest);
        }
    }

    fn catch_digest(&self, c: &Conversation) -> Option<&Digest> {
        let p = self.attention.index.get(&c.id)?;
        if !matches!(self.status, Status::Preview) && p.read != c.read {
            return None;
        }
        p.digest.as_ref()
    }

    fn catch_items(&self) -> Vec<&Conversation> {
        let mut chats: Vec<_> = self
            .chats
            .iter()
            .filter(|c| !c.muted && c.read < c.latest)
            .collect();
        chats.sort_by_key(|c| {
            let d = self.catch_digest(c);
            let priority = if d.is_some_and(|d| d.replies + d.mentions > 0) {
                0
            } else if self.settings.quiet.contains(&c.id) || d.is_some_and(|d| d.people == 0) {
                2
            } else {
                1
            };
            (priority, std::cmp::Reverse(c.activity))
        });
        chats
    }

    fn open_catch_item(&mut self, id: String, w: &mut Window, cx: &mut Context<Self>) {
        let Some(chat) = self.chat(&id).filter(|c| !c.muted && c.read < c.latest) else {
            return;
        };
        let key = self
            .catch_digest(chat)
            .and_then(|d| d.first)
            .unwrap_or(chat.read + 1);
        self.attention.catch_selection = Some(id.clone());
        self.show_hit(id, key, w, cx);
    }

    pub(in crate::inbox) fn catch_up_key(
        &mut self,
        key: &str,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let items = self.catch_items();
        let Some(i) = items
            .iter()
            .position(|c| Some(&c.id) == self.attention.catch_selection.as_ref())
        else {
            return false;
        };
        let next = match key {
            "j" | "down" => (i + 1) % items.len(),
            "k" | "up" => (i + items.len() - 1) % items.len(),
            "enter" if self.attention.visible_selection.get() != Some(i) => i,
            "enter" => {
                self.open_catch_item(items[i].id.clone(), w, cx);
                return true;
            }
            _ => return false,
        };
        self.attention.catch_selection = Some(items[next].id.clone());
        self.attention
            .catch_scroll
            .scroll_to_item(next, ScrollStrategy::Nearest);
        cx.notify();
        true
    }

    pub(in crate::inbox) fn catch_up_panel(
        &mut self,
        w: &Window,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let items: Vec<_> = self.catch_items().iter().map(|c| c.id.clone()).collect();
        let state = &mut self.attention;
        if items.is_empty() {
            state.catch_selection = None;
            state.catch_index = 0;
        } else if let Some(i) = items
            .iter()
            .position(|id| Some(id) == state.catch_selection.as_ref())
        {
            state.catch_index = i;
        } else {
            state.catch_index = state.catch_index.min(items.len() - 1);
            state.catch_selection = Some(items[state.catch_index].clone());
            state
                .catch_scroll
                .scroll_to_item(state.catch_index, ScrollStrategy::Nearest);
        }
        let header = self
            .panel_title(
                "catch-header",
                &format!("Catch up · {}", items.len()),
                w,
                cx,
            )
            .child(
                Button::new("back-to-needs-me")
                    .xsmall()
                    .ghost()
                    .label("Needs me")
                    .on_click(cx.listener(|s, _, w, cx| s.show_attention(false, w, cx))),
            )
            .child(self.close_button(cx));
        let status = if self.chats.is_empty() {
            self.notice(None)
        } else if self.inbox_offline {
            Some("Offline · Unread activity may have changed")
        } else if !matches!(self.status, Status::Preview) && self.attention.uid.is_empty() {
            Some("Waiting for account details")
        } else if items.is_empty() {
            Some("All caught up")
        } else {
            None
        };
        let body = div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .child(header)
            .when_some(status, |el, text| {
                el.child(
                    div()
                        .px_3()
                        .py_2()
                        .text_sm()
                        .text_color(cx.theme().muted_foreground)
                        .child(text),
                )
            });
        if items.is_empty() {
            return body;
        }
        body.child(
            uniform_list(
                "catch-up-list",
                items.len(),
                cx.processor(move |s, range: std::ops::Range<usize>, _, cx| {
                    s.attention.visible_selection.set(None);
                    range
                        .filter_map(|i| s.chat(&items[i]).map(|chat| s.catch_row(chat, i, cx)))
                        .collect::<Vec<_>>()
                }),
            )
            .track_scroll(&self.attention.catch_scroll)
            .flex_1()
            .min_h_0(),
        )
    }

    fn catch_row(
        &self,
        c: &Conversation,
        i: usize,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let id = c.id.clone();
        let selected = Some(&id) == self.attention.catch_selection.as_ref();
        let name = c.display_name(self.username.as_deref());
        let theme = cx.theme();
        let digest = self.catch_digest(c);
        let unavailable = self.inbox_offline
            || self.attention.failed.contains(&id)
            || self.attention.catch_failed.contains(&id);
        let (mut counts, preview) = match digest {
            Some(d) if d.stale => (
                d.counts(),
                if unavailable {
                    "Summary unavailable".into()
                } else {
                    "Updating…".into()
                },
            ),
            Some(d) if d.first.is_some() => (
                d.counts(),
                d.excerpt
                    .as_ref()
                    .map(|(_, _, text)| text.clone())
                    .unwrap_or_else(|| "Open conversation for details".into()),
            ),
            Some(_) => (
                "Other activity".into(),
                "Open conversation for details".into(),
            ),
            None if unavailable
                || (self.attention.active.is_none() && !self.attention.uid.is_empty()) =>
            {
                ("Unavailable".into(), "Open conversation for details".into())
            }
            None => ("Checking…".into(), "Loading unread posts".into()),
        };
        if digest.is_some_and(|d| !d.stale)
            && !matches!(self.status, Status::Preview)
            && self.attention.index[&id].through < c.latest
        {
            counts.push_str(if self.attention.active.is_some() {
                " · Updating…"
            } else {
                " · Partial"
            });
        }
        let highlight = digest.is_some_and(|d| d.mentions + d.replies > 0);
        let tooltip = format!("{name} · {counts} · {preview}");
        div()
            .id(SharedString::from(format!("catch-{id}")))
            .test_support()
            .role(Role::Button)
            .aria_selected(selected)
            .aria_label(tooltip.clone())
            .cursor_pointer()
            .px_3()
            .py_2()
            .border_l_2()
            .border_color(if selected {
                theme.primary
            } else {
                theme.primary.opacity(0.)
            })
            .when(selected, |el| {
                let visible = self.attention.visible_selection.clone();
                el.on_prepaint(move |bounds, window, _| {
                    if window.content_mask().bounds.contains(&bounds.center()) {
                        visible.set(Some(i));
                    }
                })
                .bg(theme.list_active)
            })
            .when(!selected, |el| el.hover(|el| el.bg(theme.list_hover)))
            .tooltip(move |w, cx| {
                component::tooltip::Tooltip::new(tooltip.clone())
                    .max_w(rems(28.))
                    .build(w, cx)
            })
            .on_click(cx.listener(move |s, _, w, cx| s.open_catch_item(id.clone(), w, cx)))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(name),
                    )
                    .when(self.settings.quiet.contains(&c.id), |el| {
                        el.child(status_chip("QUIET", None, cx))
                    })
                    .child(
                        metadata(cx)
                            .max_w(relative(0.65))
                            .truncate()
                            .when(highlight, |el| {
                                el.text_color(Self::readable_accent(theme.info, theme.is_dark()))
                            })
                            .child(counts),
                    ),
            )
            .child(
                div()
                    .truncate()
                    .text_color(theme.muted_foreground)
                    .child(preview),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::{Attention, BTreeSet, Inbox, PanelKind, Progress, Scan, Step};
    use crate::{init, preview};
    use gpui_kit::{AppContext, TestAppContext, base::Root, px, size, test::TestWindowExt};

    #[test]
    fn summaries_follow_the_unread_window_without_persisting_text() {
        let mut state = Attention::default();
        let c = preview::conversations().remove(0);
        let id = c.id.clone();
        let mut p = Progress::default();
        p.observe(0, 3, false);
        state.index.insert(id.clone(), p);
        let mut first = Scan::new(id.clone(), 0, 3, false);
        let bots = BTreeSet::from(["maya".to_string()]);
        for m in c.messages[..3].iter().rev() {
            first.digest.add(m, "you", &[1], &bots);
        }
        state.apply_page(id.clone(), first, Step::Complete(3));
        let d = state.index[&id].digest.as_ref().unwrap();
        assert_eq!(d.counts(), "1 human post · 2 bot posts");
        assert_eq!(d.first, Some(1));
        assert!(d.excerpt.as_ref().unwrap().2.contains("eli"));
        state.index.get_mut(&id).unwrap().observe(0, 5, false);
        let mut next = Scan::new(id.clone(), 3, 5, false);
        for m in &c.messages[3..] {
            next.digest.add(m, "you", &[1], &bots);
        }
        state.apply_page(id.clone(), next, Step::Complete(5));
        let p = state.index.get_mut(&id).unwrap();
        let d = p.digest.as_ref().unwrap();
        assert_eq!(d.counts(), "1 human post · 3 bot posts · 1 reply");
        let saved = serde_json::to_string(&p).unwrap();
        assert!(!saved.contains("eli") && !saved.contains("digest"));
        p.observe(3, 5, false);
        assert!(p.digest.is_none());
        let mut offline = Scan::new(id.clone(), 3, 5, false);
        offline.summary_only = true;
        state.apply_page(id.clone(), offline, Step::Failed);
        assert!(state.failed.is_empty());
        assert!(state.catch_failed.contains(&id));
        let mut restore = Scan::new(id.clone(), 3, 5, false);
        restore.summary_only = true;
        restore.digest.add(&c.messages[4], "you", &[1], &bots);
        assert!(
            state
                .apply_page(id.clone(), restore, Step::Complete(5))
                .is_none()
        );
        let p = &state.index[&id];
        assert!(p.pending.is_empty());
        assert_eq!((p.read, p.through), (3, 5));
        assert_eq!(p.digest.as_ref().unwrap().first, Some(5));
    }

    #[test]
    fn live_scans_preempt_restores_and_edits_discard_old_pages() {
        use crate::chat::Change;
        let mut chats = preview::sample_inbox();
        let mut state = Attention {
            uid: vec![1],
            ..Default::default()
        };
        let settings = crate::settings::Settings::default();
        for c in chats.iter().take(2) {
            let mut p = Progress::default();
            p.observe(c.read, c.latest, false);
            p.finish(c.latest, Vec::new());
            state.index.insert(c.id.clone(), p);
        }
        assert!(state.next_walk(&chats, false).is_none());
        let (id, mut restore) = state.next_walk(&chats, true).unwrap();
        assert_eq!(id, "api");
        assert!(restore.summary_only);
        restore
            .digest
            .add(&chats[0].messages[2], "you", &[1], &Default::default());
        state.apply_page(id.clone(), restore, Step::More);
        chats[1].latest += 1;
        state.observe(&chats, &settings);
        let (dm, live) = state.next_walk(&chats, true).unwrap();
        assert_eq!(dm, "dm-1");
        assert!(!live.summary_only);
        state.apply_page(dm.clone(), live, Step::Complete(chats[1].latest));
        state.invalidate_digests(&Change::Thread(id.clone()));
        assert!(state.index[&id].restore.is_none());
        chats[1].muted = true;
        let (_, mut stale) = state.next_walk(&chats, true).unwrap();
        stale
            .digest
            .add(&chats[0].messages[1], "you", &[1], &Default::default());
        state.invalidate_digests(&Change::Thread(id.clone()));
        state.apply_page(id.clone(), stale, Step::Complete(5));
        assert!(state.index[&id].digest.is_none());
        assert_eq!(state.index[&id].through, 5);
        let (_, clean) = state.next_walk(&chats, true).unwrap();
        state.apply_page(id.clone(), clean, Step::Complete(5));
        assert!(state.index[&id].digest.is_some());
        state.invalidate_digests(&Change::Resync);
        let d = state.index[&id].digest.as_ref().unwrap();
        assert!(d.stale && d.first.is_none() && d.excerpt.is_none());
        assert!(state.next_walk(&chats, true).unwrap().1.summary_only);
    }

    #[test]
    fn a_live_post_does_not_restart_a_long_restore_or_skip_restricted_posts() {
        let mut chats = preview::sample_inbox();
        chats.truncate(1);
        let mut state = Attention {
            uid: vec![1],
            ..Default::default()
        };
        let mut p = Progress::default();
        p.observe(1, 3, false);
        p.finish(3, Vec::new());
        state.index.insert("api".into(), p);
        let (id, mut restore) = state.next_walk(&chats, true).unwrap();
        let bots = BTreeSet::new();
        restore
            .digest
            .add(&chats[0].messages[2], "you", &[1], &bots);
        state.apply_page(id.clone(), restore, Step::More);
        state.observe(&chats, &crate::settings::Settings::default());
        let (_, mut live) = state.next_walk(&chats, true).unwrap();
        live.digest.add(&chats[0].messages[4], "you", &[1], &bots);
        state.apply_page(id.clone(), live, Step::Complete(5));
        let (_, mut resumed) = state.next_walk(&chats, true).unwrap();
        chats[0].messages[1].meta = Default::default();
        resumed
            .digest
            .add(&chats[0].messages[1], "you", &[1], &bots);
        state.apply_page(id.clone(), resumed, Step::Complete(3));
        let d = state.index[&id].digest.as_ref().unwrap();
        assert_eq!(d.counts(), "2 human posts · 1 other post · 1 reply");
        assert_eq!(d.first, Some(2));
        assert!(d.excerpt.as_ref().unwrap().2.contains("PR #421"));
    }

    #[gpui_kit::test]
    fn catch_up_groups_chats_and_opens_the_first_unread_post(cx: &mut TestAppContext) {
        cx.update(init);
        let mut entity = None;
        let handle = cx.open_window(size(px(940.), px(620.)), |w, cx| {
            let v = cx.new(|cx| {
                let mut chats = preview::sample_inbox();
                chats[0].messages[2].meta.bot = true;
                chats[2].read = 0;
                chats[2].muted = true;
                let mut s = Inbox::new(chats, w, cx);
                s.selected = Some("api".into());
                s.show_attention(false, w, cx);
                s
            });
            entity = Some(v.clone());
            Root::new(v, w, cx)
        });
        let v = entity.unwrap();
        cx.update_window(handle.into(), |_, w, cx| {
            w.render_frame(cx);
            w.click("show-catch-up", cx);
            assert_eq!(v.read(cx).catch_items().len(), 2);
            assert!(
                w.find("catch-api")
                    .label()
                    .unwrap()
                    .contains("2 human posts · 1 bot post · 1 reply")
            );
            assert!(w.find("catch-dm-1").label().unwrap().contains("1 mention"));
            assert_eq!(v.read(cx).chat("api").unwrap().read, 1);
            w.press("j", cx);
            assert_eq!(
                v.read(cx).attention.catch_selection.as_deref(),
                Some("dm-1")
            );
            w.press("enter", cx);
            assert_eq!(v.read(cx).selected.as_deref(), Some("dm-1"));
            assert_eq!(v.read(cx).find_hit, Some(1));
            v.update(cx, |s, cx| s.navigate(false, w, cx));
            w.render_frame(cx);
            assert!(v.read(cx).panel_is(PanelKind::CatchUp));
            v.update(cx, |s, cx| {
                s.chats.iter_mut().find(|c| c.id == "dm-1").unwrap().read = 5;
                cx.notify();
            });
            w.render_frame(cx);
            assert!(w.try_find("catch-dm-1").is_none());
            w.click("catch-api", cx);
            assert_eq!(v.read(cx).find_hit, Some(2));
        })
        .unwrap();
    }
}
