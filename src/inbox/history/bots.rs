use super::*;
use crate::chat::Message;
use std::collections::HashSet;

impl Inbox {
    pub(in crate::inbox) fn collapsed_run(&self, id: u32) -> bool {
        self.timeline.bot_runs.contains_key(&id) && !self.timeline.expanded_bots.contains(&id)
    }

    // Keep message indices intact for paging, search and the local outbox.
    pub(in crate::inbox) fn layout_bots(&mut self, active: Option<usize>) {
        let mut hidden = HashSet::new();
        let mut runs = HashMap::new();
        let mut pr_rows = HashMap::new();
        let chat = active.map(|i| &self.chats[i]);
        if let Some(chat) = chat {
            let people = self.timeline.people_only.as_ref() == Some(&chat.id);
            let compact = self
                .settings
                .channels
                .get(&chat.id)
                .is_some_and(|c| c.compact_bots);
            if people || compact {
                let parents: HashSet<_> = chat
                    .messages
                    .iter()
                    .filter_map(|m| m.meta.reply_to)
                    .collect();
                let routine = |msg: &Message| {
                    self.routine_bot(msg)
                        && !self.attention.is_saved(&chat.id, msg.id)
                        && !self.is_action_target(chat, msg)
                        && !parents.contains(&msg.id)
                };
                let expanded = |msg: &Message| self.timeline.expanded_bots.contains(&msg.id);
                let read = self.timeline.read_boundary(chat);
                let mut start = 0;
                while start < chat.messages.len() {
                    let first = &chat.messages[start];
                    if !routine(first) {
                        start += 1;
                        continue;
                    }
                    if people {
                        if !expanded(first)
                            && !self
                                .username
                                .as_deref()
                                .is_some_and(|me| review_for(first, me))
                        {
                            hidden.insert(first.id);
                        }
                        start += 1;
                        continue;
                    }
                    let mut end = start + 1;
                    while let Some(msg) = chat.messages.get(end) {
                        if msg.author != first.author
                            || msg.day != first.day
                            || (first.id <= read && msg.id > read)
                            || expanded(msg) != expanded(first)
                            || !routine(msg)
                        {
                            break;
                        }
                        end += 1;
                    }
                    if end > start + 1 {
                        let messages = &chat.messages[start..end];
                        if !expanded(first)
                            && messages
                                .iter()
                                .any(|m| self.timeline.listed_bots.contains(&m.id))
                        {
                            let mut summary = pulls::Summary::new(messages);
                            if summary.rows.values().any(Option::is_some) {
                                summary
                                    .group_automation(messages, &self.timeline.expanded_automation);
                                pr_rows.extend(summary.rows);
                            }
                        }
                        for msg in messages {
                            runs.insert(msg.id, start..end);
                            if msg.id != first.id
                                && !expanded(first)
                                && !pr_rows.contains_key(&msg.id)
                            {
                                hidden.insert(msg.id);
                            }
                        }
                    }
                    start = end;
                }
            }
        }
        if hidden != self.timeline.hidden_bots
            || runs != self.timeline.bot_runs
            || pr_rows != self.timeline.pr_rows
        {
            self.timeline.pr_rows = pr_rows;
            self.timeline.hidden_bots = hidden;
            self.timeline.bot_runs = runs;
            self.history.remeasure();
        }
        let Some(chat) = chat else { return };
        // Collapsing a search hit or restoring a position can leave the
        // viewport anchored to a zero-height member inside the new group.
        let visible_anchor = |id| {
            self.timeline.bot_runs.get(&id).map(|run| {
                // A newer event can supersede a listed PR while reading.
                // Keep the next visible row in place, or the folded header.
                run.clone()
                    .find(|&i| {
                        let msg = &chat.messages[i];
                        msg.id > id && self.timeline.pr_rows.contains_key(&msg.id)
                    })
                    .unwrap_or(run.start)
            })
        };
        if !self.timeline.bot_runs.is_empty() && !self.history.is_following_tail() {
            let top = self.history.logical_scroll_top().item_ix;
            if let Some(msg) = chat.messages.get(top)
                && self.timeline.hidden_bots.contains(&msg.id)
                && let Some(item_ix) = visible_anchor(msg.id)
            {
                self.history.scroll_to(ListOffset {
                    item_ix,
                    offset_in_item: px(0.),
                });
            }
        }
        if let Some(id) = self.timeline.cursor
            && self.timeline.hidden_bots.contains(&id)
        {
            self.timeline.cursor = visible_anchor(id).map(|i| chat.messages[i].id);
        }
    }
}

