//! Interpret routine GitHub and Linear notifications locally. Each row shows
//! the last update in this run. Remote state can change independently.
use crate::{chat::Message, media::Preview};
use std::collections::{HashMap, HashSet};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(in crate::inbox) enum Automation {
    Dependencies,
    AutoUpdate,
}

impl Automation {
    pub fn tag(self) -> &'static str {
        match self {
            Self::Dependencies => "DEPS",
            Self::AutoUpdate => "AUTO",
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Source {
    GitHub { repo: String, number: String },
    Linear { workspace: String, issue: String },
}

#[derive(Debug, PartialEq, Eq)]
pub(super) struct Update {
    source: Source,
    pub action: &'static str,
    pub title: String,
    pub actor: String,
    pub events: Vec<u32>,
    dependency_bot: bool,
    pub reviewers: Vec<String>,
    pub automation_group: Vec<u32>,
}

impl Update {
    pub fn single(msg: &Message) -> Option<Self> {
        Summary::new(std::slice::from_ref(msg))
            .rows
            .remove(&msg.id)
            .flatten()
    }

    pub fn label_parts(&self) -> (&str, String) {
        match &self.source {
            Source::GitHub { repo, number } => {
                (repo.rsplit('/').next().unwrap(), format!("#{number}"))
            }
            Source::Linear { issue, .. } => {
                let (key, number) = issue.rsplit_once('-').unwrap();
                (key, format!("-{number}"))
            }
        }
    }

    pub fn automation(&self) -> Option<Automation> {
        if !self.reviewers.is_empty() || !matches!(self.source, Source::GitHub { .. }) {
            return None;
        }
        if self.dependency_bot {
            return Some(Automation::Dependencies);
        }
        // Match the complete generated title, including the revision.
        let (component, revision) = self
            .title
            .strip_prefix("Auto-update ")?
            .split_once(" to ")?;
        (!component.is_empty()
            && component
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._-/".contains(&b))
            && (7..=40).contains(&revision.len())
            && revision.bytes().all(|b| b.is_ascii_hexdigit()))
        .then_some(Automation::AutoUpdate)
    }

    pub fn requested_from(&self, me: &str) -> bool {
        self.reviewers
            .iter()
            .any(|name| name.eq_ignore_ascii_case(me))
    }

    pub fn url(&self) -> String {
        match &self.source {
            Source::GitHub { repo, number } => format!("https://github.com/{repo}/pull/{number}"),
            Source::Linear { workspace, issue } => {
                format!("https://linear.app/{workspace}/issue/{issue}")
            }
        }
    }

    fn action(name: &str) -> Option<&'static str> {
        ["opened", "closed", "reopened", "updated"]
            .into_iter()
            .find(|&a| a == name)
    }

    fn linear(body: &str, workspace: String, issue: String) -> Option<Self> {
        let issue = issue.to_ascii_uppercase();
        let (key, number) = issue.rsplit_once('-')?;
        let (head, title) = body.trim().split_once(": ")?;
        let (reference, action) = head.rsplit_once(' ')?;
        if key.is_empty()
            || number.is_empty()
            || !number.bytes().all(|b| b.is_ascii_digit())
            || !reference
                .trim_start_matches(['○', '◯', '✓', '×', '↻', ' '])
                .eq_ignore_ascii_case(&issue)
            || title.trim().is_empty()
        {
            return None;
        }
        let action = Self::action(action)?;
        Some(Self {
            source: Source::Linear { workspace, issue },
            action,
            title: crate::actions::attention_preview(title),
            actor: String::new(),
            events: Vec::new(),
            dependency_bot: false,
            reviewers: Vec::new(),
            automation_group: Vec::new(),
        })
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
                let action = if action == "merged" {
                    "merged"
                } else {
                    Self::action(action)?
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
            source: Source::GitHub {
                repo: repo.to_owned(),
                number: number.to_owned(),
            },
            action,
            title: crate::actions::attention_preview(title),
            actor: actor.to_owned(),
            events: Vec::new(),
            dependency_bot: ["dependabot[bot]", "renovate[bot]"]
                .iter()
                .any(|bot| actor.eq_ignore_ascii_case(bot)),
            reviewers,
            automation_group: Vec::new(),
        })
    }
}

