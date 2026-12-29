//! Complete `:shortcode`, `@mention`, and `#channel` at the caret without
//! taking focus from the draft.
use super::{Draft, Inbox};
use crate::{
    chat::ChatKind,
    inbox::reactions::{self, Emoji},
};
use gpui_kit::{
    component::{
        ActiveTheme, ElementExt,
        input::{Enter, Escape, IndentInline, MoveDown, MoveUp, TextareaState},
    },
    prelude::*,
    *,
};
use std::ops::Range;

#[derive(Clone)]
enum Choice {
    Custom(crate::actions::CustomEmoji),
    Emoji {
        emoji: &'static Emoji,
        label: &'static str,
    },
    Mention {
        name: String,
        detail: Option<&'static str>,
    },
    Channel {
        name: String,
    },
}

impl Choice {
    fn key(&self) -> String {
        match self {
            Self::Emoji { emoji, .. } => emoji.code.to_owned(),
            Self::Custom(e) => format!(":{}:", e.alias),
            Self::Mention { name, .. } => format!("@{name}"),
            Self::Channel { name } => format!("#{name}"),
        }
    }

    fn label(&self) -> String {
        match self {
            Self::Emoji { label, .. } => (*label).to_owned(),
            Self::Custom(e) => format!(":{}:", e.alias),
            Self::Mention { name, .. } => format!("@{name}"),
            Self::Channel { name } => format!("#{name}"),
        }
    }

    fn replacement(&self) -> String {
        match self {
            Self::Emoji { emoji, .. } => emoji.glyph.to_owned(),
            Self::Custom(e) => format!(":{}:", e.alias),
            Self::Mention { name, .. } => format!("@{name} "),
            Self::Channel { name } => format!("#{name} "),
        }
    }
}

pub(super) struct Completion {
    range: Range<usize>,
    choices: Vec<Choice>,
    index: usize,
}

fn boundary_ok(prefix: &str) -> bool {
    prefix
        .chars()
        .next_back()
        .is_none_or(|c| c.is_whitespace() || "([{".contains(c))
        && prefix.matches('`').count().is_multiple_of(2)
}

// Only start a shortcode at a word boundary. Leave times, URLs and :: paths alone.
pub(super) fn shortcode(text: &str, cursor: usize) -> Option<Range<usize>> {
    let (before, after) = text.split_at(cursor);
    let name_char = |c: char| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '+' | '#');
    let (prefix, query) = before.rsplit_once(':')?;
    // Keep one-character emoticons such as :D and :P literal.
    if query.len() < 2
        || !query.chars().all(name_char)
        || after.starts_with(|c| name_char(c) || c == ':')
        || !query.bytes().any(|b| b.is_ascii_alphanumeric())
        || !boundary_ok(prefix)
    {
        return None;
    }
    Some(prefix.len()..cursor)
}

/// Match a closed `:shortcode:` immediately before `cursor` for auto-conversion.
pub(super) fn closed_shortcode(text: &str, cursor: usize) -> Option<(Range<usize>, &'static str)> {
    let (before, after) = text.split_at(cursor);
    let inner = before.strip_suffix(':')?;
    let name_char = |c: char| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '+');
    if after.starts_with(|c| name_char(c) || c == ':') {
        return None;
    }
    let (prefix, query) = inner.rsplit_once(':')?;
    if query.len() < 2
        || !query.chars().all(name_char)
        || !query.bytes().any(|b| b.is_ascii_alphanumeric())
        || !boundary_ok(prefix)
    {
        return None;
    }
    let range = prefix.len()..cursor;
    let emoji = reactions::exact(&text[range.clone()])?;
    Some((range, emoji.glyph))
}

fn mention_trigger(text: &str, cursor: usize) -> Option<(Range<usize>, &str)> {
    let (before, after) = text.split_at(cursor);
    let name_char = |c: char| c.is_ascii_alphanumeric() || c == '_';
    if after.starts_with(name_char) {
        return None;
    }
    let (prefix, query) = before.rsplit_once('@')?;
    if !query.chars().all(name_char) || !boundary_ok(prefix) {
        return None;
    }
    Some((prefix.len()..cursor, query))
}

fn channel_trigger(text: &str, cursor: usize) -> Option<(Range<usize>, &str)> {
    let (before, after) = text.split_at(cursor);
    let name_char = |c: char| c.is_ascii_alphanumeric() || matches!(c, '_' | '-');
    if after.starts_with(name_char) {
        return None;
    }
    let (prefix, query) = before.rsplit_once('#')?;
    if !query.chars().all(name_char) || !boundary_ok(prefix) {
        return None;
    }
    Some((prefix.len()..cursor, query))
}