fn pr_metadata(msg: &Message, cx: &App) -> Div {
    metadata(cx)
        .text_size(rems(0.6875))
        .min_w_0()
        .flex()
        .items_center()
        .gap_1p5()
        .child(div().w(rems(2.5)).flex_shrink_0().child(msg.time.clone()))
}

impl Inbox {
    pub(super) fn toggle_automation(&mut self, id: u32, cx: &mut Context<Self>) {
        let Some(group) = self
            .timeline
            .automation_group(id)
            .map(|(_, ids)| ids.to_vec())
        else {
            return;
        };
        let opening = id != group[0];
        let target = if opening {
            group[0]
        } else {
            *group.last().unwrap()
        };
        if self.timeline.cursor.is_some_and(|key| group.contains(&key)) {
            self.timeline.cursor = Some(target);
        }
        for key in group {
            if opening {
                self.timeline.expanded_automation.insert(key);
            } else if let Some(Some(pr)) = self.timeline.pr_rows.get(&key) {
                for event in &pr.events {
                    self.timeline.expanded_automation.remove(event);
                }
            }
        }
        if let Some(chat) = self.active_chat(cx)
            && let Ok(i) = chat.messages.binary_search_by_key(&target, |m| m.id)
        {
            if matches!(self.status, Status::Preview) {
                self.preview_scroll.scroll_to_item(i);
            } else {
                self.history.pause_following_tail();
                if opening {
                    self.history.scroll_to(ListOffset {
                        item_ix: i,
                        offset_in_item: px(0.),
                    });
                } else {
                    self.history.scroll_to_reveal_item(i);
                }
            }
        }
        cx.notify();
    }

    pub(super) fn pr_row(&self, msg: &Message, narrow: bool, cx: &Context<Self>) -> Div {
        let id = msg.id;
        let event = self.timeline.pr_rows[&id].as_ref();
        let Some((kind, group)) = self.timeline.automation_group(id) else {
            return self.pr_entry(msg, event, narrow, cx);
        };
        let open = id == group[0];
        let action = if open { "Collapse" } else { "Expand" };
        let description = match kind {
            pulls::Automation::Dependencies => "dependency PRs",
            pulls::Automation::AutoUpdate => "auto-update PRs",
        };
        let label = format!("{} {description}", group.len());
        div()
            .flex()
            .flex_col()
            .min_w_0()
            .child(
                pr_metadata(msg, cx)
                    .id("automation-group")
                    .test_support()
                    .role(Role::Button)
                    .aria_label(format!("{action} {label}"))
                    .px_1p5()
                    .py_0p5()
                    .border_l_2()
                    .border_color(cx.theme().border)
                    .cursor_pointer()
                    .hover(|row| row.bg(cx.theme().muted))
                    .child(status_chip(kind.tag(), None, cx).w(px(68.)).text_center())
                    .child(
                        Icon::new(if open {
                            IconName::ChevronDown
                        } else {
                            IconName::ChevronRight
                        })
                        .xsmall(),
                    )
                    .child(div().min_w_0().truncate().child(label))
                    .on_click(cx.listener(move |s, _, _, cx| s.toggle_automation(id, cx))),
            )
            .when(open, |row| row.child(self.pr_entry(msg, event, narrow, cx)))
    }

