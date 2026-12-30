//! In-session navigation. Keep destinations, never copies of search results.
use super::*;
use crate::settings::Position;
use std::collections::VecDeque;

struct Visit {
    chat: String,
    position: Option<Position>,
    cursor: Option<u32>,
    compose: bool,
    panel: Option<Destination>,
}

enum Destination {
    CatchUp(Option<String>),
    Attention(bool, Option<attention::AttentionItem>),
    Search(String, Option<(String, u32)>),
}

#[derive(Default)]
pub(super) struct Navigation {
    back: VecDeque<Visit>,
    forward: VecDeque<Visit>,
    pub recent: VecDeque<String>,
    pub index: usize,
    pub recent_scroll: UniformListScrollHandle,
    pub filter_target: Option<(String, String)>,
    pub show_recent: bool,
    pub search_target: Option<(String, u32)>,
}

impl Inbox {
    pub(super) fn visit_id(&self) -> Option<&String> {
        self.selected.as_ref().or_else(|| {
            if matches!(self.status, Status::Preview) {
                self.chats.first().map(|c| &c.id)
            } else {
                None
            }
        })
    }

    fn visit(&self, window: &Window, cx: &App) -> Option<Visit> {
        let id = self.visit_id()?;
        let chat = self.chat(id)?;
        let position = if chat.messages.is_empty() {
            self.timeline.positions.get(id).copied()
        } else {
            self.position(chat)
        };
        let panel = match &self.panel {
            Some(Panel::CatchUp) => {
                Some(Destination::CatchUp(self.attention.catch_selection.clone()))
            }
            Some(Panel::Attention) => Some(Destination::Attention(
                self.attention.viewing_saved,
                self.attention.selected.clone(),
            )),
            Some(Panel::SearchInbox { hits, selected, .. }) => Some(Destination::Search(
                self.tool_input.read(cx).value().to_string(),
                hits.get(*selected).map(|h| (h.conv_id.clone(), h.msg_id)),
            )),
            _ => None,
        };
        let compose = self.drafts.get(id).is_some_and(|d| {
            let focus = d.input.read(cx).focus_handle(cx);
            focus.is_focused(window)
                || self.panel_return_focus.as_ref() == Some(&focus)
                || self.search.read(cx).focus_handle(cx).is_focused(window)
        });
        Some(Visit {
            chat: id.clone(),
            position,
            cursor: self.timeline.cursor,
            compose,
            panel,
        })
    }

    pub(super) fn record_visit(&mut self, window: &Window, cx: &App) {
        if let Some(place) = self.visit(window, cx) {
            self.navigation.back.push_front(place);
            self.navigation.back.truncate(64);
        }
        self.navigation.forward.clear();
    }

    pub(super) fn navigate(&mut self, forward: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.confirm_quit || self.lightbox.is_some() {
            return;
        }
        let dest = loop {
            let stack = if forward {
                &mut self.navigation.forward
            } else {
                &mut self.navigation.back
            };
            let Some(dest) = stack.pop_front() else {
                return;
            };
            if self.chat(&dest.chat).is_some() {
                break dest;
            }
        };
        if let Some(origin) = self.visit(window, cx) {
            let stack = if forward {
                &mut self.navigation.back
            } else {
                &mut self.navigation.forward
            };
            stack.push_front(origin);
        }
        self.context_menu = None;
        self.picker = None;
        let id = dest.chat;
        let same = self.selected.as_ref() == Some(&id);
        // A failed refresh may leave confirmed rows on screen. Opening the
        // same chat retries the load and must not save over our destination.
        let retry = same && matches!(self.status, Status::Failed(_));
        if retry {
            self.leave_chat(&id);
        }
        if let Some(position) = dest.position {
            self.timeline.positions.insert(id.clone(), position);
        } else {
            self.timeline.positions.remove(&id);
        }
        let preview = matches!(self.status, Status::Preview);
        let loaded = dest.position.and_then(|p| {
            self.chat(&id)?
                .messages
                .iter()
                .position(|m| m.id == p.message)
                .map(|i| (i, p))
        });
        self.select_destination(id.clone(), window, cx);
        if (same && !retry) || preview {
            if let Some((i, p)) = loaded {
                self.preview_scroll.scroll_to_item(i);
                self.history.scroll_to(ListOffset {
                    item_ix: self.timeline.galleries.row(i),
                    offset_in_item: if self
                        .chat(&id)
                        .is_some_and(|c| self.folded_bot(c, &c.messages[i]))
                    {
                        px(0.)
                    } else {
                        px(p.offset)
                    },
                });
            } else if dest.position.is_none() {
                self.history.set_follow_mode(FollowMode::Tail);
                self.preview_scroll.set_offset(point(px(0.), px(0.)));
            } else if !preview {
                self.chats
                    .iter_mut()
                    .find(|c| c.id == id)
                    .unwrap()
                    .messages
                    .clear();
                self.switch_thread(cx);
            }
        }
        self.timeline.cursor = dest.cursor;
        if !dest.compose {
            self.focus.focus(window, cx);
        }
        match dest.panel {
            Some(Destination::CatchUp(selected)) => {
                self.attention.catch_selection = selected;
                self.show_panel(PanelKind::CatchUp, window, cx);
            }
            Some(Destination::Attention(saved, selected)) => {
                self.show_attention(saved, window, cx);
                self.attention.selected = selected;
                self.resume_attention();
            }
            Some(Destination::Search(query, target)) => {
                self.show_panel(PanelKind::SearchInbox, window, cx);
                self.navigation.search_target = target;
                self.tool_input
                    .update(cx, |input, cx| input.set_value(query, window, cx));
                self.run_inbox_search(cx);
            }
            None => {}
        }
        cx.notify();
    }

