//! Complete the shortcode at the caret without taking focus from the draft.
use super::{Draft, Inbox};
use crate::inbox::reactions::{self, Emoji};
use gpui_kit::{
    component::{
        ActiveTheme, ElementExt,
        input::{Enter, Escape, IndentInline, MoveDown, MoveUp, TextareaState},
    },
    prelude::*,
    *,
};
use std::ops::Range;

pub(super) struct Completion {
    range: Range<usize>,
    query: String,
    choices: Vec<&'static Emoji>,
    index: usize,
}

// Only start a shortcode at a word boundary. Leave times, URLs and :: paths alone.
fn shortcode(text: &str, cursor: usize) -> Option<Range<usize>> {
    let (before, after) = text.split_at(cursor);
    let name_char = |c: char| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '+');
    let (prefix, query) = before.rsplit_once(':')?;
    // Keep one-character emoticons such as :D and :P literal.
    if query.len() < 2
        || !query.chars().all(name_char)
        || after.starts_with(|c| name_char(c) || c == ':')
        || !query.bytes().any(|b| b.is_ascii_alphanumeric())
        || !prefix
            .chars()
            .next_back()
            .is_none_or(|c| c.is_whitespace() || "([{".contains(c))
        || prefix.matches('`').count() % 2 == 1
    {
        return None;
    }
    Some(prefix.len()..cursor)
}

impl Completion {
    pub(super) fn new(input: &TextareaState, text: &str) -> Option<Self> {
        if !input.selected_range().is_empty() || input.is_composing() {
            return None;
        }
        let range = shortcode(text, input.cursor())?;
        if input.selections().len() != 1 {
            return None;
        }
        let query = text[range.clone()].to_ascii_lowercase();
        let mut choices = reactions::results(&query);
        choices.truncate(5);
        (!choices.is_empty()).then_some(Self {
            range,
            query,
            choices,
            index: 0,
        })
    }

    pub(super) fn at_caret(&self, input: &TextareaState) -> bool {
        input.selected_range() == (self.range.end..self.range.end)
            && !input.is_composing()
            && input.selections().len() == 1
    }
}

impl Inbox {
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
            draft
                .input
                .update(cx, |input, cx| input.set_selected_range(list.range, cx));
            draft.insert_emoji(list.choices[list.index].glyph, window, cx);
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
            .rounded_lg()
            .shadow_lg()
            .border_1()
            .border_color(cx.theme().border)
            .on_mouse_down(MouseButton::Left, |_, w, _| w.prevent_default())
            .on_mouse_down_out(cx.listener(|s, _, _, cx| s.dismiss_completion(cx)));
        for (i, &emoji) in list.choices.iter().enumerate() {
            let name = emoji.matching_name(&list.query);
            popup = popup.child(
                div()
                    .id(("emoji-suggestion", i))
                    .test_support()
                    .role(Role::Button)
                    .aria_label(name)
                    .aria_selected(i == list.index)
                    .flex()
                    .items_center()
                    .gap_2()
                    .h(px(34.))
                    .px_2()
                    .rounded_md()
                    .cursor_pointer()
                    .when(i == list.index, |v| v.bg(cx.theme().accent))
                    .hover(|v| v.bg(cx.theme().muted))
                    .child(div().text_size(px(19.)).child(emoji.glyph))
                    .child(div().flex_1().truncate().text_sm().child(name))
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
                            && list
                                .choices
                                .get(i)
                                .is_some_and(|item| item.code == emoji.code)
                        {
                            list.index = i;
                            s.accept_completion(w, cx);
                        }
                    })),
            );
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
    use super::shortcode;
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
}
