//! Floating emoji browser popover for message reactions and composing text.
use super::catalog::{CATEGORIES, Emoji, browse, results};
use super::*;
use gpui_kit::component::{Disableable, ElementExt, tooltip::Tooltip};
use std::{cell::Cell, rc::Rc};

const SMILE_SVG: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><circle cx="12" cy="12" r="10"/><path d="M8 14s1.5 2 4 2 4-2 4-2"/><line x1="9" x2="9.01" y1="9" y2="9"/><line x1="15" x2="15.01" y1="9" y2="9"/></svg>"#;

pub(in crate::inbox) fn smile_icon() -> Icon {
    Icon::default().data(SMILE_SVG)
}

pub(super) const COLUMNS: usize = 8;
pub(super) const CELL: f32 = 36.;
pub(super) const MAX_ROWS: usize = 5;

#[derive(Clone, Copy)]
pub(in crate::inbox) enum Origin {
    Message(u32, Point<Pixels>),
    Actions(u32, Point<Pixels>),
    Composer,
}

impl Origin {
    pub(super) fn message(self) -> Option<u32> {
        match self {
            Self::Message(id, _) | Self::Actions(id, _) => Some(id),
            Self::Composer => None,
        }
    }
}

use crate::actions::CustomEmoji;

#[derive(Clone)]
enum Tile {
    Stock(&'static Emoji),
    Custom(CustomEmoji),
}

impl Tile {
    fn code(&self) -> String {
        match self {
            Self::Stock(e) => e.code.to_owned(),
            Self::Custom(e) => format!(":{}:", e.alias),
        }
    }
}

pub(in crate::inbox) struct Picker {
    chat: String,
    pub(super) origin: Origin,
    anchor: Rc<Cell<Option<Bounds<Pixels>>>>,
    input: Entity<InputState>,
    _events: Subscription,
    category: usize,
    choices: Vec<Tile>,
    index: usize,
    scroll: UniformListScrollHandle,
}

fn browsing(query: &str) -> bool {
    query
        .chars()
        .all(|c| c.is_whitespace() || matches!(c, ':' | '_'))
}

impl Picker {
    fn reset(&mut self, choices: Vec<Tile>) {
        self.choices = choices;
        self.index = 0;
        self.scroll.scroll_to_item(0, ScrollStrategy::Top);
    }