    pub(super) fn restore_result(&mut self) {
        if let Some((chat, key)) = &self.navigation.search_target
            && let Some(Panel::SearchInbox {
                hits,
                selected,
                scroll,
                ..
            }) = &mut self.panel
            && let Some(index) = hits
                .iter()
                .position(|hit| hit.conv_id == *chat && hit.msg_id == *key)
        {
            *selected = index;
            scroll.scroll_to_item(index);
        }
    }

    pub(super) fn recents(&self, window: &Window, cx: &App) -> Vec<usize> {
        if !self.navigation.show_recent
            || self.panel.is_some()
            || !self.search.read(cx).focus_handle(cx).is_focused(window)
            || !self.search.read(cx).value().is_empty()
        {
            return vec![];
        }
        self.navigation
            .recent
            .iter()
            .filter(|id| Some(*id) != self.selected.as_ref())
            .filter_map(|id| self.chats.iter().position(|c| c.id == *id))
            .take(6)
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::Inbox;
    use gpui_kit::{AppContext, base::Root, px, size, test::TestWindowExt};
    #[gpui_kit::test]
    fn back_retries_a_failed_same_chat_without_losing_the_target(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        cx.update(crate::init);
        cx.open_window(size(px(900.), px(600.)), |w, cx| {
            let v = cx.new(|cx| Inbox::new(crate::preview::conversations(), w, cx));
            v.update(cx, |s, cx| {
                s.selected = Some("api".into());
                s.backend = Some(crate::backend::Backend("unused".into()));
                s.status = super::Status::Failed("refresh failed");
                let msg = s.chat("api").unwrap().messages[1].id;
                s.navigation.back.push_front(super::Visit {
                    chat: "api".into(),
                    position: Some(super::Position {
                        message: msg,
                        offset: 3.,
                    }),
                    cursor: None,
                    compose: false,
                    panel: None,
                });
                s.navigate(false, w, cx);
                assert_eq!(s.timeline.positions["api"].message, msg);
                assert!(s.chat("api").unwrap().messages.is_empty());
                assert!(matches!(s.status, super::Status::Loading));
            });
            Root::new(v, w, cx)
        });
    }
    #[gpui_kit::test]
    fn browsing_a_filter_commits_one_visit_and_escape_cancels(cx: &mut gpui_kit::TestAppContext) {
        cx.update(crate::init);
        let mut entity = None;
        let window = cx.open_window(size(px(720.), px(440.)), |w, cx| {
            let v = cx.new(|cx| Inbox::new(crate::preview::conversations(), w, cx));
            entity = Some(v.clone());
            Root::new(v, w, cx)
        });
        let v = entity.unwrap();
        cx.update_window(window.into(), |_, w, cx| {
            w.render_frame(cx);
            w.click("dm-1", cx);
            assert_eq!(v.read(cx).navigation.back.len(), 1);
            w.click("search", cx);
            w.input("forge", cx);
            w.press("down", cx);
            assert_eq!(w.find("thread").label(), Some("forge #builds"));
            assert_eq!(v.read(cx).selected.as_deref(), Some("dm-1"));
            w.press("escape", cx);
            assert_eq!(v.read(cx).navigation.back.len(), 1);
            assert_eq!(w.find("thread").label(), Some("maya"));
        })
        .unwrap();
        cx.update_window(window.into(), |_, w, cx| {
            w.click("search", cx);
            w.input("forge", cx);
            for _ in 0..3 {
                w.press("down", cx);
            }
            assert_eq!(w.find("thread").label(), Some("forge #builds"));
            w.press("enter", cx);
        })
        .unwrap();
        cx.update_window(window.into(), |_, w, cx| {
            w.render_frame(cx);
            assert_eq!(v.read(cx).selected.as_deref(), Some("builds"));
            assert_eq!(v.read(cx).navigation.back.len(), 2);
            w.press(
                if cfg!(target_os = "macos") {
                    "cmd-["
                } else {
                    "alt-left"
                },
                cx,
            );
            assert_eq!(v.read(cx).selected.as_deref(), Some("dm-1"));
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn sixth_recent_is_revealed_at_large_scale(cx: &mut gpui_kit::TestAppContext) {
        cx.update(crate::init);
        let mut entity = None;
        let win = cx.open_window(size(px(720.), px(440.)), |w, cx| {
            gpui_kit::component::Theme::update(cx, |theme| theme.font_size = px(19.2));
            let v = cx.new(|cx| {
                let mut chats = crate::preview::conversations();
                for i in 0..6 {
                    let mut c = crate::preview::conversations().remove(0);
                    c.id = format!("recent-{i}");
                    chats.push(c);
                }
                let mut s = Inbox::new(chats, w, cx);
                s.selected = Some("api".into());
                s.settings.keybind_bar = false;
                s.navigation.recent = (0..6).map(|i| format!("recent-{i}")).collect();
                s
            });
            entity = Some(v.clone());
            Root::new(v, w, cx)
        });
        let v = entity.unwrap();
        cx.update_window(win.into(), |_, w, cx| {
            w.render_frame(cx);
            w.press(
                if cfg!(target_os = "macos") {
                    "cmd-k"
                } else {
                    "ctrl-k"
                },
                cx,
            );
            w.press("up", cx);
            w.render_frame(cx);
            let row = w.find("recent-5");
            assert!(row.visible());
            assert_eq!(row.selected(), Some(true));
            assert!(row.bounds().bottom() <= w.find("recent-chats").bounds().bottom() + px(1.));
            w.input("forge", cx);
            w.press("escape", cx);
        })
        .unwrap();
        cx.update_window(win.into(), |_, w, cx| {
            w.render_frame(cx);
            assert!(w.find("recent-0").visible());
            assert_eq!(w.find("recent-0").selected(), Some(true));
            w.press("up", cx);
            w.press("enter", cx);
            assert_eq!(v.read(cx).selected.as_deref(), Some("recent-5"));
        })
        .unwrap();
    }
    #[gpui_kit::test]
    fn back_forward_recents_and_new_branch(cx: &mut gpui_kit::TestAppContext) {
        cx.update(crate::init);
        let mut view = None;
        let handle = cx.open_window(size(px(1020.), px(700.)), |w, cx| {
            let v = cx.new(|cx| Inbox::new(crate::preview::conversations(), w, cx));
            view = Some(v.clone());
            Root::new(v, w, cx)
        });
        let view = view.unwrap();
        cx.update_window(handle.into(), |_, w, cx| {
            w.render_frame(cx);
            view.update(cx, |s, cx| s.select("builds".into(), w, cx));
            let mac = cfg!(target_os = "macos");
            let back = if mac { "cmd-[" } else { "alt-left" };
            w.press(back, cx);
            assert_eq!(view.read(cx).selected.as_deref(), Some("api"));
            w.press(if mac { "cmd-]" } else { "alt-right" }, cx);
            assert_eq!(view.read(cx).selected.as_deref(), Some("builds"));
            w.press(if mac { "cmd-k" } else { "ctrl-k" }, cx);
            assert!(w.find("recent-chats").visible());
            w.press("enter", cx);
            assert_eq!(view.read(cx).selected.as_deref(), Some("api"));
            w.press(back, cx);
            w.press(if mac { "cmd-k" } else { "ctrl-k" }, cx);
            w.click("api", cx);
            assert_eq!(view.read(cx).selected.as_deref(), Some("api"));
            w.press(back, cx);
            view.update(cx, |s, cx| {
                s.select("api".into(), w, cx);
                assert!(s.navigation.forward.is_empty());
            });
        })
        .unwrap();
    }
}
