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
    pub events: Vec<u32>,
    automated: bool,
    pub reviewers: Vec<String>,
    pub dependency_group: Vec<u32>,
}

impl Pull {
    pub fn name(&self) -> &str {
        self.repo.rsplit('/').next().unwrap()
    }

    pub fn reference(&self) -> String {
        format!("{}#{}", self.name(), self.number)
    }

    pub fn dependency(&self) -> bool {
        self.reviewers.is_empty() && self.automated
    }

    pub fn requested_from(&self, me: &str) -> bool {
        self.reviewers
            .iter()
            .any(|name| name.eq_ignore_ascii_case(me))
    }

    pub fn url(&self) -> String {
        format!("https://github.com/{}/pull/{}", self.repo, self.number)
    }

    fn parse(body: &str, repo: &str, number: &str) -> Option<Self> {
        let (head, title) = body.trim().split_once(": ")?;
        let (event, actor) = head.rsplit_once(" by ")?;
        let (reference, action, reviewers) =
            if let Some((reference, name)) = event.split_once(" review requested from ") {
                let name = name.strip_prefix('@').unwrap_or(name);
                if name.is_empty()
                    || !name
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
                {
                    return None;
                }
                (reference, "review", vec![name.to_ascii_lowercase()])
            } else {
                let (reference, action) = event.rsplit_once(' ')?;
                let action = match action {
                    "opened" => "opened",
                    "merged" => "merged",
                    "closed" => "closed",
                    "reopened" => "reopened",
                    "updated" => "updated",
                    _ => return None,
                };
                (reference, action, Vec::new())
            };
        let reference = reference
            .trim_start_matches([
                '?', '❓', '○', '◯', '⭘', '⭕', '✓', '✔', '×', '✗', '↻', '●', '⚪', '✅', '❌',
                '\u{fe0f}',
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
            events: Vec::new(),
            automated: ["dependabot[bot]", "renovate[bot]"]
                .iter()
                .any(|bot| actor.eq_ignore_ascii_case(bot)),
            reviewers,
            dependency_group: Vec::new(),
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
        let mut resolved = HashSet::new();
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
            if let Some((key, mut pull)) = event {
                // Walking backwards, a close or merge ends the current set
                // of requests. Ordinary updates retain the reviewers.
                if matches!(pull.action, "closed" | "merged") {
                    resolved.insert(key.clone());
                }
                if let Some(id) = latest.get(&key) {
                    if let Some(Some(row)) = result.rows.get_mut(id) {
                        row.events.push(msg.id);
                        if pull.action == "opened" {
                            row.automated = pull.automated;
                        }
                        if pull.action == "review" && !resolved.contains(&key) {
                            for name in pull.reviewers {
                                if !row.reviewers.contains(&name) {
                                    row.reviewers.push(name);
                                }
                            }
                        }
                    }
                } else {
                    pull.events.push(msg.id);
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

    // Group adjacent rows after resolving repeated events for the same PR.
    // Keep the last slot when folded so the read marker stays on the tail.
    pub fn group_dependencies(&mut self, messages: &[Message], expanded: &HashSet<u32>) {
        let mut group = Vec::new();
        for msg in messages {
            match self.rows.get(&msg.id) {
                None => continue,
                Some(Some(pr)) if pr.dependency() => group.push(msg.id),
                _ => self.finish_group(&mut group, expanded),
            }
        }
        self.finish_group(&mut group, expanded);
    }

    fn finish_group(&mut self, group: &mut Vec<u32>, expanded: &HashSet<u32>) {
        if group.len() < 2 {
            group.clear();
            return;
        }
        let open = group.iter().any(|id| {
            self.rows[id]
                .as_ref()
                .is_some_and(|pr| pr.events.iter().any(|event| expanded.contains(event)))
        });
        let leader = if open {
            group[0]
        } else {
            let (last, rest) = group.split_last().unwrap();
            for id in rest {
                self.rows.remove(id);
            }
            *last
        };
        self.rows
            .get_mut(&leader)
            .unwrap()
            .as_mut()
            .unwrap()
            .dependency_group = std::mem::take(group);
    }

    pub fn requests_review(&self, me: &str) -> bool {
        self.rows.values().flatten().any(|pr| pr.requested_from(me))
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
        let reviews = self
            .rows
            .values()
            .flatten()
            .filter(|p| p.action == "review")
            .count();
        if reviews > 0 {
            parts.push(format!("{reviews} for review"));
        }
        let other = self.rows.values().filter(|row| row.is_none()).count();
        if other > 0 && !parts.is_empty() {
            parts.push(format!("{other} other"));
        }
        parts.join(" · ")
    }
}

pub(in crate::inbox) fn review_for(msg: &Message, me: &str) -> bool {
    msg.body.contains(" review requested from ")
        && Summary::new(std::slice::from_ref(msg)).requests_review(me)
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
        assert_eq!(merged.events.len(), 2);
        assert_eq!(merged.title, "Build: cache targets");
        assert_eq!(merged.actor, "mo");
        assert_eq!(merged.url(), "https://github.com/Team/app/pull/9");
        assert!(result.rows[&5].is_none());
    }

    #[test]
    fn review_requests_keep_each_recipient_on_one_row() {
        let mut messages = vec![
            post(
                1,
                "? app#4 review requested from @Jo by kai: Cache\nhttps://github.com/team/app/pull/4",
            ),
            post(
                2,
                "? app#4 review requested from sam by kai: Cache\nhttps://github.com/team/app/pull/4",
            ),
        ];
        let summary = Summary::new(&messages);
        assert_eq!(summary.outcomes(), "1 for review");
        assert!(summary.requests_review("jo"));
        assert!(summary.requests_review("SAM"));
        assert!(!summary.requests_review("kai"));
        assert_eq!(summary.rows[&2].as_ref().unwrap().events.len(), 2);
        messages.push(post(
            3,
            "app#4 updated by mo: Cache\nhttps://github.com/team/app/pull/4",
        ));
        assert!(Summary::new(&messages).requests_review("jo"));
        messages.push(post(
            4,
            "✓ app#4 merged by mo: Cache\nhttps://github.com/team/app/pull/4",
        ));
        let summary = Summary::new(&messages);
        assert_eq!(summary.outcomes(), "1 merged");
        assert!(!summary.requests_review("jo"));
        messages.push(post(
            5,
            "? app#4 review requested from sam by kai: Cache\nhttps://github.com/team/app/pull/4",
        ));
        let summary = Summary::new(&messages);
        assert!(summary.requests_review("sam"));
        assert!(!summary.requests_review("jo"));
    }

    #[test]
    fn updating_every_dependency_preserves_an_open_group() {
        let messages = [
            post(
                1,
                "app#1 opened by dependabot[bot]: Tool https://github.com/team/app/pull/1",
            ),
            post(
                2,
                "app#2 opened by renovate[bot]: Fix https://github.com/team/app/pull/2",
            ),
            post(
                3,
                "app#1 merged by kai: Tool https://github.com/team/app/pull/1",
            ),
            post(
                4,
                "app#2 closed by renovate[bot]: Fix https://github.com/team/app/pull/2",
            ),
        ];
        let mut summary = Summary::new(&messages);
        summary.group_dependencies(&messages, &[1, 2].into());
        assert_eq!(summary.rows[&3].as_ref().unwrap().dependency_group, [3, 4]);
        assert!(summary.rows.contains_key(&4));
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