    fn select(&mut self, category: usize, frequent: &[String], custom: &[CustomEmoji]) {
        self.category = category;
        self.reset(if category == CATEGORIES.len() {
            custom.iter().cloned().map(Tile::Custom).collect()
        } else {
            browse(CATEGORIES[category].0, frequent)
                .into_iter()
                .map(Tile::Stock)
                .collect()
        });
    }
    fn search(&mut self, query: &str, custom: &[CustomEmoji]) {
        let term = query.trim().trim_matches(':').to_lowercase();
        let (prefix, rest): (Vec<_>, Vec<_>) = custom
            .iter()
            .filter(|e| e.alias.to_lowercase().contains(&term))
            .partition(|e| e.alias.to_lowercase().starts_with(&term));
        let mut choices: Vec<_> = prefix
            .into_iter()
            .cloned()
            .map(Tile::Custom)
            .chain(results(query).into_iter().map(Tile::Stock))
            .chain(rest.into_iter().cloned().map(Tile::Custom))
            .collect();
        let exact = super::exact(&format!(":{term}:"));
        choices.sort_by_key(|tile| match tile {
            Tile::Stock(e) => !exact.is_some_and(|v| v.code == e.code),
            Tile::Custom(e) => !e.alias.eq_ignore_ascii_case(&term),
        });
        self.reset(choices);
    }
}

impl Inbox {
    pub(in crate::inbox) fn refresh_picker(&mut self, cx: &Context<Self>) {
        if let Some(p) = &mut self.picker {
            let query = p.input.read(cx).value();
            if !browsing(&query) {
                let keep = p.choices.get(p.index).map(Tile::code);
                p.search(&query, &self.emojis.catalog);
                if let Some(key) = keep
                    && let Some(i) = p.choices.iter().position(|t| t.code() == key)
                {
                    p.index = i;
                    p.scroll
                        .scroll_to_item(i / COLUMNS, ScrollStrategy::Nearest);
                }
            }
        }
    }
    pub(in crate::inbox) fn emoji_button(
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
                    .small()
                    .ghost()
                    .icon(smile_icon())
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

    pub(in crate::inbox) fn pick_emoji(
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
        self.ensure_catalog(chat, window, cx);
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
                        picker.select(
                            picker.category,
                            &inbox.frequent_reactions,
                            &inbox.emojis.catalog,
                        );
                    } else {
                        picker.search(&query, &inbox.emojis.catalog);
                    }
                    cx.notify();
                }
                InputEvent::PressEnter { .. } => {
                    if let Some(choice) = picker.choices.get(picker.index).cloned() {
                        inbox.close_picker(Some(choice), window, cx);
                    }
                }
                _ => {}
            }
        });
        input.read(cx).focus_handle(cx).focus(window, cx);
        self.context_menu = None;
        self.picker = Some(Picker {
            chat: chat.into(),
            origin,
            anchor: Rc::default(),
            input,
            _events: events,
            category: 0,
            choices: browse(None, &self.frequent_reactions)
                .into_iter()
                .map(Tile::Stock)
                .collect(),
            index: 0,
            scroll: UniformListScrollHandle::default(),
        });
        cx.notify();
    }

    fn close_picker(&mut self, choice: Option<Tile>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(picker) = self.picker.take() else {
            return;
        };
        if self.selected.as_ref() == Some(&picker.chat)
            && let Some(draft) = self.drafts.get_mut(&picker.chat)
        {
            draft.input.read(cx).focus_handle(cx).focus(window, cx);
            if let Some(emoji) = choice {
                match picker.origin.message() {
                    Some(id) => self.toggle_emoji(&picker.chat, id, &emoji.code(), window, cx),
                    None => match emoji {
                        Tile::Stock(e) => draft.insert_text(e.glyph, window, cx),
                        Tile::Custom(_) => draft.insert_text(&emoji.code(), window, cx),
                    },
                }
            }
        }
        cx.notify();
    }

    fn step_category(&mut self, step: isize, cx: &mut Context<Self>) {
        if let Some(p) = &mut self.picker
            && browsing(&p.input.read(cx).value())
        {
            let category = (p.category as isize + step).rem_euclid(
                (CATEGORIES.len() + usize::from(!self.emojis.catalog.is_empty())) as isize,
            );
            p.select(
                category as usize,
                &self.frequent_reactions,
                &self.emojis.catalog,
            );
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

    pub(in crate::inbox) fn reaction_highlight(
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

    pub(in crate::inbox) fn picker_view(&self, cx: &Context<Self>) -> Option<AnyElement> {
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
            .rounded(cx.theme().radius_lg)
            .when(cx.theme().shadow, |el| el.shadow_lg())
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
            let custom = (!self.emojis.catalog.is_empty()).then_some((None, "✦", "Custom emoji"));
            for (i, &(_, icon, label)) in CATEGORIES.iter().chain(custom.iter()).enumerate() {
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
                                p.select(i, &s.frequent_reactions, &s.emojis.catalog);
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
                            let icon = match emoji {
                                Tile::Stock(e) => div().child(e.glyph).into_any_element(),
                                Tile::Custom(e) => inbox.custom_icon(e, cx),
                            };
                            let emoji = emoji.clone();
                            let code = emoji.code();
                            line = line.child(
                                div()
                                    .id(("emoji", index))
                                    .test_support()
                                    .role(Role::Button)
                                    .aria_label(code.clone())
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
                                    .child(icon)
                                    .tooltip(move |w, cx| Tooltip::new(code.clone()).build(w, cx))
                                    .on_click(cx.listener(move |s, _, window, cx| {
                                        s.close_picker(Some(emoji.clone()), window, cx)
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
                        p.choices[p.index].code(),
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
                    let (from, to) = if above {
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
