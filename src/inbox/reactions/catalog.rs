//! Keybase reaction catalog, aliases, categories, and ranking.
use emojis::Group;
use std::{collections::HashMap, sync::LazyLock};

pub(in crate::inbox) const COMMON: &[&str] = &[
    ":+1:",
    ":heart:",
    ":eyes:",
    ":tada:",
    ":joy:",
    ":rocket:",
    ":raised_hands:",
    ":fire:",
    ":100:",
    ":pray:",
    ":thinking_face:",
    ":laughing:",
    ":sweat_smile:",
    ":clap:",
    ":wave:",
    ":-1:",
    ":grin:",
    ":blush:",
    ":wink:",
    ":heart_eyes:",
    ":sunglasses:",
    ":rolling_on_the_floor_laughing:",
    ":exploding_head:",
    ":saluting_face:",
    ":cry:",
    ":sob:",
    ":scream:",
    ":skull:",
    ":face_palm:",
    ":shrug:",
    ":ok_hand:",
    ":crossed_fingers:",
    ":handshake:",
    ":muscle:",
    ":heart_hands:",
    ":white_check_mark:",
    ":x:",
    ":bulb:",
    ":sparkles:",
    ":beers:",
];

pub(in crate::inbox) const CATEGORIES: &[(Option<Group>, &str, &str)] = &[
    (None, "⭐", "Frequently used"),
    (Some(Group::SmileysAndEmotion), "😀", "Smileys & emotion"),
    (Some(Group::PeopleAndBody), "👋", "People & body"),
    (Some(Group::AnimalsAndNature), "🐶", "Animals & nature"),
    (Some(Group::FoodAndDrink), "🍎", "Food & drink"),
    (Some(Group::TravelAndPlaces), "🚗", "Travel & places"),
    (Some(Group::Activities), "⚽", "Activities"),
    (Some(Group::Objects), "💡", "Objects"),
    (Some(Group::Symbols), "🔣", "Symbols"),
    (Some(Group::Flags), "🏁", "Flags"),
];

pub(in crate::inbox) struct Emoji {
    pub(in crate::inbox) code: &'static str,
    pub(in crate::inbox) glyph: &'static str,
    aliases: &'static str,
    keywords: String,
}

impl Emoji {
    pub(in crate::inbox) fn matching_name(&self, query: &str) -> &'static str {
        self.aliases
            .split_whitespace()
            .find(|name| name.starts_with(query))
            .unwrap_or(self.code)
    }

    // Search hints only. Keybase aliases and reaction keys still come from the service.
    fn phrases(&self) -> &'static [&'static str] {
        match self.code {
            ":joy:" => &["lol", "haha", "funny", "laugh", "tears of joy"],
            ":rolling_on_the_floor_laughing:" => &["lmao", "lmfao", "hilarious"],
            ":laughing:" => &["hehe", "laugh out loud"],
            ":sweat_smile:" => &["phew", "nervous", "awkward"],
            ":pray:" => &["thanks", "thank you", "thx", "ty", "please", "grateful"],
            ":raised_hands:" => &["yay", "hooray", "high five", "praise"],
            ":clap:" => &["applause", "bravo", "well done", "nice work"],
            ":tada:" => &[
                "congrats",
                "congratulations",
                "celebrate",
                "party",
                "woohoo",
            ],
            ":+1:" => &["yes", "yep", "agree", "like", "lgtm", "sounds good"],
            ":-1:" => &["no", "nope", "disagree", "dislike"],
            ":white_check_mark:" => &["check", "done", "approved", "fixed", "complete"],
            ":x:" => &["wrong", "reject", "cancel"],
            ":rocket:" => &["ship it", "shipit", "launch", "deploy"],
            ":eyes:" => &["looking", "watching", "seen", "reviewing"],
            ":saluting_face:" => &["ack", "on it", "got it", "salute"],
            ":handshake:" => &["deal", "agreed"],
            ":heart:" => &["love", "red heart"],
            ":heart_hands:" => &["appreciate", "gratitude"],
            ":hugging_face:" => &["hug", "support"],
            ":wave:" => &["hi", "hello", "bye"],
            ":cry:" => &["sad", "tear"],
            ":sob:" => &["crying", "bawling"],
            ":exploding_head:" => &["mind blown", "mindblown", "wow"],
            ":thinking_face:" => &["hmm", "wonder", "ponder"],
            ":face_palm:" => &["oops", "doh", "smh"],
            ":shrug:" => &["idk", "dunno", "no idea"],
            ":fire:" => &["hot", "lit", "awesome"],
            ":bulb:" => &["idea", "lightbulb"],
            ":beers:" => &["cheers"],
            ":crossed_fingers:" => &["good luck", "hope"],
            _ => &[],
        }
    }

    fn rank(&self, query: &str) -> Option<(u8, usize)> {
        if self.glyph == query {
            return Some((0, 0));
        }
        let names = self
            .keywords
            .split(':')
            .map(str::trim)
            .filter(|name| name.contains(query))
            .map(|name| {
                let rank = if name == query {
                    0
                } else if name.starts_with(query) {
                    2
                } else {
                    4
                };
                (rank, name.len())
            });
        let hints = self
            .phrases()
            .iter()
            .copied()
            .filter(|hint| hint.starts_with(query))
            .map(|hint| (if hint == query { 1 } else { 3 }, hint.len()));
        names.chain(hints).min().or_else(|| {
            query
                .split_whitespace()
                .all(|word| self.keywords.contains(word))
                .then_some((5, self.keywords.len()))
        })
    }
}