fn mention_choices(inbox: &Inbox, chat_id: &str, query: &str) -> Vec<Choice> {
    let Some(chat) = inbox.chat(chat_id) else {
        return Vec::new();
    };
    let me = inbox.username.as_deref();
    let q = query.to_ascii_lowercase();
    let mut seen: Vec<(String, Option<&'static str>)> = Vec::new();
    let mut push_name = |raw: &str, detail: Option<&'static str>| {
        let Some(trimmed) = raw.split_whitespace().next() else {
            return;
        };
        if trimmed.is_empty()
            || trimmed.eq_ignore_ascii_case("keybase")
            || !trimmed
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_')
            || me.is_some_and(|me| trimmed.eq_ignore_ascii_case(me))
            || seen.iter().any(|(n, _)| n.eq_ignore_ascii_case(trimmed))
        {
            return;
        }
        seen.push((trimmed.to_owned(), detail));
    };
    for msg in chat.messages.iter().rev() {
        push_name(&msg.author, None);
    }
    if chat.kind == ChatKind::Direct {
        let members = chat
            .name
            .split_once(" #")
            .map_or(chat.name.as_str(), |(m, _)| m);
        for member in members.split(',') {
            push_name(member, None);
        }
    } else {
        push_name("here", Some("Notify active members"));
        push_name("channel", Some("Notify all members"));
        // A known member may have no messages in the loaded history.
        if let Some(member) = chat
            .participants
            .iter()
            .find(|p| p.username.eq_ignore_ascii_case(&q))
        {
            push_name(&member.username, None);
        }
    }
    let mut matched: Vec<_> = seen
        .into_iter()
        .enumerate()
        .filter_map(|(order, (name, detail))| {
            let lower = name.to_ascii_lowercase();
            let rank = if lower == q {
                0
            } else if lower.starts_with(&q) {
                1
            } else if lower.contains(&q) {
                2
            } else {
                return None;
            };
            Some((
                (rank, detail.is_some(), order),
                Choice::Mention { name, detail },
            ))
        })
        .collect();
    matched.sort_by_key(|(key, _)| *key);
    matched.into_iter().take(5).map(|(_, c)| c).collect()
}

fn channel_choices(inbox: &Inbox, chat_id: &str, query: &str) -> Vec<Choice> {
    let Some(chat) = inbox.chat(chat_id) else {
        return Vec::new();
    };
    if chat.kind != ChatKind::Channel {
        return Vec::new();
    }
    let Some((team, _)) = chat.name.split_once(" #") else {
        return Vec::new();
    };
    let prefix = format!("{team} #");
    let q = query.to_ascii_lowercase();
    let mut matched: Vec<_> = inbox
        .chats
        .iter()
        .filter(|c| c.kind == ChatKind::Channel)
        .filter_map(|c| c.name.strip_prefix(&prefix))
        .filter_map(|chan| {
            let lower = chan.to_ascii_lowercase();
            let rank = if q.is_empty() || lower.starts_with(&q) {
                0
            } else if lower.contains(&q) {
                1
            } else {
                return None;
            };
            Some((
                (rank, lower),
                Choice::Channel {
                    name: chan.to_owned(),
                },
            ))
        })
        .collect();
    matched.sort_by(|(a, _), (b, _)| a.cmp(b));
    matched.dedup_by(|(_, a), (_, b)| a.key().eq_ignore_ascii_case(&b.key()));
    matched.into_iter().take(5).map(|(_, c)| c).collect()
}

impl Completion {
    pub(super) fn new(
        input: &TextareaState,
        text: &str,
        inbox: &Inbox,
        chat_id: &str,
    ) -> Option<Self> {
        if !input.selected_range().is_empty()
            || input.is_composing()
            || input.selections().len() != 1
        {
            return None;
        }
        let cursor = input.cursor();
        if let Some(range) = shortcode(text, cursor) {
            let query = text[range.clone()].to_ascii_lowercase();
            let prefix = query.trim_start_matches(':');
            let stock = reactions::results_ranked(&query, &inbox.frequent_reactions)
                .into_iter()
                .map(|emoji| Choice::Emoji {
                    label: emoji.matching_name(&query),
                    emoji,
                });
            let mut custom: Vec<_> = inbox
                .emojis
                .catalog
                .iter()
                .filter(|e| e.alias.to_lowercase().starts_with(prefix))
                .collect();
            custom.sort_by_key(|e| !e.alias.eq_ignore_ascii_case(prefix));
            let custom = custom.into_iter().take(4).cloned().map(Choice::Custom);
            let mut choices: Vec<_> = custom.chain(stock).take(5).collect();
            choices.sort_by_key(|choice| {
                !choice
                    .label()
                    .trim_matches(':')
                    .eq_ignore_ascii_case(prefix)
            });
            if !choices.is_empty() {
                return Some(Self {
                    range,
                    choices,
                    index: 0,
                });
            }
        }
        if let Some((range, query)) = mention_trigger(text, cursor) {
            let choices = mention_choices(inbox, chat_id, query);
            if !choices.is_empty() {
                return Some(Self {
                    range,
                    choices,
                    index: 0,
                });
            }
        }
        if let Some((range, query)) = channel_trigger(text, cursor) {
            let choices = channel_choices(inbox, chat_id, query);
            if !choices.is_empty() {
                return Some(Self {
                    range,
                    choices,
                    index: 0,
                });
            }
        }
        None
    }