    pub(super) fn pr_entry(
        &self,
        msg: &Message,
        event: Option<&pulls::Update>,
        narrow: bool,
        cx: &Context<Self>,
    ) -> Div {
        let id = msg.id;
        let theme = cx.theme();
        let quiet = event.and_then(pulls::Update::automation).is_some();
        let personal = event.is_some_and(|pr| {
            self.username
                .as_deref()
                .is_some_and(|me| pr.requested_from(me))
        });
        let mut info = pr_metadata(msg, cx);
        let (title, hint) = if let Some(pr) = event {
            let color = match pr.action {
                _ if personal => theme.warning,
                _ if quiet => theme.muted_foreground,
                "merged" => theme.green,
                "opened" | "reopened" => theme.info,
                _ => theme.muted_foreground,
            };
            let (name, suffix) = pr.label_parts();
            let url = pr.url();
            let count = if pr.events.len() > 1 {
                format!(" · ×{} updates", pr.events.len())
            } else {
                String::new()
            };
            let link = format!("{url}{count}");
            let accent = Self::readable_accent(theme.primary, theme.is_dark());
            info = info
                .child(
                    status_chip(pr.action.to_uppercase(), Some(color), cx)
                        .w(px(68.))
                        .text_center(),
                )
                .child(
                    div()
                        .id("open-pull")
                        .test_support()
                        .role(Role::Link)
                        .aria_label(format!("Open {url}"))
                        .cursor_pointer()
                        .text_color(theme.muted_foreground)
                        .hover(move |el| el.text_color(accent).underline())
                        .min_w_0()
                        .flex()
                        .child(
                            div()
                                .min_w_0()
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .text_ellipsis_middle()
                                .child(name.to_owned()),
                        )
                        .child(
                            div()
                                .id("pr-number")
                                .test_support()
                                .flex_shrink_0()
                                .whitespace_nowrap()
                                .child(suffix.clone()),
                        )
                        .tooltip(move |w, cx| {
                            component::tooltip::Tooltip::new(link.clone()).build(w, cx)
                        })
                        .on_click(move |_, _, cx| cx.open_url(&url)),
                );
            let mut hint = format!("{name}{suffix}{count} · {}", pr.action);
            if !pr.actor.is_empty() {
                hint.push_str(&format!(" by {}", pr.actor));
            }
            if !pr.reviewers.is_empty() {
                hint.push_str(&format!(" · reviewers: {}", pr.reviewers.join(", ")));
            }
            (pr.title.clone(), format!("{hint} · {}", pr.title))
        } else {
            let title = crate::actions::attention_preview(&msg.body);
            (title.clone(), title)
        };
        let hint = format!("{hint}\nPosted by {} · Show original post", msg.author);
        div()
            .flex()
            .min_w_0()
            .gap_1p5()
            .px_1p5()
            .py_0p5()
            .border_l_2()
            .border_color(theme.border)
            .when(quiet, |row| row.text_color(theme.muted_foreground))
            .when(narrow, |row| row.flex_col())
            .when(!narrow, |row| row.items_center())
            .child(info.when(!narrow && event.is_some(), |el| {
                el.w(rems(16.)).max_w(relative(0.55)).flex_shrink_0()
            }))
            .child(
                div()
                    .id("pr-title")
                    .test_support()
                    .role(Role::Button)
                    .aria_label(hint.clone())
                    .cursor_pointer()
                    .min_w_0()
                    .when(!narrow, |el| el.flex_1())
                    .truncate()
                    .child(title)
                    .tooltip(move |w, cx| {
                        component::tooltip::Tooltip::new(hint.clone())
                            .max_w(rems(28.))
                            .build(w, cx)
                    })
                    .on_click(cx.listener(move |s, _, _, cx| {
                        s.change_bot_view(id, s.collapsed_run(id), cx);
                    })),
            )
            .when(personal, |row| {
                if self.collapsed_run(id) {
                    row.child(
                        status_chip("@YOU", Some(theme.warning), cx)
                            .when(narrow, |chip| chip.self_start())
                            .id("review-you")
                            .test_support(),
                    )
                } else {
                    row.child(
                        self.personal_review_button(id, id, cx)
                            .when(narrow, |chip| chip.self_start()),
                    )
                }
            })
    }
}