#[derive(Default)]
pub(super) struct Summary {
    pub linked: usize,
    // The last occurrence keeps its chronological slot. Unrecognized posts
    // keep their own slot and always have a path to the original message.
    pub rows: HashMap<u32, Option<Update>>,
}

impl Summary {
    pub fn new(messages: &[Message]) -> Self {
        let mut links = HashSet::new();
        let mut latest = HashMap::new();
        let mut resolved = HashSet::new();
        let mut result = Self::default();
        for msg in messages.iter().rev() {
            let mut event = None;
            if msg.body.contains("/pull/") || msg.body.contains("/issue/") {
                for link in crate::content::links(&msg.body, "") {
                    let last = msg.body[link.range.end..].trim().is_empty();
                    let text = &msg.body[..link.range.start];
                    let is_pull =
                        link.url.path_segments().and_then(|mut p| p.nth(2)) == Some("pull");
                    match Preview::from_url(link.url) {
                        Some(Preview::GitHub(api)) if is_pull => {
                            let key = api.as_str().to_ascii_lowercase();
                            links.insert(key.clone());
                            if last {
                                let (repo, number) = Preview::github_reference(&api);
                                event = Update::parse(text, repo, number).map(|pr| (key, pr));
                            }
                        }
                        Some(Preview::Linear { workspace, issue }) if last => {
                            event = Update::linear(text, workspace, issue)
                                .map(|item| (item.url(), item));
                        }
                        _ => {}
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
                            row.dependency_bot = pull.dependency_bot;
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
    pub fn group_automation(&mut self, messages: &[Message], expanded: &HashSet<u32>) {
        let mut group = Vec::new();
        let mut previous = None;
        for msg in messages {
            let Some(row) = self.rows.get(&msg.id) else {
                continue;
            };
            let kind = row.as_ref().and_then(Update::automation);
            if kind != previous {
                self.finish_group(&mut group, expanded);
                previous = kind;
            }
            if kind.is_some() {
                group.push(msg.id);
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
            .automation_group = std::mem::take(group);
    }

    pub fn review_target(&self, me: &str) -> Option<u32> {
        self.rows
            .iter()
            .filter(|(_, row)| row.as_ref().is_some_and(|pr| pr.requested_from(me)))
            .map(|(&id, _)| id)
            .min()
    }

    pub fn outcomes(&self) -> Vec<String> {
        let mut parts = Vec::new();
        let issues = self
            .rows
            .values()
            .flatten()
            .filter(|p| matches!(p.source, Source::Linear { .. }))
            .count();
        for action in ["merged", "opened", "closed", "reopened", "updated"] {
            let count = self
                .rows
                .values()
                .flatten()
                .filter(|p| matches!(p.source, Source::GitHub { .. }) && p.action == action)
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
        if issues > 0 {
            parts.push(format!(
                "{issues} issue{}",
                if issues == 1 { "" } else { "s" }
            ));
        }
        let other = self.rows.values().filter(|row| row.is_none()).count();
        if other > 0 && !parts.is_empty() {
            parts.push(format!("{other} other"));
        }
        parts
    }
}

pub(in crate::inbox) fn review_for(msg: &Message, me: &str) -> bool {
    msg.body.contains(" review requested from ")
        && Summary::new(std::slice::from_ref(msg))
            .review_target(me)
            .is_some()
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
    fn linear_rows_require_matching_keys_and_keep_workspaces_separate() {
        let summary = Summary::new(&[
            post(
                1,
                "○ UX-42 opened: Title https://linear.app/demo/issue/ux-42/title",
            ),
            post(
                2,
                "UX-42 updated: New: title\nhttps://linear.app/demo/issue/UX-42/new-title",
            ),
            post(
                3,
                "UX-42 opened: Different https://linear.app/other/issue/UX-42",
            ),
            post(
                4,
                "UX-42 closed: Wrong key https://linear.app/demo/issue/UX-99",
            ),
            post(
                5,
                "UX-42 opened: Lookalike https://linear.app.example/demo/issue/UX-42",
            ),
        ]);
        assert_eq!(summary.linked, 0);
        assert_eq!(summary.outcomes().join(" · "), "2 issues · 2 other");
        assert!(!summary.rows.contains_key(&1));
        let issue = summary.rows[&2].as_ref().unwrap();
        assert_eq!(issue.events, [2, 1]);
        assert_eq!(issue.title, "New: title");
        assert_eq!(issue.url(), "https://linear.app/demo/issue/UX-42");
        assert!(summary.rows[&4].is_none() && summary.rows[&5].is_none());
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
            result.outcomes().join(" · "),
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
        assert_eq!(summary.outcomes().join(" · "), "1 for review");
        assert_eq!(summary.review_target("jo"), Some(2));
        assert!(summary.review_target("SAM").is_some());
        assert!(summary.review_target("kai").is_none());
        assert_eq!(summary.rows[&2].as_ref().unwrap().events.len(), 2);
        messages.push(post(
            3,
            "app#4 updated by mo: Cache\nhttps://github.com/team/app/pull/4",
        ));
        assert!(Summary::new(&messages).review_target("jo").is_some());
        messages.push(post(
            4,
            "✓ app#4 merged by mo: Cache\nhttps://github.com/team/app/pull/4",
        ));
        let summary = Summary::new(&messages);
        assert_eq!(summary.outcomes().join(" · "), "1 merged");
        assert!(summary.review_target("jo").is_none());
        messages.push(post(
            5,
            "? app#4 review requested from sam by kai: Cache\nhttps://github.com/team/app/pull/4",
        ));
        let summary = Summary::new(&messages);
        assert_eq!(summary.review_target("sam"), Some(5));
        assert!(summary.review_target("jo").is_none());
    }

    #[test]
    fn group_only_adjacent_generated_titles_and_keep_reviews_visible() {
        let messages = [
            "opened by sam: Auto-update client to abc1234",
            "merged by jo: Auto-update client-js to abc1234",
            "merged by sam: Auto-update service to bcd2345",
            "opened by dependabot[bot]: Update packages",
            "opened by renovate[bot]: Update tooling",
            "review requested from jo by sam: Auto-update client to abc1234",
            "opened by sam: Auto-update docs to improve clarity",
            "opened by sam: Auto-update client to abc1234 with fixes",
            "opened by sam: Auto-update client to abc1234",
        ]
        .into_iter()
        .enumerate()
        .map(|(i, text)| {
            let n = i as u32 + 1;
            post(
                n,
                &format!("app#{n} {text}\nhttps://github.com/demo/app/pull/{n}"),
            )
        })
        .collect::<Vec<_>>();
        let mut summary = Summary::new(&messages);
        summary.group_automation(&messages, &Default::default());
        assert_eq!(summary.rows.len(), 6);
        assert_eq!(
            summary.rows[&3].as_ref().unwrap().automation_group,
            [1, 2, 3]
        );
        assert_eq!(summary.rows[&5].as_ref().unwrap().automation_group, [4, 5]);
        assert_eq!(summary.review_target("jo"), Some(6));
        for id in 6..=8 {
            assert!(summary.rows[&id].as_ref().unwrap().automation().is_none());
        }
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
        summary.group_automation(&messages, &[1, 2].into());
        assert_eq!(summary.rows[&3].as_ref().unwrap().automation_group, [3, 4]);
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