    pub(super) fn at_caret(&self, input: &TextareaState) -> bool {
        input.selected_range() == (self.range.end..self.range.end)
            && !input.is_composing()
            && input.selections().len() == 1
    }
}

impl Inbox {
    pub(in crate::inbox) fn refresh_completion(&mut self, w: &Window, cx: &App) {
        let Some(id) = &self.selected else { return };
        let Some(d) = self.drafts.get(id) else { return };
        let input = d.input.read(cx);
        if !input.focus_handle(cx).is_focused(w) || d.readonly() || !self.emojis.complete_on_load {
            return;
        }
        let text = input.value();
        if shortcode(&text, input.cursor()).is_some() {
            let mut next = Completion::new(input, &text, self, id);
            if let (Some(old), Some(new)) = (&d.completion, &mut next) {
                let selected = &old.choices[old.index];
                if let Some(i) = new
                    .choices
                    .iter()
                    .position(|choice| choice.key() == selected.key())
                {
                    new.index = i;
                } else {
                    new.choices[old.index] = selected.clone();
                    new.index = old.index;
                }
            }
            self.drafts.get_mut(id).unwrap().completion = next;
        }
    }
    fn completion(&mut self) -> Option<&mut Completion> {
        self.drafts
            .get_mut(self.selected.as_ref()?)?
            .completion
            .as_mut()
    }

    fn step_completion(&mut self, delta: isize, cx: &mut Context<Self>) {
        if let Some(list) = self.completion() {
            list.index =
                (list.index as isize + delta).rem_euclid(list.choices.len() as isize) as usize;
            cx.stop_propagation();
            cx.notify();
        }
    }

    fn dismiss_completion(&mut self, cx: &mut Context<Self>) {
        self.emojis.complete_on_load = false;
        if let Some(id) = &self.selected
            && let Some(draft) = self.drafts.get_mut(id)
            && draft.completion.take().is_some()
        {
            cx.notify();
        }
    }

    fn accept_completion(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(draft) = self
            .selected
            .as_ref()
            .and_then(|id| self.drafts.get_mut(id))
        else {
            return;
        };
        let Some(list) = draft.completion.take() else {
            return;
        };
        cx.stop_propagation();
        if list.at_caret(draft.input.read(cx)) {
            let replacement = list.choices[list.index].replacement();
            draft
                .input
                .update(cx, |input, cx| input.set_selected_range(list.range, cx));
            draft.insert_text(&replacement, window, cx);
        }
        cx.notify();
    }

