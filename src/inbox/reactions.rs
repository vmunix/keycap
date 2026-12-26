//! Shared emoji browser for message reactions and composing text.
use super::*;
use crate::actions::Action;
use emojis::Group;
use gpui_kit::component::{Disableable, ElementExt, tooltip::Tooltip};
use std::{cell::Cell, rc::Rc, sync::LazyLock};

const COLUMNS: usize = 8;
const CELL: f32 = 36.;
const MAX_ROWS: usize = 5;
pub(super) const COMMON: &[&str] = &[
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

const CATEGORIES: &[(Option<Group>, &str, &str)] = &[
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

pub(super) struct Emoji {
    pub(super) code: &'static str,
    pub(super) glyph: &'static str,
    aliases: &'static str,
    keywords: String,
}

impl Emoji {
    pub(super) fn matching_name(&self, query: &str) -> &'static str {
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

static CATALOG: LazyLock<Vec<Emoji>> = LazyLock::new(|| {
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

pub(super) fn glyph(code: &str) -> &str {
    LOOKUP.get(code).map_or(code, |e| e.glyph)
}

pub(super) fn exact(code: &str) -> Option<&'static Emoji> {
    let lower = code.to_ascii_lowercase();
    LOOKUP
        .get(lower.as_str())
        .copied()
        .filter(|e| !e.code.starts_with(":skin-tone-"))
}

fn browse(group: Option<Group>, frequent: &[String]) -> Vec<&'static Emoji> {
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

pub(super) fn results(query: &str) -> Vec<&'static Emoji> {
    results_ranked(query, &[])
}

pub(super) fn results_ranked(query: &str, frequent: &[String]) -> Vec<&'static Emoji> {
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

#[derive(Clone, Copy)]
pub(super) enum Origin {
    Message(u32, Point<Pixels>),
    Actions(u32, Point<Pixels>),
    Composer,
}

impl Origin {
    fn message(self) -> Option<u32> {
        match self {
            Self::Message(id, _) | Self::Actions(id, _) => Some(id),
            Self::Composer => None,
        }
    }
}

pub(super) struct Picker {
    chat: String,
    origin: Origin,
    anchor: Rc<Cell<Option<Bounds<Pixels>>>>,
    input: Entity<InputState>,
    _events: Subscription,
    category: usize,
    choices: Vec<&'static Emoji>,
    index: usize,
    scroll: UniformListScrollHandle,
}

fn browsing(query: &str) -> bool {
    query
        .chars()
        .all(|c| c.is_whitespace() || matches!(c, ':' | '_'))
}

impl Picker {
    fn reset(&mut self, choices: Vec<&'static Emoji>) {
        self.choices = choices;
        self.index = 0;
        self.scroll.scroll_to_item(0, ScrollStrategy::Top);
    }

    fn select(&mut self, category: usize, frequent: &[String]) {
        self.category = category;
        self.reset(browse(CATEGORIES[category].0, frequent));
    }
}

impl Inbox {
    pub(super) fn emoji_button(
        &self,
        chat: &str,
        readonly: bool,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let chat = chat.to_owned();
        let open = self
            .picker
            .as_ref()
            .filter(|p| matches!(p.origin, Origin::Composer));
        let open_picker = open.is_some();
        div()
            .when_some(open, |button, p| {
                let anchor = p.anchor.clone();
                button.on_prepaint(move |bounds, _, _| anchor.set(Some(bounds)))
            })
            .child(
                Button::new("insert-emoji")
                    .ghost()
                    .label("🙂")
                    .accessibility_label("Insert emoji")
                    .tooltip("Insert emoji · Type : followed by a name")
                    .disabled(readonly)
                    .on_click(cx.listener(move |s, _, window, cx| {
                        if open_picker {
                            s.close_picker(None, window, cx);
                        } else {
                            s.pick_emoji(&chat, Origin::Composer, window, cx);
                        }
                    })),
            )
    }

    pub(super) fn pick_emoji(
        &mut self,
        chat: &str,
        origin: Origin,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(message) = origin.message()
            && self.reaction_target(chat, message).is_none()
        {
            return;
        }
        let input =
            cx.new(|cx| InputState::new(window, cx).placeholder("Search emoji or paste one"));
        let events = cx.subscribe_in(&input, window, |inbox, input, event, window, cx| {
            let Some(picker) = &mut inbox.picker else {
                return;
            };
            match event {
                InputEvent::Change => {
                    let query = input.read(cx).value();
                    if browsing(&query) {
                        picker.select(picker.category, &inbox.frequent_reactions);
                    } else {
                        picker.reset(results(&query));
                    }
                    cx.notify();
                }
                InputEvent::PressEnter { .. } => {
                    if let Some(&choice) = picker.choices.get(picker.index) {
                        inbox.close_picker(Some(choice), window, cx);
                    }
                }
                _ => {}
            }
        });
        input.read(cx).focus_handle(cx).focus(window, cx);
        self.picker = Some(Picker {
            chat: chat.into(),
            origin,
            anchor: Rc::default(),
            input,
            _events: events,
            category: 0,
            choices: browse(None, &self.frequent_reactions),
            index: 0,
            scroll: UniformListScrollHandle::default(),
        });
        cx.notify();
    }

    fn reaction_target(&self, id: &str, target: u32) -> Option<&crate::chat::Message> {
        let draft = self.drafts.get(id)?;
        if !self.can_act(id, draft)
            || draft
                .target
                .as_ref()
                .is_some_and(|t| t.mode != actions::Mode::Choose)
        {
            return None;
        }
        self.chats
            .iter()
            .find(|c| c.id == id)?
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
            .map_or(code, |(key, _)| key.as_str());
        self.perform(id, Action::React(target, key.to_owned()), window, cx);
    }

    fn close_picker(
        &mut self,
        choice: Option<&Emoji>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(picker) = self.picker.take() else {
            return;
        };
        if self.selected.as_ref() == Some(&picker.chat)
            && let Some(draft) = self.drafts.get_mut(&picker.chat)
        {
            draft.input.read(cx).focus_handle(cx).focus(window, cx);
            if let Some(emoji) = choice {
                match picker.origin.message() {
                    Some(id) => self.toggle_emoji(&picker.chat, id, emoji.code, window, cx),
                    None => draft.insert_emoji(emoji.glyph, window, cx),
                }
            }
        }
        cx.notify();
    }

    fn step_category(&mut self, step: isize, cx: &mut Context<Self>) {
        if let Some(p) = &mut self.picker
            && browsing(&p.input.read(cx).value())
        {
            let category = (p.category as isize + step).rem_euclid(CATEGORIES.len() as isize);
            p.select(category as usize, &self.frequent_reactions);
            cx.notify();
        }
    }

    fn picker_key(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(picker) = &mut self.picker else {
            return false;
        };
        match key {
            "escape" => {
                self.close_picker(None, window, cx);
                return true;
            }
            "up" | "down" | "left" | "right" => {
                let delta = match key {
                    "up" => -(COLUMNS as isize),
                    "down" => COLUMNS as isize,
                    "left" => -1,
                    _ => 1,
                };
                picker.index = picker
                    .index
                    .saturating_add_signed(delta)
                    .min(picker.choices.len().saturating_sub(1));
                picker
                    .scroll
                    .scroll_to_item(picker.index / COLUMNS, ScrollStrategy::Nearest);
            }
            _ => return false,
        }
        cx.notify();
        true
    }

    pub(super) fn reaction_highlight(
        &self,
        chat: &Conversation,
        msg: &crate::chat::Message,
        cx: &App,
    ) -> Option<impl IntoElement + use<>> {
        let p = self.picker.as_ref()?;
        if p.chat != chat.id || p.origin.message() != Some(msg.id) {
            return None;
        }
        let anchor = p.anchor.clone();
        Some(
            div()
                .id("reaction-highlight")
                .test_support()
                .absolute()
                .inset(px(-1.))
                .when(msg.attachment.is_none(), |highlight| {
                    highlight.left(px(-6.)).right(px(-6.)).px(px(5.))
                })
                .rounded_md()
                .bg(cx.theme().primary.opacity(0.055))
                .border_1()
                .border_color(cx.theme().primary.opacity(0.35))
                .child(
                    canvas(
                        move |bounds, window, _| {
                            let visible = bounds.intersect(&window.content_mask().bounds);
                            anchor.set((!visible.is_empty()).then_some(visible));
                        },
                        |_, _, _, _| {},
                    )
                    .size_full(),
                ),
        )
    }

    pub(super) fn picker_view(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let p = self.picker.as_ref()?;
        let mut box_view = div()
            .id("emoji-picker")
            .test_support()
            .occlude()
            .key_context("EmojiPicker")
            .on_action(cx.listener(|s, _: &crate::NextEmojiCategory, _, cx| s.step_category(1, cx)))
            .on_action(
                cx.listener(|s, _: &crate::PreviousEmojiCategory, _, cx| s.step_category(-1, cx)),
            )
            .capture_key_down(cx.listener(|s, e: &KeyDownEvent, window, cx| {
                if e.keystroke.modifiers == Modifiers::default()
                    && s.picker_key(&e.keystroke.key, window, cx)
                {
                    cx.stop_propagation();
                }
            }))
            .w(px(312.))
            .p_2()
            .flex()
            .flex_col()
            .gap_2()
            .bg(cx.theme().popover)
            .text_color(cx.theme().popover_foreground)
            .border_1()
            .border_color(cx.theme().border)
            .rounded_lg()
            .shadow_lg()
            .child(
                div().flex_shrink_0().child(
                    Input::new(&p.input)
                        .id("emoji-search")
                        .aria_label("Search emoji")
                        .cleanable(true),
                ),
            );
        let browsing = browsing(&p.input.read(cx).value());
        if browsing {
            let mut tabs = div().flex().flex_shrink_0();
            for (i, &(_, icon, label)) in CATEGORIES.iter().enumerate() {
                tabs = tabs.child(
                    div()
                        .id(("emoji-category", i))
                        .test_support()
                        .role(Role::Button)
                        .aria_label(label)
                        .aria_selected(i == p.category)
                        .flex_1()
                        .min_w_0()
                        .h(px(28.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded_md()
                        .cursor_pointer()
                        .when(i == p.category, |b| {
                            b.bg(cx.theme().accent)
                                .border_1()
                                .border_color(cx.theme().primary)
                        })
                        .hover(|b| b.bg(cx.theme().muted))
                        .text_size(px(16.))
                        .child(icon)
                        .tooltip(move |w, cx| Tooltip::new(label).build(w, cx))
                        .on_click(cx.listener(move |s, _, window, cx| {
                            if let Some(p) = &mut s.picker {
                                p.select(i, &s.frequent_reactions);
                                p.input.read(cx).focus_handle(cx).focus(window, cx);
                                cx.notify();
                            }
                        })),
                );
            }
            box_view = box_view.child(tabs);
        }
        if p.choices.is_empty() {
            box_view = box_view.child(div().p_3().text_sm().child("No matching emoji"));
        } else {
            let rows = p.choices.len().div_ceil(COLUMNS);
            let grid = uniform_list(
                "emoji-grid",
                rows,
                cx.processor(|inbox, range: std::ops::Range<usize>, _, cx| {
                    let mut rows = Vec::new();
                    let Some(p) = &inbox.picker else { return rows };
                    for row in range {
                        let mut line = div().flex().h(px(CELL));
                        for (index, emoji) in p
                            .choices
                            .iter()
                            .enumerate()
                            .skip(row * COLUMNS)
                            .take(COLUMNS)
                        {
                            let emoji = *emoji;
                            let code = emoji.code;
                            line = line.child(
                                div()
                                    .id(("emoji", index))
                                    .test_support()
                                    .role(Role::Button)
                                    .aria_label(code)
                                    .aria_selected(index == p.index)
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .size(px(CELL))
                                    .rounded_md()
                                    .cursor_pointer()
                                    .when(index == p.index, |b| b.bg(cx.theme().accent))
                                    .hover(|b| b.bg(cx.theme().muted))
                                    .text_size(px(21.))
                                    .child(emoji.glyph)
                                    .tooltip(move |w, cx| Tooltip::new(code).build(w, cx))
                                    .on_click(cx.listener(move |s, _, window, cx| {
                                        s.close_picker(Some(emoji), window, cx)
                                    })),
                            );
                        }
                        rows.push(line);
                    }
                    rows
                }),
            )
            .track_scroll(&p.scroll)
            .min_h(px(CELL))
            .h(px(CELL * rows.min(MAX_ROWS) as f32));
            box_view = box_view.child(grid).child(
                div()
                    .text_xs()
                    .flex_shrink_0()
                    .truncate()
                    .text_color(cx.theme().muted_foreground)
                    .child(format!(
                        "{}   ·   Enter to {}   ·   Esc to close",
                        p.choices[p.index].code,
                        if matches!(p.origin, Origin::Composer) {
                            "insert"
                        } else {
                            "toggle"
                        }
                    )),
            );
        }
        // The virtual list measures the target during prepaint. Place the popover
        // afterwards so it follows scrolling, resized rows and incoming messages.
        let anchor = p.anchor.clone();
        let origin = p.origin;
        let composer =
            matches!(origin, Origin::Composer).then(|| self.drafts[&p.chat].input.clone());
        let this = cx.weak_entity();
        let dismiss = cx.listener(|s, _: &MouseDownEvent, _, cx| {
            // Let the clicked control take focus.
            s.picker = None;
            cx.notify();
        });
        Some(
            canvas(
                move |_, window, cx| {
                    // More… is also available when the target has scrolled out of view.
                    let mut bounds = match (anchor.take(), origin) {
                        (Some(bounds), _) => bounds,
                        (None, Origin::Actions(_, click)) => Bounds::new(click, Size::default()),
                        (None, Origin::Message(..) | Origin::Composer) => {
                            window.defer(cx, move |window, cx| {
                                let _ = this.update(cx, |s, cx| {
                                    if s.picker
                                        .as_ref()
                                        .is_some_and(|p| Rc::ptr_eq(&anchor, &p.anchor))
                                    {
                                        s.close_picker(None, window, cx);
                                    }
                                });
                            });
                            return;
                        }
                    };
                    let trigger = bounds;
                    if let Some(editor) = composer {
                        // Align with the button horizontally and clear the entire draft.
                        bounds.origin.y = editor.read(cx).input_bounds().top() - px(8.);
                        bounds.size.height = px(0.);
                    }
                    let height = window.viewport_size().height;
                    let gap = px(6.);
                    let margin = px(8.);
                    let space = |b: Bounds<Pixels>| b.top().max(height - b.bottom()) - gap - margin;
                    // Reserve the toolbar even when filtering so typing never flips
                    // the picker across a tall message. Keep the clicked line clear.
                    if space(bounds) < window.rem_size() * 6. + px(28. + CELL) {
                        let y = match origin {
                            Origin::Message(_, click) => {
                                click.y.clamp(bounds.top(), bounds.bottom())
                            }
                            Origin::Actions(..) | Origin::Composer => bounds.center().y,
                        };
                        bounds.origin.y = y - px(12.);
                        bounds.size.height = px(24.);
                    }
                    let above =
                        matches!(origin, Origin::Composer) || bounds.center().y > height / 2.;
                    let (from, to) = if matches!(origin, Origin::Composer) {
                        (Anchor::BottomRight, Anchor::TopRight)
                    } else if above {
                        (Anchor::BottomLeft, Anchor::TopLeft)
                    } else {
                        (Anchor::TopLeft, Anchor::BottomLeft)
                    };
                    let available = if above {
                        bounds.top()
                    } else {
                        height - bounds.bottom()
                    } - gap
                        - margin;
                    let box_view = box_view.on_mouse_down_out(move |e, w, cx| {
                        // The composer button toggles the picker on click.
                        if !matches!(origin, Origin::Composer) || !trigger.contains(&e.position) {
                            dismiss(e, w, cx);
                        }
                    });
                    let mut overlay = anchored()
                        .anchor(from)
                        .attach(bounds, to)
                        .offset(point(px(0.), if above { -gap } else { gap }))
                        .snap_to_window_with_margin(margin)
                        // Keep the search field at the fixed edge as results shrink.
                        .child(
                            box_view
                                .when(above, |v| v.flex_col_reverse())
                                .max_h(available),
                        )
                        .into_any_element();
                    overlay.layout_as_root(AvailableSpace::min_size(), window, cx);
                    window.defer_draw(overlay, Point::default(), 2, None);
                },
                |_, _, _, _| {},
            )
            .absolute()
            .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::{
        AppContext, Backend, CATALOG, COMMON, Inbox, Status, TestAppContext, glyph, px, results,
        size,
    };
    use crate::{init, preview};
    use gpui_kit::{base::Root, test::TestWindowExt};

    #[test]
    fn service_catalog_maps_shortcodes_aliases_and_common_reactions() {
        assert!(CATALOG.len() > 1500);
        assert_eq!(glyph(":raised_hands:"), "🙌");
        assert_eq!(glyph(":man-running:"), glyph(":runner:"));
        assert_eq!(glyph(":custom:"), ":custom:");
        assert!(
            COMMON
                .iter()
                .all(|&code| CATALOG.iter().any(|e| e.code == code))
        );
        assert_eq!(results("Germany")[0].code, ":de:");
        assert_eq!(results("running")[0].code, ":runner:");
        assert_eq!(results("party popper")[0].code, ":tada:");
        assert_eq!(results(":thumbsup:")[0].code, ":+1:");
        assert_eq!(results("🚀")[0].code, ":rocket:");
    }

    #[test]
    fn every_supported_reaction_is_in_one_category() {
        let mut expected = CATALOG
            .iter()
            .map(|e| e.code)
            .filter(|code| !code.starts_with(":skin-tone-"))
            .collect::<Vec<_>>();
        let mut actual = Vec::new();
        for &(group, _, _) in &super::CATEGORIES[1..] {
            let entries = super::browse(group, &[]);
            assert!(!entries.is_empty());
            actual.extend(entries.iter().map(|e| e.code));
        }
        actual.sort_unstable();
        expected.sort_unstable();
        assert_eq!(actual, expected);
    }

    #[test]
    fn frequent_reactions_preserve_service_order_and_fill_one_grid() {
        let frequent = [
            ":man-running:",
            ":heart:",
            ":runner:",
            ":custom:",
            ":skin-tone-2:",
            ":wave:",
        ]
        .map(String::from);
        let choices = super::browse(None, &frequent);
        let codes = choices.iter().map(|e| e.code).collect::<Vec<_>>();
        assert_eq!(&codes[..4], &[":runner:", ":heart:", ":wave:", ":+1:"]);
        assert_eq!(codes.len(), super::COLUMNS * super::MAX_ROWS);
        assert_eq!(codes.iter().filter(|&&c| c == ":heart:").count(), 1);
    }

    #[test]
    fn common_phrases_rank_ahead_of_partial_matches_without_changing_shortcodes() {
        for (query, expected) in [
            ("LOL", ":joy:"),
            ("lollipop", ":lollipop:"),
            ("thanks", ":pray:"),
            ("  thank   you ", ":pray:"),
            ("thx", ":pray:"),
            ("sounds_good", ":+1:"),
            ("lgtm", ":+1:"),
            ("ship it", ":rocket:"),
            ("ship", ":ship:"),
            ("mind blown", ":exploding_head:"),
            ("high five", ":raised_hands:"),
            ("love", ":heart:"),
            ("jo", ":joy:"),
            ("hands raised", ":raised_hands:"),
        ] {
            assert_eq!(results(query)[0].code, expected, "{query}");
        }
        assert_eq!(glyph(":lol:"), ":lol:");
        assert!(results("not-an-emoji").is_empty());
    }

    fn fixture(cx: &mut TestAppContext) -> (gpui_kit::WindowHandle<Root>, gpui_kit::Entity<Inbox>) {
        let mut entity = None;
        let window = cx.open_window(size(px(800.), px(520.)), |window, cx| {
            let view = cx.new(|cx| {
                let mut inbox = Inbox::new(preview::conversations(), window, cx);
                inbox.backend = Some(Backend("unused".into()));
                inbox.settings.mark_read = false;
                inbox.settings.enter_sends = true;
                inbox.status = Status::Ready {
                    thread_offline: false,
                };
                inbox.selected = Some("api".into());
                let msg = &mut inbox.chats[0].messages[0];
                msg.id = 31;
                msg.body = "React to this message".into();
                msg.meta.text = true;
                inbox.username = Some("sam".into());
                msg.meta.reactions = vec![
                    (":man-running:".into(), vec!["sam".into()]),
                    (":runner:".into(), vec!["eli".into()]),
                ];
                inbox.history.reset(1);
                inbox
                    .draft("api", window, cx)
                    .input
                    .update(cx, |i, cx| i.set_value("draft", window, cx));
                inbox
            });
            entity = Some(view.clone());
            Root::new(view, window, cx)
        });
        cx.update_window(window.into(), |_, w, _| w.activate_window())
            .unwrap();
        cx.run_until_parked();
        (window, entity.unwrap())
    }

    #[gpui_kit::test]
    fn composer_picker_replaces_selection_and_restores_focus(cx: &mut TestAppContext) {
        cx.update(init);
        let (window, view) = fixture(cx);
        cx.update_window(window.into(), |_, w, cx| {
            w.render_frame(cx);
            w.click("composer", cx);
            view.read(cx).drafts["api"]
                .input
                .clone()
                .update(cx, |input, cx| {
                    input.set_value("👋 hello!", w, cx);
                    input.set_selected_range("👋 ".len().."👋 hello".len(), cx);
                });
            w.click("insert-emoji", cx);
            assert!(w.find("emoji-picker").bounds().bottom() <= w.find("composer").bounds().top());
            assert!(w.try_find("reaction-highlight").is_none());
            w.input("thanks", cx);
        })
        .unwrap();
        cx.update_window(window.into(), |_, w, cx| {
            w.render_frame(cx);
            w.press("enter", cx);
        })
        .unwrap();
        cx.update_window(window.into(), |_, w, cx| {
            w.render_frame(cx);
            assert!(w.try_find("emoji-picker").is_none());
            let draft = &view.read(cx).drafts["api"];
            assert!(draft.sending.is_none());
            assert_eq!(draft.input.read(cx).value(), "👋 🙏!");
            assert_eq!(draft.label(), Some("Draft"));
            w.input(" again", cx);
            assert_eq!(
                view.read(cx).drafts["api"].input.read(cx).value(),
                "👋 🙏 again!"
            );
            w.click("insert-emoji", cx);
            w.click("insert-emoji", cx);
            assert!(w.try_find("emoji-picker").is_none());
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn composer_completes_at_caret_without_sending(cx: &mut TestAppContext) {
        cx.update(init);
        for key in ["enter", "tab", "click"] {
            let (window, view) = fixture(cx);
            cx.update_window(window.into(), |_, w, cx| {
                w.render_frame(cx);
                w.click("composer", cx);
                view.read(cx).drafts["api"]
                    .input
                    .clone()
                    .update(cx, |input, cx| {
                        input.set_value("🚀  end", w, cx);
                        let at = "🚀 ".len();
                        input.set_selected_range(at..at, cx);
                    });
                w.input(":lol", cx);
            })
            .unwrap();
            cx.update_window(window.into(), |_, w, cx| {
                w.render_frame(cx);
                assert_eq!(w.find(("emoji-suggestion", 0usize)).label(), Some(":joy:"));
                assert!(
                    w.find("emoji-suggestions").bounds().bottom()
                        <= w.find("composer").bounds().top()
                );
                if key == "click" {
                    w.click(("emoji-suggestion", 0usize), cx);
                } else {
                    w.press(key, cx);
                }
            })
            .unwrap();
            cx.update_window(window.into(), |_, w, cx| {
                w.render_frame(cx);
                let draft = &view.read(cx).drafts["api"];
                assert!(draft.sending.is_none());
                assert_eq!(draft.input.read(cx).value(), "🚀 😂 end", "{key}");
                assert_eq!(draft.input.read(cx).cursor(), "🚀 😂".len());
                assert!(w.try_find("emoji-suggestions").is_none());
                w.press(
                    if cfg!(target_os = "macos") {
                        "cmd-z"
                    } else {
                        "ctrl-z"
                    },
                    cx,
                );
                assert_eq!(
                    view.read(cx).drafts["api"].input.read(cx).value(),
                    "🚀 :lol end"
                );
            })
            .unwrap();
        }
    }

    #[gpui_kit::test]
    fn composer_completion_allows_navigation_and_literal_text(cx: &mut TestAppContext) {
        cx.update(init);
        let (window, view) = fixture(cx);
        cx.update_window(window.into(), |_, w, cx| {
            w.render_frame(cx);
            w.click("composer", cx);
            w.press(
                if cfg!(target_os = "macos") {
                    "cmd-a"
                } else {
                    "ctrl-a"
                },
                cx,
            );
            w.input(":hea", cx);
        })
        .unwrap();
        cx.update_window(window.into(), |_, w, cx| {
            w.render_frame(cx);
            w.press("down", cx);
            assert_eq!(w.find(("emoji-suggestion", 1usize)).selected(), Some(true));
            w.press("up", cx);
            assert_eq!(w.find(("emoji-suggestion", 0usize)).selected(), Some(true));
            w.press("escape", cx);
            assert!(w.try_find("emoji-suggestions").is_none());
            assert_eq!(view.read(cx).drafts["api"].input.read(cx).value(), ":hea");
            w.input("r", cx);
        })
        .unwrap();
        cx.update_window(window.into(), |_, w, cx| {
            w.render_frame(cx);
            assert!(w.find("emoji-suggestions").visible());
            w.press("left", cx);
        })
        .unwrap();
        cx.update_window(window.into(), |_, w, cx| {
            w.render_frame(cx);
            assert!(w.try_find("emoji-suggestions").is_none());
            assert!(view.read(cx).drafts["api"].sending.is_none());
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn composer_completes_frequent_emoji_closed_shortcodes_mentions_and_channels(
        cx: &mut TestAppContext,
    ) {
        cx.update(init);
        let (window, view) = fixture(cx);
        cx.update_window(window.into(), |_, w, cx| {
            view.update(cx, |s, cx| {
                s.username = Some("you".into());
                s.frequent_reactions = vec![":rocket:".into()];
                s.chats[0].messages.push(crate::chat::Message {
                    id: 90,
                    author: "rachel".into(),
                    body: "hi".into(),
                    ..Default::default()
                });
                s.chats[0].messages.push(crate::chat::Message {
                    id: 91,
                    author: "maya (revoked device)".into(),
                    body: "hi".into(),
                    ..Default::default()
                });
                s.chats[0].messages.push(crate::chat::Message {
                    id: 92,
                    author: "Keybase".into(),
                    body: "notice".into(),
                    ..Default::default()
                });
                s.drafts.get_mut("api").unwrap().replace("", w, cx);
                cx.notify();
            });
            w.render_frame(cx);
            w.click("composer", cx);
            w.input(":ro", cx);
        })
        .unwrap();
        cx.update_window(window.into(), |_, w, cx| {
            w.render_frame(cx);
            assert_eq!(
                w.find(("emoji-suggestion", 0usize)).label(),
                Some(":rocket:")
            );
            w.press("escape", cx);
            view.update(cx, |s, cx| {
                s.drafts.get_mut("api").unwrap().replace("", w, cx);
            });
            w.input(":wave", cx);
        })
        .unwrap();
        cx.update_window(window.into(), |_, w, cx| {
            w.input(":", cx);
        })
        .unwrap();
        cx.update_window(window.into(), |_, w, cx| {
            assert_eq!(view.read(cx).drafts["api"].input.read(cx).value(), "👋");
            // Prefix match @channel beats substring author match rachel.
            w.input(" @ch", cx);
        })
        .unwrap();
        cx.update_window(window.into(), |_, w, cx| {
            w.render_frame(cx);
            assert_eq!(
                w.find(("emoji-suggestion", 0usize)).label(),
                Some("@channel")
            );
            view.update(cx, |s, cx| {
                s.drafts.get_mut("api").unwrap().replace("", w, cx);
            });
            // "Keybase" system notices must not appear in @mention suggestions.
            w.input("@keyb", cx);
        })
        .unwrap();
        cx.update_window(window.into(), |_, w, cx| {
            w.render_frame(cx);
            assert!(w.try_find("emoji-suggestions").is_none());
            view.update(cx, |s, cx| {
                s.drafts.get_mut("api").unwrap().replace("", w, cx);
            });
            w.input("@ma", cx);
        })
        .unwrap();
        cx.update_window(window.into(), |_, w, cx| {
            w.render_frame(cx);
            assert_eq!(w.find(("emoji-suggestion", 0usize)).label(), Some("@maya"));
            assert!(w.try_find(("emoji-suggestion", 1usize)).is_none());
            w.press("tab", cx);
        })
        .unwrap();
        cx.update_window(window.into(), |_, w, cx| {
            assert_eq!(view.read(cx).drafts["api"].input.read(cx).value(), "@maya ");
            w.input("#bu", cx);
        })
        .unwrap();
        cx.update_window(window.into(), |_, w, cx| {
            w.render_frame(cx);
            assert_eq!(
                w.find(("emoji-suggestion", 0usize)).label(),
                Some("#builds")
            );
            w.press("tab", cx);
        })
        .unwrap();
        cx.update_window(window.into(), |_, _, cx| {
            assert_eq!(
                view.read(cx).drafts["api"].input.read(cx).value(),
                "@maya #builds "
            );
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn composer_suggestions_follow_typing_and_clear_on_blur(cx: &mut TestAppContext) {
        cx.update(init);
        let (window, view) = fixture(cx);
        cx.update_window(window.into(), |_, w, cx| {
            view.update(cx, |s, cx| {
                s.settings.enter_sends = false;
                s.drafts.get_mut("api").unwrap().replace("", w, cx);
                cx.notify();
            });
            w.render_frame(cx);
            w.click("composer", cx);
            w.input(":", cx);
        })
        .unwrap();
        for ch in ["t", "h", "u"] {
            cx.update_window(window.into(), |_, w, cx| {
                w.render_frame(cx);
                if ch != "u" {
                    assert!(w.try_find("emoji-suggestions").is_none());
                }
                w.input(ch, cx);
            })
            .unwrap();
        }
        cx.update_window(window.into(), |_, w, cx| {
            w.render_frame(cx);
            assert_eq!(
                w.find(("emoji-suggestion", 0usize)).label(),
                Some(":thumbsup:")
            );
            w.press("down", cx);
            w.press("enter", cx);
            assert_eq!(view.read(cx).drafts["api"].input.read(cx).value(), "👎");
            w.input(" :wave", cx);
        })
        .unwrap();
        cx.update_window(window.into(), |_, w, cx| {
            w.render_frame(cx);
            assert!(w.find("emoji-suggestions").visible());
            w.press("shift-enter", cx);
        })
        .unwrap();
        cx.update_window(window.into(), |_, w, cx| {
            w.render_frame(cx);
            assert!(w.try_find("emoji-suggestions").is_none());
            assert_eq!(
                view.read(cx).drafts["api"].input.read(cx).value(),
                "👎 :wave\n"
            );
            w.input(":joy", cx);
        })
        .unwrap();
        cx.update_window(window.into(), |_, w, cx| {
            w.render_frame(cx);
            assert!(w.find("emoji-suggestions").visible());
            let search = view.read(cx).search.clone();
            search.update(cx, |state, cx| state.focus(w, cx));

            w.render_frame(cx);
        })
        .unwrap();
        cx.run_until_parked();
        cx.update_window(window.into(), |_, w, cx| {
            w.render_frame(cx);
            assert!(w.try_find("emoji-suggestions").is_none());
            assert!(view.read(cx).drafts["api"].sending.is_none());
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn a_new_ranking_waits_for_the_next_picker(cx: &mut TestAppContext) {
        cx.update(init);
        let (window, view) = fixture(cx);
        cx.update_window(window.into(), |_, w, cx| {
            w.render_frame(cx);
            w.right_click("reaction-target", cx);
            assert_eq!(w.find(("emoji", 0usize)).label(), Some(":+1:"));
            view.update(cx, |s, cx| {
                s.frequent_reactions = vec![":wave:".into()];
                cx.notify();
            });
            w.render_frame(cx);
            assert_eq!(w.find(("emoji", 0usize)).label(), Some(":+1:"));
            w.press("escape", cx);
            w.right_click("reaction-target", cx);
            assert_eq!(w.find(("emoji", 0usize)).label(), Some(":wave:"));
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn category_navigation_search_and_clear(cx: &mut TestAppContext) {
        cx.update(init);
        let (window, view) = fixture(cx);
        cx.update_window(window.into(), |_, w, cx| {
            w.render_frame(cx);
            w.right_click("reaction-target", cx);
            let initial = w.find("emoji-picker").bounds();
            w.press("shift-tab", cx);
            assert_eq!(w.find(("emoji-category", 9usize)).selected(), Some(true));
            w.press("tab", cx);
            assert_eq!(w.find(("emoji-category", 0usize)).selected(), Some(true));
            w.press("right", cx);
            w.click(("emoji-category", 1usize), cx);
            assert_eq!(w.find("emoji-picker").bounds(), initial);
            assert_eq!(w.find(("emoji", 0usize)).selected(), Some(true));
            assert_eq!(w.find(("emoji", 0usize)).label(), Some(":grinning:"));
            w.input("thanks", cx);
        })
        .unwrap();
        cx.update_window(window.into(), |_, w, cx| {
            w.render_frame(cx);
            assert_eq!(w.find(("emoji", 0usize)).label(), Some(":pray:"));
            assert!(w.try_find(("emoji-category", 1usize)).is_none());
            for _ in 0..6 {
                w.press("backspace", cx);
            }
        })
        .unwrap();
        cx.update_window(window.into(), |_, w, cx| {
            w.render_frame(cx);
            assert_eq!(w.find(("emoji-category", 1usize)).selected(), Some(true));
            assert_eq!(w.find(("emoji", 0usize)).label(), Some(":grinning:"));
            w.press("escape", cx);
            assert!(view.read(cx).drafts["api"].sending.is_none());
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn keyboard_and_mouse_dispatch_and_restore_the_draft(cx: &mut TestAppContext) {
        cx.update(init);
        for keyboard in [true, false] {
            let (window, view) = fixture(cx);
            cx.update_window(window.into(), |_, window, cx| {
                window.render_frame(cx);
                window.click("message-actions", cx);
                window.click("more-reactions", cx);
                window.input("running", cx);
            })
            .unwrap();
            cx.update_window(window.into(), |_, window, cx| {
                window.render_frame(cx);
                assert_eq!(window.find(("emoji", 0usize)).label(), Some(":runner:"));
                if keyboard {
                    window.press("enter", cx);
                } else {
                    window.click(("emoji", 0usize), cx);
                }
            })
            .unwrap();
            cx.update_window(window.into(), |_, window, cx| {
                window.render_frame(cx);
                assert!(view.read(cx).picker.is_none());
                let draft = &view.read(cx).drafts["api"];
                assert_eq!(
                    draft.sending.as_ref().unwrap().reaction,
                    Some((31, ":man-running:".into()))
                );
                assert!(draft.target.is_none());
                assert_eq!(draft.input.read(cx).value(), "draft");
                window.input("!", cx);
                assert!(
                    view.read(cx).drafts["api"]
                        .input
                        .read(cx)
                        .value()
                        .contains('!')
                );
            })
            .unwrap();
        }
    }

    #[gpui_kit::test]
    fn reactions_stay_closer_to_their_message_than_the_next_line(cx: &mut TestAppContext) {
        cx.update(init);
        let (window, view) = fixture(cx);
        cx.update_window(window.into(), |_, window, cx| {
            view.update(cx, |s, _| {
                let messages = &mut s.chats[0].messages;
                messages[0].meta.quote = Some("Earlier message".into());
                messages[1].id = 32;
                messages[1].author = messages[0].author.clone();
                messages[1].body = "Another thought".into();
                s.history.reset(2);
            });
            for compact in [false, true] {
                view.update(cx, |s, cx| {
                    s.settings.compact = compact;
                    cx.notify();
                });
                window.render_frame(cx);
                let first = ("message", 31usize);
                let quote = window.within(first).find("message-quote").bounds();
                let body = window.within(first).find("reaction-target").bounds();
                let chip = window.within(first).find(("reaction", 0usize)).bounds();
                let next = window
                    .within(("message", 32usize))
                    .find("reaction-target")
                    .bounds();
                assert!(quote.bottom() <= body.top());
                assert_eq!(chip.left(), body.left());
                assert!(chip.top() >= body.bottom());
                assert!(chip.top() - body.bottom() < next.top() - chip.bottom());
            }
            window
                .within(("message", 31usize))
                .click(("reaction", 0usize), cx);
            let draft = &view.read(cx).drafts["api"];
            assert_eq!(
                draft.sending.as_ref().unwrap().reaction,
                Some((31, ":man-running:".into()))
            );
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn scrolling_a_right_clicked_message_away_dismisses_the_picker(cx: &mut TestAppContext) {
        cx.update(init);
        let (window, view) = fixture(cx);
        cx.update_window(window.into(), |_, w, cx| {
            view.update(cx, |s, cx| {
                s.chats[0].messages[0].body = "Earlier text\n".repeat(50);
                s.history.reset(5);
                cx.notify();
            });
            w.render_frame(cx);
            w.within(("message", 4usize)).click("message-actions", cx);
            w.within(("message", 5usize))
                .right_click("reaction-target", cx);
            assert!(w.find("emoji-picker").visible());
            view.read(cx).history.scroll_to(Default::default());
            w.render_frame(cx);
            assert!(w.try_find("emoji-picker").is_none());
        })
        .unwrap();
        cx.run_until_parked();
        cx.update(|cx| assert!(view.read(cx).picker.is_none()));
    }

    #[gpui_kit::test]
    fn picker_tracks_the_message_above_and_below_without_covering_it(cx: &mut TestAppContext) {
        cx.update(init);
        let (window, view) = fixture(cx);
        cx.update_window(window.into(), |_, w, cx| {
            view.update(cx, |s, cx| {
                let messages = &mut s.chats[0].messages;
                for (i, msg) in messages.iter_mut().enumerate() {
                    msg.id = i as u32 + 1;
                    msg.body = "Test message".into();
                }
                s.history.reset(messages.len());
                cx.notify();
            });
            w.render_frame(cx);
            for id in [1usize, 3, 5] {
                let row = ("message", id);
                let text = w.within(row).find("reaction-target").bounds();
                w.within(row).right_click("reaction-target", cx);
                w.click(("emoji-category", 1usize), cx);
                let target = w.within(row).find("reaction-highlight").bounds();
                let picker = w.find("emoji-picker").bounds();
                assert!(target.contains(&text.center()));
                assert_eq!(picker.left(), text.left());
                assert!(
                    picker.top() >= px(8.) && picker.bottom() <= w.viewport_size().height - px(8.)
                );
                if target.center().y < w.viewport_size().height / 2. {
                    assert!(picker.top() > target.bottom(), "{picker:?} {target:?}");
                } else {
                    assert!(picker.bottom() < target.top(), "{picker:?} {target:?}");
                }
                for _ in 0..super::MAX_ROWS {
                    w.press("down", cx);
                }
                let current = w.find(("emoji", super::COLUMNS * super::MAX_ROWS));
                assert!(current.visible() && current.selected() == Some(true));
                w.press("escape", cx);
                assert!(w.try_find("reaction-highlight").is_none());
            }
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn more_keeps_a_visible_target_clear_at_minimum_height(cx: &mut TestAppContext) {
        cx.update(init);
        let (window, view) = fixture(cx);
        cx.simulate_window_resize(window.into(), size(px(800.), px(440.)));
        cx.update_window(window.into(), |_, w, cx| {
            view.update(cx, |s, cx| {
                let messages = &mut s.chats[0].messages;
                messages[1].id = 32;
                messages[1].author = "eli".into();
                messages[1].body = "Next".into();
                s.history.reset(2);
                cx.notify();
            });
            w.render_frame(cx);
            w.within(("message", 31usize)).click("message-actions", cx);
            w.click("more-reactions", cx);
            let msg = w.find("reaction-highlight").bounds();
            let picker = w.find("emoji-picker").bounds();
            assert!(
                picker.bottom() < msg.top() || picker.top() > msg.bottom(),
                "{msg:?} {picker:?}"
            );
            let first = w.find(("emoji", 0usize)).bounds();
            assert!(picker.contains(&first.center()));
            assert!(
                picker.bottom() <= w.viewport_size().height - px(7.),
                "{picker:?}"
            );
            let search = w.find("emoji-search").bounds();
            w.input("thanks", cx);
            w.render_frame(cx);
            assert_eq!(w.find("emoji-search").bounds(), search);
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn picker_shrinks_for_one_result_and_expands_on_clear(cx: &mut TestAppContext) {
        cx.update(init);
        let (window, _) = fixture(cx);
        let (initial, search) = cx
            .update_window(window.into(), |_, w, cx| {
                w.render_frame(cx);
                w.right_click("reaction-target", cx);
                let bounds = w.find("emoji-picker").bounds();
                let search = w.find("emoji-search").bounds();
                w.input("raised hands", cx);
                (bounds, search)
            })
            .unwrap();
        cx.update_window(window.into(), |_, w, cx| {
            w.render_frame(cx);
            let single = w.find("emoji-picker").bounds();
            assert_eq!(w.find("emoji-search").bounds(), search);
            assert!(
                initial.size.height - single.size.height
                    >= px(super::CELL * (super::MAX_ROWS - 1) as f32)
            );
            assert_eq!(single.size.width, initial.size.width);
            assert!(w.find(("emoji", 0usize)).visible());
            assert!(w.try_find(("emoji", 1usize)).is_none());
            w.input("zzz", cx);
        })
        .unwrap();
        cx.update_window(window.into(), |_, w, cx| {
            w.render_frame(cx);
            assert!(w.try_find(("emoji", 0usize)).is_none());
            assert!(w.find("emoji-picker").bounds().size.height < initial.size.height);
            w.press(
                if cfg!(target_os = "macos") {
                    "cmd-a"
                } else {
                    "ctrl-a"
                },
                cx,
            );
            w.press("backspace", cx);
        })
        .unwrap();
        cx.update_window(window.into(), |_, w, cx| {
            w.render_frame(cx);
            assert_eq!(w.find("emoji-picker").bounds(), initial);
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn right_click_opens_search_without_disturbing_a_draft(cx: &mut TestAppContext) {
        cx.update(init);
        let (window, view) = fixture(cx);
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            window.click("composer", cx);
            window.click("reaction-target", cx);
            assert!(window.try_find("emoji-picker").is_none());
            let on_text =
                gpui_kit::test::ClickOptions::new().with_offset(gpui_kit::point(px(15.), px(8.)));
            window.click_with_options("reaction-target", on_text.with_count(2), cx);
            assert!(window.try_find("emoji-picker").is_none());
            assert_eq!(
                gpui_kit::base::TextSelection::selected_text(window, cx),
                "React"
            );
            window.click_with_options(
                "reaction-target",
                on_text.with_button(gpui_kit::MouseButton::Right),
                cx,
            );
            assert!(window.find("emoji-picker").visible());
            #[cfg(target_os = "macos")]
            assert!(window.is_action_available(&crate::CloseWindow, cx));
            assert_eq!(
                view.read(cx).picker.as_ref().unwrap().origin.message(),
                Some(31)
            );
            window.press("right", cx);
            assert_eq!(window.find(("emoji", 1usize)).selected(), Some(true));
        })
        .unwrap();
        cx.update_window(window.into(), |_, window, cx| {
            window.input("raised hands", cx);
        })
        .unwrap();
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            assert_eq!(
                window.find(("emoji", 0usize)).label(),
                Some(":raised_hands:")
            );
            window.press("escape", cx);
            assert!(window.try_find("emoji-picker").is_none());
            assert_eq!(view.read(cx).drafts["api"].input.read(cx).value(), "draft");
            window.input("!", cx);
            assert!(
                view.read(cx).drafts["api"]
                    .input
                    .read(cx)
                    .value()
                    .contains('!')
            );
            window.click("message-actions", cx);
            window.click("more-reactions", cx);
            assert!(window.find("emoji-picker").visible());
            window.click("search", cx);
            window.input("api", cx);
            assert_eq!(view.read(cx).search.read(cx).value(), "api");
            assert!(window.try_find("emoji-picker").is_none());
            window.click("more-reactions", cx);
            view.update(cx, |s, _| s.chats[0].messages[0].id = 32);
            window.click(("emoji", 0usize), cx);
            assert!(view.read(cx).picker.is_none());
            assert!(view.read(cx).drafts["api"].sending.is_none());
        })
        .unwrap();
    }
}
