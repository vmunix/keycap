//! Shared emoji browser and decoupled reaction dispatch.
mod catalog;
mod picker;
#[cfg(test)]
mod tests;

use super::*;
use crate::{actions::Action, chat::Request, timing::Sample, worker::Pending};
use std::collections::HashMap;

pub(super) use catalog::{COMMON, Emoji, exact, glyph, results_ranked};
pub(super) use picker::{Origin, Picker, smile_icon};

#[derive(Default)]
pub(super) struct Reactions {
    pending: HashMap<String, (u32, String, Pending)>,
    failed: HashMap<String, &'static str>,
}

impl Reactions {
    pub(super) fn has_pending(&self) -> bool {
        !self.pending.is_empty()
    }

    pub(super) fn failed(&self, id: &str) -> Option<&'static str> {
        self.failed.get(id).copied()
    }

    pub(super) fn clear_failure(&mut self, id: &str) {
        self.failed.remove(id);
    }

    #[cfg(test)]
    pub(super) fn pending_for(&self, id: &str) -> Option<(u32, &str)> {
        self.pending
            .get(id)
            .map(|(msg, code, _)| (*msg, code.as_str()))
    }
}

impl Inbox {
    pub(super) fn can_react(&self, id: &str) -> bool {
        matches!(
            self.status,
            Status::Ready {
                thread_offline: false
            }
        ) && !self.inbox_offline
            && self.selected.as_deref() == Some(id)
            && self.has_composer()
            && !self.reactions.pending.contains_key(id)
    }

    pub(super) fn reaction_target(&self, id: &str, target: u32) -> Option<&crate::chat::Message> {
        if !self.can_react(id) {
            return None;
        }
        self.chat(id)?
            .messages
            .iter()
            .find(|m| m.id == target && m.can_react())
    }

    pub(super) fn toggle_emoji(
        &mut self,
        id: &str,
        target: u32,
        code: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(msg) = self.reaction_target(id, target) else {
            return;
        };
        // Keybase toggles by exact key. Prefer our own spelling, then an existing chip.
        let key = msg
            .meta
            .reactions
            .iter()
            .filter(|(key, _)| glyph(key) == glyph(code))
            .max_by_key(|(_, users)| {
                self.username
                    .as_deref()
                    .is_some_and(|me| users.iter().any(|u| u.eq_ignore_ascii_case(me)))
            })
            .map_or(code, |(key, _)| key.as_str())
            .to_owned();
        self.send_reaction(id, target, key, window, cx);
    }

    pub(super) fn send_reaction(
        &mut self,
        id: &str,
        target: u32,
        key: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.can_react(id) {
            return;
        }
        if let Some(draft) = self.drafts.get_mut(id)
            && draft
                .target
                .as_ref()
                .is_some_and(|t| t.mode == actions::Mode::Choose)
        {
            draft.target = None;
        }
        self.reactions.failed.remove(id);
        let request = Request::Action {
            id: id.to_owned(),
            action: Action::React(target, key.clone()),
        };
        let sample = Sample::start(&request);
        let backend = self.backend.clone().expect("live reaction");
        let chat_id = id.to_owned();
        let task = Pending::start(
            cx,
            |tx| async move {
                let _ = tx.try_send(backend.request(request, sample).await);
            },
            |rx, cx| {
                cx.spawn_in(window, async move |this, cx| {
                    if let Ok((result, sample)) = rx.recv().await {
                        let _ = this.update_in(cx, |inbox, _, cx| {
                            inbox.reactions.pending.remove(&chat_id);
                            inbox.samples.extend(sample);
                            if let Err(reason) = result {
                                inbox.reactions.failed.insert(chat_id.clone(), reason);
                            }
                            inbox.reload(inbox.selected.as_ref() == Some(&chat_id), cx);
                            cx.notify();
                        });
                    }
                })
            },
        );
        self.reactions
            .pending
            .insert(id.to_owned(), (target, key, task));
        cx.notify();
    }
}