    pub(super) fn with_completions<E: InteractiveElement + ParentElement>(
        &self,
        input: E,
        draft: &Draft,
        cx: &Context<Self>,
    ) -> E {
        let input = input
            .capture_action(cx.listener(|s, _: &MoveDown, _, cx| s.step_completion(1, cx)))
            .capture_action(cx.listener(|s, _: &MoveUp, _, cx| s.step_completion(-1, cx)))
            .capture_action(cx.listener(|s, _: &Escape, _, cx| {
                if s.completion().is_some() {
                    s.dismiss_completion(cx);
                    cx.stop_propagation();
                }
            }))
            .capture_action(cx.listener(|s, _: &IndentInline, w, cx| s.accept_completion(w, cx)))
            .capture_action(cx.listener(|s, e: &Enter, w, cx| {
                if !e.shift && !e.secondary {
                    s.accept_completion(w, cx);
                }
            }));
        let Some(list) = &draft.completion else {
            return input;
        };
        let mut popup = div()
            .id("emoji-suggestions")
            .test_support()
            .occlude()
            .flex()
            .flex_col()
            .w(px(258.))
            .p_1()
            .bg(cx.theme().popover)
            .text_color(cx.theme().popover_foreground)
            .rounded(cx.theme().radius_lg)
            .when(cx.theme().shadow, |el| el.shadow_lg())
            .border_1()
            .border_color(cx.theme().border)
            .on_mouse_down(MouseButton::Left, |_, w, _| w.prevent_default())
            .on_mouse_down_out(cx.listener(|s, _, _, cx| s.dismiss_completion(cx)));
        for (i, choice) in list.choices.iter().enumerate() {
            let key = choice.key();
            let label = choice.label();
            let mut row = div()
                .id(("emoji-suggestion", i))
                .test_support()
                .role(Role::Button)
                .aria_label(label.clone())
                .aria_selected(i == list.index)
                .flex()
                .items_center()
                .gap_2()
                .h(px(34.))
                .px_2()
                .rounded_md()
                .cursor_pointer()
                .when(i == list.index, |v| v.bg(cx.theme().accent))
                .hover(|v| v.bg(cx.theme().muted));
            row = match choice {
                Choice::Custom(item) => row
                    .child(self.custom_icon(item, cx))
                    .child(div().flex_1().truncate().text_sm().child(label)),
                Choice::Emoji { emoji, .. } => row
                    .child(div().text_size(px(19.)).child(emoji.glyph))
                    .child(div().flex_1().truncate().text_sm().child(label)),
                Choice::Mention { detail, .. } => row.child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(div().truncate().text_sm().child(label))
                        .when_some(*detail, |r, note| {
                            r.child(
                                div()
                                    .text_xs()
                                    .text_color(cx.theme().muted_foreground)
                                    .truncate()
                                    .child(note),
                            )
                        }),
                ),
                Choice::Channel { .. } => {
                    row.child(div().flex_1().truncate().text_sm().child(label))
                }
            };
            row = row
                .when(i == list.index, |row| {
                    row.child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child("Tab ↵"),
                    )
                })
                .on_click(cx.listener(move |s, _, w, cx| {
                    if let Some(list) = s.completion()
                        && list.choices.get(i).is_some_and(|item| item.key() == key)
                    {
                        list.index = i;
                        s.accept_completion(w, cx);
                    }
                }));
            popup = popup.child(row);
        }
        let editor = draft.input.clone();
        input.on_prepaint(move |bounds, window, cx| {
            let x = editor
                .read(cx)
                .prepaint_caret_geometry()
                .map_or(bounds.left(), |c| c.cursor_bounds().left());
            let mut overlay = anchored()
                .anchor(Anchor::BottomLeft)
                .position(point(x, bounds.top() - px(6.)))
                .snap_to_window_with_margin(px(8.))
                .child(popup)
                .into_any_element();
            overlay.layout_as_root(AvailableSpace::min_size(), window, cx);
            window.defer_draw(overlay, Point::default(), 2, None);
        })
    }
}

#[cfg(test)]
mod tests {
    use super::{channel_trigger, closed_shortcode, mention_trigger, shortcode};

    #[test]
    fn shortcode_starts_at_a_boundary() {
        for word in [":+1", ":-1", ":heart", ":raised_hands", ":100"] {
            let text = format!("🚀\n({word})");
            let range = shortcode(&text, text.len() - 1).unwrap();
            assert_eq!(&text[range], word);
        }
        assert_eq!(shortcode(":heart", ":hea".len()), None);
        assert_eq!(shortcode(":wave:", ":wave".len()), None);
        for text in [
            ":",
            ":D",
            ":P",
            ":3",
            "12:30",
            "https://example.org:8000",
            "::path",
            "foo:bar",
            ":-)",
            "see :wave:",
            ":hi there",
            "`run :test",
            "```\n:code",
        ] {
            assert_eq!(shortcode(text, text.len()), None, "{text}");
        }
    }

    #[test]
    fn closed_shortcode_and_mention_channel_triggers_respect_boundaries() {
        assert_eq!(
            closed_shortcode("hi :wave:", "hi :wave:".len()),
            Some((3..9, "👋"))
        );
        assert_eq!(closed_shortcode("`run :wave:", "`run :wave:".len()), None);
        assert_eq!(closed_shortcode("foo:wave:", "foo:wave:".len()), None);
        assert_eq!(
            closed_shortcode("hi :not_real:", "hi :not_real:".len()),
            None
        );

        assert_eq!(mention_trigger("hey @ma", 7), Some((4..7, "ma")));
        assert_eq!(mention_trigger("@", 1), Some((0..1, "")));
        assert_eq!(mention_trigger("a@b", 3), None);
        assert_eq!(mention_trigger("`@ma", 4), None);

        assert_eq!(channel_trigger("see #bu", 7), Some((4..7, "bu")));
        assert_eq!(channel_trigger("org#42", 6), None);
        assert_eq!(channel_trigger("`#bu", 4), None);
    }
}
