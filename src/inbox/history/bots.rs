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
                        if !expanded(first) {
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
                        for msg in &chat.messages[start..end] {
                            runs.insert(msg.id, start..end);
                            if msg.id != first.id && !expanded(first) {
                                hidden.insert(msg.id);
                            }
                        }
                    }
                    start = end;
                }
            }
        }
        if hidden != self.timeline.hidden_bots || runs != self.timeline.bot_runs {
            self.timeline.hidden_bots = hidden;
            self.timeline.bot_runs = runs;
            self.history.remeasure();
        }
        let Some(chat) = chat else { return };
        // Collapsing a search hit or restoring a position can leave the
        // viewport anchored to a zero-height member inside the new group.
        if !self.timeline.bot_runs.is_empty() && !self.history.is_following_tail() {
            let top = self.history.logical_scroll_top().item_ix;
            if let Some(msg) = chat.messages.get(top)
                && self.timeline.hidden_bots.contains(&msg.id)
                && let Some(run) = self.timeline.bot_runs.get(&msg.id)
            {
                self.history.scroll_to(ListOffset {
                    item_ix: run.start,
                    offset_in_item: px(0.),
                });
            }
        }
        if let Some(id) = self.timeline.cursor
            && self.timeline.hidden_bots.contains(&id)
        {
            self.timeline.cursor = self
                .timeline
                .bot_runs
                .get(&id)
                .map(|r| chat.messages[r.start].id);
        }
    }
}

pub(super) fn summary(messages: &[Message]) -> String {
    let mut pulls = HashSet::new();
    for msg in messages {
        if msg.body.contains("/pull/") {
            for link in crate::content::links(&msg.body, "") {
                if link.url.path_segments().and_then(|mut p| p.nth(2)) == Some("pull")
                    && let Some(crate::media::Preview::GitHub(api)) =
                        crate::media::Preview::from_url(link.url)
                {
                    pulls.insert(api.as_str().to_ascii_lowercase());
                }
            }
        }
    }
    let mut label = format!("{} updates", messages.len());
    match pulls.len() {
        0 => {}
        1 => label.push_str(" · 1 PR"),
        n => label.push_str(&format!(" · {n} PRs")),
    }
    let last = messages.last().unwrap();
    format!(
        "{label} · {}",
        crate::actions::attention_preview(&last.body)
    )
}