pub(in crate::inbox) static CATALOG: LazyLock<Vec<Emoji>> = LazyLock::new(|| {
    include_str!(concat!(env!("OUT_DIR"), "/emoji.tsv"))
        .lines()
        .map(|line| {
            let mut fields = line.split('\t');
            let code = fields.next().unwrap();
            let glyph = fields.next().unwrap();
            let aliases = fields.next().unwrap();
            Emoji {
                code,
                glyph,
                aliases,
                keywords: aliases.replace('_', " ").to_lowercase(),
            }
        })
        .collect()
});

static LOOKUP: LazyLock<HashMap<&str, &Emoji>> = LazyLock::new(|| {
    CATALOG
        .iter()
        .flat_map(|e| {
            e.aliases
                .split_whitespace()
                .chain([e.glyph])
                .map(move |name| (name, e))
        })
        .collect()
});

pub(in crate::inbox) fn glyph(code: &str) -> &str {
    LOOKUP.get(code).map_or(code, |e| e.glyph)
}

pub(in crate::inbox) fn exact(code: &str) -> Option<&'static Emoji> {
    let lower = code.to_ascii_lowercase();
    LOOKUP
        .get(lower.as_str())
        .copied()
        .filter(|e| !e.code.starts_with(":skin-tone-"))
}

pub(in crate::inbox) fn browse(group: Option<Group>, frequent: &[String]) -> Vec<&'static Emoji> {
    if let Some(group) = group {
        // Unicode supplies the order. Only offer Keybase reactions.
        return group
            .emojis()
            .filter_map(|emoji| {
                let key = match emoji.as_str() {
                    "Ⓜ️" => ":m:", // Keybase uses a lowercase circled m.
                    glyph => glyph,
                };
                LOOKUP.get(key).copied()
            })
            .collect();
    }
    let mut choices = Vec::new();
    for code in frequent
        .iter()
        .map(String::as_str)
        .chain(COMMON.iter().copied())
    {
        if let Some(&emoji) = LOOKUP.get(code)
            && !emoji.code.starts_with(":skin-tone-")
            && !choices.iter().any(|e: &&Emoji| e.code == emoji.code)
        {
            choices.push(emoji);
            if choices.len() == COMMON.len() {
                break;
            }
        }
    }
    choices
}

pub(in crate::inbox) fn results(query: &str) -> Vec<&'static Emoji> {
    results_ranked(query, &[])
}

pub(in crate::inbox) fn results_ranked(query: &str, frequent: &[String]) -> Vec<&'static Emoji> {
    let query = query
        .trim()
        .trim_matches(':')
        .to_lowercase()
        .replace('_', " ")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    let available = CATALOG
        .iter()
        .filter(|e| !e.code.starts_with(":skin-tone-"));
    let mut matches = available
        .filter_map(|e| e.rank(&query).map(|rank| (rank, e)))
        .collect::<Vec<_>>();
    if frequent.is_empty() {
        matches.sort_by_key(|(rank, _)| *rank);
    } else {
        let freq_pos = |e: &Emoji| {
            frequent
                .iter()
                .position(|code| LOOKUP.get(code.as_str()).is_some_and(|f| f.code == e.code))
        };
        matches.sort_by_key(|(rank, e)| {
            let freq = freq_pos(e);
            // Keep exact shortcode hits ahead; boost frequent reactions among partial hits.
            (
                rank.0 != 0,
                freq.is_none(),
                freq.unwrap_or(usize::MAX),
                *rank,
            )
        });
    }
    matches.into_iter().map(|(_, e)| e).collect()
}
