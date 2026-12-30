//! Interpret routine GitHub notifications locally. An event describes the
//! last update in this run, not the current state on GitHub.
use crate::{chat::Message, media::Preview};
use std::collections::{HashMap, HashSet};

#[derive(Debug, PartialEq, Eq)]
pub(super) struct Pull {
    pub repo: String,
    pub number: String,
    pub action: &'static str,
    pub title: String,
    pub actor: String,
    pub events: usize,
}

impl Pull {
    pub fn reference(&self) -> String {
        format!("{}#{}", self.repo.rsplit('/').next().unwrap(), self.number)
    }

    pub fn url(&self) -> String {
        format!("https://github.com/{}/pull/{}", self.repo, self.number)
    }

    fn parse(body: &str, repo: &str, number: &str) -> Option<Self> {
        let (head, title) = body.trim().split_once(": ")?;
        let (event, actor) = head.rsplit_once(" by ")?;
        let (reference, action) = event.rsplit_once(' ')?;
        let action = match action {
            "opened" => "opened",
            "merged" => "merged",
            "closed" => "closed",
            "reopened" => "reopened",
            "updated" => "updated",
            _ => return None,
        };
        let reference = reference
            .trim_start_matches([
                '○', '◯', '⭘', '⭕', '✓', '✔', '×', '✗', '↻', '●', '⚪', '✅', '❌', '\u{fe0f}',
            ])
            .trim();
        let short = repo.rsplit('/').next()?;
        if actor.is_empty()
            || actor.contains(char::is_whitespace)
            || title.trim().is_empty()
            || !(reference.eq_ignore_ascii_case(&format!("{short}#{number}"))
                || reference.eq_ignore_ascii_case(&format!("{repo}#{number}")))
        {
            return None;
        }
        Some(Self {
            repo: repo.to_owned(),
            number: number.to_owned(),
            action,
            title: crate::actions::attention_preview(title),
            actor: actor.to_owned(),
            events: 1,
        })
    }
}

#[derive(Default)]
pub(super) struct Summary {
    pub linked: usize,
    // The last occurrence keeps its chronological slot. Unrecognized posts
    // keep their own slot and always have a path to the original message.
    pub rows: HashMap<u32, Option<Pull>>,
}

impl Summary {
    pub fn new(messages: &[Message]) -> Self {
        let mut links = HashSet::new();
        let mut latest = HashMap::new();
        let mut result = Self::default();
        for msg in messages.iter().rev() {
            let mut event = None;
            if msg.body.contains("/pull/") {
                for link in crate::content::links(&msg.body, "") {
                    if link.url.path_segments().and_then(|mut p| p.nth(2)) != Some("pull") {
                        continue;
                    }
                    let Some(Preview::GitHub(api)) = Preview::from_url(link.url) else {
                        continue;
                    };
                    let key = api.as_str().to_ascii_lowercase();
                    links.insert(key.clone());
                    if msg.body[link.range.end..].trim().is_empty() {
                        let (repo, number) = Preview::github_reference(&api);
                        if let Some(pull) = Pull::parse(&msg.body[..link.range.start], repo, number)
                        {
                            event = Some((key, pull));
                        }
                    }
                }
            }
            if let Some((key, pull)) = event {
                if let Some(id) = latest.get(&key) {
                    if let Some(Some(row)) = result.rows.get_mut(id) {
                        row.events += 1;
                    }
                } else {
                    latest.insert(key, msg.id);
                    result.rows.insert(msg.id, Some(pull));
                }
            } else {
                result.rows.insert(msg.id, None);
            }
        }
        result.linked = links.len();
        result
    }

    pub fn outcomes(&self) -> String {
        let mut parts = Vec::new();
        for action in ["merged", "opened", "closed", "reopened", "updated"] {
            let count = self
                .rows
                .values()
                .flatten()
                .filter(|p| p.action == action)
                .count();
            if count > 0 {
                parts.push(format!("{count} {action}"));
            }
        }
        let other = self.rows.values().filter(|row| row.is_none()).count();
        if other > 0 && !parts.is_empty() {
            parts.push(format!("{other} other"));
        }
        parts.join(" · ")
    }
}

#[cfg(test)]
mod tests {
    use super::{Message, Summary};

    fn post(id: u32, text: &str) -> Message {
        Message {
            id,
            body: text.into(),
            ..Default::default()
        }
    }

    #[test]
    fn latest_event_per_repository_counts_once_and_keeps_the_title() {
        let result = Summary::new(&[
            post(
                1,
                "○ app#9 opened by jun: Draft\nhttps://github.com/team/app/pull/9",
            ),
            post(
                2,
                "× app#9 closed by deps[bot]: Old build https://github.com/other/app/pull/9",
            ),
            post(
                3,
                "✓ app#9 merged by mo: Build: cache targets\nhttps://github.com/Team/app/pull/9#event-7",
            ),
            post(
                4,
                "○ app#10 opened by jun: Next change https://github.com/team/app/pull/10",
            ),
            post(5, "deployment started"),
        ]);
        assert_eq!(result.linked, 3);
        assert_eq!(
            result.outcomes(),
            "1 merged · 1 opened · 1 closed · 1 other"
        );
        assert!(!result.rows.contains_key(&1));
        let merged = result.rows[&3].as_ref().unwrap();
        assert_eq!(merged.events, 2);
        assert_eq!(merged.title, "Build: cache targets");
        assert_eq!(merged.actor, "mo");
        assert_eq!(merged.url(), "https://github.com/Team/app/pull/9");
        assert!(result.rows[&5].is_none());
    }

    #[test]
    fn unmatched_events_stay_available_without_a_guessed_outcome() {
        let posts = [
            post(
                1,
                "✓ app#4 merged by mo: Update https://github.com/team/app/pull/5",
            ),
            post(
                2,
                "✓ app#4 merged by mo: Update https://github.com.example/team/app/pull/4",
            ),
            post(
                3,
                "✓ app#4 merged by mo: Update https://github.com/team/app/issues/4",
            ),
            post(
                4,
                "app#5 mentioned by mo: Check https://github.com/team/app/pull/5",
            ),
        ];
        let result = Summary::new(&posts);
        assert_eq!(result.linked, 1);
        assert!(result.outcomes().is_empty());
        assert_eq!(result.rows.len(), posts.len());
    }
}
