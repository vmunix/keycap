mod syntaxes;
use super::{Inbox, emoji::Glyph};
use crate::{
    chat::Message,
    content::{self, Block, InlineKind, InlineSpan, Link},
};
use gpui_kit::{
    base::{SelectableText, TextView},
    component::{
        ActiveTheme, InteractiveElementExt as _, Sizable,
        button::{Button, ButtonVariants as _},
        highlighter::{HighlightTheme, SyntaxColors},
        label::Label,
    },
    prelude::*,
    *,
};
use std::{collections::HashMap, ops::Range, sync::Arc, sync::LazyLock, time::Duration};
use syntect::{
    easy::HighlightLines,
    highlighting::ThemeSet,
    parsing::{ParseState, Scope, ScopeStack},
    util::LinesWithEndings,
};

type Highlights = Vec<(Range<usize>, HighlightStyle)>;

impl Inbox {
    // Match the default label height, with room for larger message fonts.
    pub(super) fn prose_line_height(&self) -> Rems {
        rems(1.25 * self.settings.message_size().0.max(1.))
    }

    pub(super) fn message_content(
        &self,
        chat: &crate::chat::Conversation,
        msg: &Message,
        strip_height: Option<Rems>,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let settings = &self.settings;
        let repository = settings.repository_for(&chat.id);
        let query = self
            .panel_is(super::PanelKind::Find)
            .then(|| self.tool_input.read(cx).value().trim().to_lowercase())
            .filter(|q| !q.is_empty());
        let highlight_color = cx.theme().primary.opacity(0.28);
        let mention_color = cx.theme().primary.opacity(0.20);
        let style = Prose {
            inbox: self,
            msg,
            repository,
            query: query.as_deref(),
            highlight_color,
            mention_color,
        };
        let blocks = if settings.code_blocks {
            content::blocks(&msg.body)
        } else {
            content::prose_and_quotes(&msg.body)
        };
        let mut view = div()
            .flex()
            .flex_col()
            .gap_2()
            .min_w_0()
            .children(self.emoji_loader(msg, cx))
            .when(!settings.font_family.is_empty(), |view| {
                view.font_family(settings.font_family.clone())
            });
        // The column gap separates blocks. Only the outer edges need padding.
        // Center a first line of prose on the actions, but let code use its own inset.
        if matches!(blocks.first(), Some(Block::Code { .. })) {
            view = view.pt_1();
        } else if let Some(height) = strip_height {
            view = view.pt((height - self.prose_line_height()) / 2.);
        }
        if matches!(blocks.last(), Some(Block::Code { .. })) {
            view = view.pb_1();
        }
        for (i, block) in blocks.into_iter().enumerate() {
            // Give each fence an independent scroll position and copy target.
            let row = div().id(("part", i)).test_support().min_w_0();
            view = view.child(match block {
                Block::Code { language, source } => row.child(snippet(
                    language,
                    source,
                    settings.syntax,
                    settings.diffs,
                    query.as_deref(),
                    highlight_color,
                    cx,
                )),
                Block::Prose(text) => row.child(style.render(text)),
                Block::Quote(raw) => {
                    let text = content::strip_quote_markers(raw);
                    row.child(
                        div()
                            .id("blockquote")
                            .test_support()
                            .pl_3()
                            .py_0p5()
                            .border_l_2()
                            .border_color(cx.theme().border)
                            .text_color(cx.theme().muted_foreground)
                            .child(style.render(&text)),
                    )
                }
            });
        }
        view
    }
}

pub(super) fn has_self_mention(body: &str, username: &str) -> bool {
    if username.is_empty() || !body.contains('@') {
        return false;
    }
    // Fast zero-allocation pre-filter before running prose/link/span parsing.
    let needle = username.as_bytes();
    let bytes = body.as_bytes();
    let is_word = |b: u8| b.is_ascii_alphanumeric() || b == b'_';
    let mut candidate = false;
    let mut pos = 0;
    while let Some(rel) = body[pos..].find('@') {
        let at = pos + rel;
        let start = at + 1;
        let end = start + needle.len();
        if (at == 0 || !is_word(bytes[at - 1]))
            && end <= bytes.len()
            && bytes[start..end].eq_ignore_ascii_case(needle)
            && (end == bytes.len() || !is_word(bytes[end]))
        {
            candidate = true;
            break;
        }
        pos = start;
    }
    if !candidate {
        return false;
    }
    content::prose(body).any(|text| {
        let links = content::links(text, "");
        let spans = if aligned(text) {
            Vec::new()
        } else {
            content::inline_spans(text, &links)
        };
        !find_self_mentions(text, username, &links, &spans).is_empty()
    })
}

fn find_self_mentions(
    text: &str,
    username: &str,
    links: &[Link],
    spans: &[InlineSpan],
) -> Vec<Range<usize>> {
    if username.is_empty() {
        return Vec::new();
    }
    let needle = username.to_ascii_lowercase();
    let bytes = text.as_bytes();
    let is_word = |b: u8| b.is_ascii_alphanumeric() || b == b'_';
    let excluded = |range: &Range<usize>| {
        links
            .iter()
            .any(|l| range.start < l.range.end && range.end > l.range.start)
            || spans.iter().any(|s| {
                s.kind == InlineKind::Code && range.start < s.outer.end && range.end > s.outer.start
            })
    };
    let mut ranges = Vec::new();
    let mut i = 0;
    while let Some(rel) = text[i..].find('@') {
        let start = i + rel;
        let preceded_by_word = start > 0 && is_word(bytes[start - 1]);
        let name_start = start + 1;
        let name_end = name_start + needle.len();
        if !preceded_by_word
            && name_end <= text.len()
            && text.is_char_boundary(name_end)
            && text[name_start..name_end].eq_ignore_ascii_case(&needle)
            && (name_end == text.len() || !is_word(bytes[name_end]))
        {
            let range = start..name_end;
            if !excluded(&range) {
                ranges.push(range);
            }
            i = name_end;
        } else {
            i = name_start;
        }
    }
    ranges
}

/// Settings shared by the text blocks of one message.
struct Prose<'a> {
    inbox: &'a Inbox,
    msg: &'a Message,
    repository: &'a str,
    query: Option<&'a str>,
    highlight_color: Hsla,
    mention_color: Hsla,
}

/// Generated markup that replaces a `:name:` in the text.
struct InlineEmoji {
    range: Range<usize>,
    html: String,
    picture: Option<(String, Arc<RenderImage>)>,
}

impl Prose<'_> {
    fn emojis(
        &self,
        text: &str,
        links: &[Link],
        spans: &[InlineSpan],
        matches: &[Range<usize>],
    ) -> Vec<InlineEmoji> {
        if self.msg.meta.emojis.is_empty() {
            return Vec::new();
        }
        let overlaps = |a: &Range<usize>, b: &Range<usize>| a.start < b.end && b.start < a.end;
        let settings = &self.inbox.settings;
        let ui_scale = f32::from(settings.ui_scale) / 100.;
        // Like Keybase, enlarge an emoji sent on its own.
        let scale = |range: &Range<usize>| {
            if self.msg.body.trim() == &text[range.clone()] {
                2.4
            } else {
                1.4
            }
        };
        content::shortcodes(text)
            .into_iter()
            .filter(|range| {
                !links.iter().any(|l| overlaps(range, &l.range))
                    && !spans
                        .iter()
                        .any(|s| s.kind == InlineKind::Code && overlaps(range, &s.outer))
                    // Keep the name readable where Find matched it.
                    && !matches.iter().any(|m| overlaps(range, m))
            })
            .filter_map(|range| {
                let name = &text[range.clone()];
                let glyph = self
                    .inbox
                    .custom_emoji(&self.msg.meta, name.trim_matches(':'))?;
                let mut html = String::new();
                let mut picture = None;
                match glyph {
                    Glyph::Text(glyph) => escape(&mut html, glyph),
                    Glyph::Picture(key, image) => {
                        let height = f32::from(settings.font_size) * ui_scale * scale(&range);
                        let size = image.size(0);
                        let aspect = size.width.0 as f32 / size.height.0.max(1) as f32;
                        let width = height * aspect.clamp(0.25, 4.);
                        let url = format!("keycap-emoji:{}/{}", key.chat, key.message);
                        html.push_str("<img src=\"");
                        escape(&mut html, &url);
                        html.push_str("\" alt=\"");
                        escape(&mut html, name);
                        html.push_str(&format!(
                            "\" width=\"{width:.1}\" height=\"{height:.1}\" align=\"middle\">"
                        ));
                        picture = Some((url, image.clone()));
                    }
                }
                Some(InlineEmoji {
                    range,
                    html,
                    picture,
                })
            })
            .collect()
    }

    fn render(&self, text: &str) -> AnyElement {
        let Self {
            repository,
            query,
            highlight_color,
            mention_color,
            ..
        } = *self;
        let settings = &self.inbox.settings;
        let me = self.inbox.username.as_deref();
        let links = if settings.links {
            content::links(text, repository)
        } else {
            Vec::new()
        };
        let spans = if aligned(text) {
            Vec::new()
        } else {
            content::inline_spans(text, &links)
        };
        let raw_matches = query.map(|q| find_ranges(text, q)).unwrap_or_default();
        let self_mentions = me
            .map(|u| find_self_mentions(text, u, &links, &spans))
            .unwrap_or_default();
        let mention_styles: Highlights = self_mentions
            .iter()
            .map(|range| {
                (
                    range.clone(),
                    HighlightStyle {
                        background_color: Some(mention_color),
                        font_weight: Some(FontWeight::SEMIBOLD),
                        ..Default::default()
                    },
                )
            })
            .collect();
        let matches = merge_highlights(&mention_styles, &raw_matches, highlight_color);
        let emojis = self.emojis(text, &links, &spans, &raw_matches);
        if links.is_empty() && spans.is_empty() && emojis.is_empty() {
            if matches.is_empty() {
                Label::new(text.to_owned())
                    .line_height(self.inbox.prose_line_height())
                    .selectable(true)
                    .into_any_element()
            } else {
                div()
                    .line_height(self.inbox.prose_line_height())
                    .child(
                        SelectableText::new("prose", text.to_owned())
                            .in_paint_order()
                            .highlights(matches),
                    )
                    .into_any_element()
            }
        } else if aligned(text) {
            // TextView collapses whitespace. Keep the original log selectable
            // and put its clickable references on a separate line.
            let targets = links.iter().enumerate().map(|(i, link)| {
                let url = link.url.clone();
                Button::new(("log-link", i))
                    .xsmall()
                    .label(text[link.range.clone()].to_owned())
                    .on_click(move |_, _, cx| cx.open_url(url.as_str()))
            });
            div()
                .flex()
                .flex_col()
                .gap_1()
                .line_height(self.inbox.prose_line_height())
                .child(
                    SelectableText::new("log", text.to_owned())
                        .in_paint_order()
                        .highlights(matches),
                )
                .child(div().flex().flex_wrap().gap_1().children(targets))
                .into_any_element()
        } else {
            let (active_ranges, mark_color) = if !raw_matches.is_empty() {
                (raw_matches.as_slice(), Some(hex_color(highlight_color)))
            } else if !self_mentions.is_empty() {
                (self_mentions.as_slice(), Some(hex_color(mention_color)))
            } else {
                (&[][..], None)
            };
            let pictures: HashMap<String, Arc<RenderImage>> =
                emojis.iter().filter_map(|e| e.picture.clone()).collect();
            TextView::html(
                "links",
                rich_text(
                    text,
                    &links,
                    &spans,
                    &emojis,
                    active_ranges,
                    mark_color.as_deref(),
                ),
            )
            .line_height(self.inbox.prose_line_height())
            .selectable(true)
            .image_source(move |uri| match pictures.get(uri.as_ref()) {
                Some(image) => image.clone().into(),
                // Never let the view fetch a URL by itself.
                None => ImageSource::Custom(Arc::new(|_, _| None)),
            })
            .into_any_element()
        }
    }
}

/// Find non-overlapping case-insensitive UTF-8 byte ranges in `text`.
/// Flattens multi-char lowercase expansions (such as `'İ'`) to stay aligned
/// with `Goal::Find` (`str::to_lowercase().contains`).
fn find_ranges(text: &str, needle_lower: &str) -> Vec<Range<usize>> {
    let needle: Vec<char> = needle_lower.chars().collect();
    if needle.is_empty() {
        return Vec::new();
    }
    let mut flat = Vec::with_capacity(text.len());
    for (start, ch) in text.char_indices() {
        let end = start + ch.len_utf8();
        for lower in ch.to_lowercase() {
            flat.push((start, end, lower));
        }
    }
    let mut ranges = Vec::new();
    let mut i = 0;
    while i + needle.len() <= flat.len() {
        if flat[i..i + needle.len()]
            .iter()
            .zip(&needle)
            .all(|(&(_, _, c), &want)| c == want)
        {
            let start = flat[i].0;
            let end = flat[i + needle.len() - 1].1;
            ranges.push(start..end);
            while i < flat.len() && flat[i].0 < end {
                i += 1;
            }
        } else {
            i += 1;
        }
    }
    ranges
}

fn hex_color(color: Hsla) -> String {
    let rgba = color.to_rgb();
    let byte = |v: f32| (v.clamp(0., 1.) * 255.).round() as u8;
    format!(
        "#{:02x}{:02x}{:02x}{:02x}",
        byte(rgba.r),
        byte(rgba.g),
        byte(rgba.b),
        byte(rgba.a)
    )
}

fn aligned(text: &str) -> bool {
    text.contains("  ") || text.contains('\t') || text.lines().any(|line| line.starts_with(' '))
}

fn escape(out: &mut String, value: &str) {
    for ch in value.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\n' => out.push_str("<br>"),
            _ => out.push(ch),
        }
    }
}

/// Build only text, validated web anchors, inline formatting, loaded custom
/// emoji, and internal Find marks. User markup must stay literal, in
/// particular image tags.
fn rich_text(
    text: &str,
    links: &[Link],
    spans: &[InlineSpan],
    emojis: &[InlineEmoji],
    matches: &[Range<usize>],
    mark_color: Option<&str>,
) -> String {
    fn emit_text(
        out: &mut String,
        text: &str,
        segment: Range<usize>,
        matches: &[Range<usize>],
        mark_color: Option<&str>,
    ) {
        let Some(color) = mark_color else {
            escape(out, &text[segment]);
            return;
        };
        let mut pos = segment.start;
        for m in matches {
            if m.end <= pos {
                continue;
            }
            if m.start >= segment.end {
                break;
            }
            let start = m.start.max(pos);
            let end = m.end.min(segment.end);
            if start > pos {
                escape(out, &text[pos..start]);
            }
            out.push_str("<mark color=\"");
            out.push_str(color);
            out.push_str("\">");
            escape(out, &text[start..end]);
            out.push_str("</mark>");
            pos = end;
        }
        if pos < segment.end {
            escape(out, &text[pos..segment.end]);
        }
    }
    let emit_segment = |out: &mut String, segment: Range<usize>| {
        let mut pos = segment.start;
        // Formatting can split a name. Only replace a whole one.
        for emoji in emojis
            .iter()
            .filter(|e| segment.start <= e.range.start && e.range.end <= segment.end)
        {
            emit_text(out, text, pos..emoji.range.start, matches, mark_color);
            out.push_str(&emoji.html);
            pos = emoji.range.end;
        }
        emit_text(out, text, pos..segment.end, matches, mark_color);
    };
    let mut out = String::from("<p>");
    let mut offset = 0;
    let mut li = 0;
    let mut si = 0;
    while li < links.len() || si < spans.len() {
        let take_link = match (links.get(li), spans.get(si)) {
            (Some(l), Some(s)) => l.range.start <= s.outer.start,
            (Some(_), None) => true,
            (None, Some(_)) => false,
            (None, None) => break,
        };
        if take_link {
            let link = &links[li];
            li += 1;
            if link.range.start < offset {
                continue;
            }
            emit_segment(&mut out, offset..link.range.start);
            out.push_str("<a href=\"");
            escape(&mut out, link.url.as_str());
            out.push_str("\">");
            emit_segment(&mut out, link.range.clone());
            out.push_str("</a>");
            offset = link.range.end;
        } else {
            let span = &spans[si];
            si += 1;
            if span.outer.start < offset {
                continue;
            }
            emit_segment(&mut out, offset..span.outer.start);
            let (open, close) = match span.kind {
                InlineKind::Code => ("<code>", "</code>"),
                InlineKind::Bold => ("<b>", "</b>"),
                InlineKind::Italic => ("<i>", "</i>"),
                InlineKind::Strike => ("<s>", "</s>"),
            };
            out.push_str(open);
            emit_segment(&mut out, span.inner.clone());
            out.push_str(close);
            offset = span.outer.end;
        }
    }
    emit_segment(&mut out, offset..text.len());
    out.push_str("</p>");
    out
}

fn merge_highlights(base: &Highlights, matches: &[Range<usize>], bg: Hsla) -> Highlights {
    if matches.is_empty() {
        return base.clone();
    }
    let mut points = Vec::with_capacity(base.len() * 2 + matches.len() * 2);
    for (r, _) in base {
        points.push(r.start);
        points.push(r.end);
    }
    for r in matches {
        points.push(r.start);
        points.push(r.end);
    }
    points.sort_unstable();
    points.dedup();
    let mut out = Vec::new();
    let mut bi = 0;
    let mut mi = 0;
    for pair in points.windows(2) {
        let (start, end) = (pair[0], pair[1]);
        if start == end {
            continue;
        }
        while bi < base.len() && base[bi].0.end <= start {
            bi += 1;
        }
        while mi < matches.len() && matches[mi].end <= start {
            mi += 1;
        }
        let in_base = bi < base.len() && base[bi].0.start <= start && base[bi].0.end >= end;
        let in_match = mi < matches.len() && matches[mi].start <= start && matches[mi].end >= end;
        match (in_base, in_match) {
            (true, true) => {
                let mut style = base[bi].1;
                style.background_color = Some(bg);
                out.push((start..end, style));
            }
            (true, false) => out.push((start..end, base[bi].1)),
            (false, true) => out.push((
                start..end,
                HighlightStyle {
                    background_color: Some(bg),
                    ..Default::default()
                },
            )),
            (false, false) => {}
        }
    }
    out
}

#[derive(Default)]
struct CopyState {
    copied: bool,
    _reset: Option<Task<()>>,
}

#[derive(IntoElement)]
struct CopyButton {
    text: SharedString,
}

impl RenderOnce for CopyButton {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let state = window.use_state(cx, |_, _| CopyState::default());
        let copied = state.read(cx).copied;
        let text = self.text;
        Button::new("copy")
            .xsmall()
            .ghost()
            .label(if copied { "Copied" } else { "Copy" })
            .when(copied, |b| b.text_color(cx.theme().green))
            .on_click(move |_, _, cx| {
                cx.write_to_clipboard(ClipboardItem::new_string(text.to_string()));
                state.update(cx, |s, cx| {
                    s.copied = true;
                    let delay = cx.background_executor().timer(Duration::from_millis(1500));
                    s._reset = Some(cx.spawn(async move |this, cx| {
                        delay.await;
                        let _ = this.update(cx, |s, cx| {
                            s.copied = false;
                            s._reset = None;
                            cx.notify();
                        });
                    }));
                    cx.notify();
                });
            })
    }
}

fn snippet(
    language: &str,
    source: &str,
    syntax: bool,
    diffs: bool,
    query: Option<&str>,
    highlight_color: Hsla,
    cx: &App,
) -> impl IntoElement + use<> {
    let theme = cx.theme();
    let language = language.to_ascii_lowercase();
    let patch = matches!(language.as_str(), "diff" | "patch");
    let code: SharedString = source.to_owned().into();
    let copy = CopyButton { text: code.clone() };
    let dark = theme.is_dark();
    let matches = query.map(|q| find_ranges(source, q)).unwrap_or_default();
    let active_cfg = if dark {
        &theme.dark_theme
    } else {
        &theme.light_theme
    };
    let content = if syntax && !patch && !language.is_empty() && source.len() <= 32 * 1024 {
        Syntax {
            code,
            language: language.clone(),
            dark,
            theme_name: theme.theme_name().clone(),
            highlight_theme: active_cfg
                .highlight
                .is_some()
                .then(|| theme.highlight_theme.clone()),
            matches,
            highlight_color,
        }
        .into_any_element()
    } else {
        let base = if diffs && patch {
            diff_styles(source, DiffColors::from_theme(theme))
        } else {
            Vec::new()
        };
        let ranges = merge_highlights(&base, &matches, highlight_color);
        SelectableText::new("selection", code)
            .in_paint_order()
            .highlights(ranges)
            .into_any_element()
    };
    let lines = source.lines().count().max(1);
    let lang = if language.is_empty() {
        "CODE".to_owned()
    } else {
        language.to_ascii_uppercase()
    };
    let label = format!("{lang} · {lines}L");
    div()
        .id("code-block")
        .test_support()
        .rounded(theme.radius)
        .border_1()
        .border_color(theme.border)
        .overflow_hidden()
        .bg(theme.muted)
        .child(
            div()
                .px_3()
                .py_1()
                .bg(theme.sidebar)
                .border_b_1()
                .border_color(theme.border.opacity(0.75))
                .flex()
                .justify_between()
                .items_center()
                .text_xs()
                .text_color(theme.muted_foreground)
                .child(
                    div()
                        .font_family(theme.mono_font_family.clone())
                        .font_weight(FontWeight::MEDIUM)
                        .child(label),
                )
                .child(copy),
        )
        .child(
            div()
                .id("code")
                .px_3()
                .py_2()
                .flex()
                .overflow_x_scroll()
                .lock_scroll_axis()
                .test_support()
                .font_family(theme.mono_font_family.clone())
                .whitespace_nowrap()
                .child(
                    div()
                        .id("snippet")
                        .test_support()
                        .line_height(rems(1.25))
                        .flex_shrink_0()
                        .role(Role::Label)
                        .aria_value(source.to_owned())
                        .child(content),
                ),
        )
}

#[derive(Clone, Copy)]
struct DiffColors {
    add: Hsla,
    remove: Hsla,
    hunk: Hsla,
    header: Hsla,
}

impl DiffColors {
    fn from_theme(theme: &gpui_kit::component::Theme) -> Self {
        let dark = theme.is_dark();
        Self {
            add: Inbox::readable_accent(theme.green, dark),
            remove: Inbox::readable_accent(theme.red, dark),
            hunk: Inbox::readable_accent(theme.blue, dark),
            header: theme.muted_foreground,
        }
    }
}

fn diff_styles(source: &str, palette: DiffColors) -> Highlights {
    let mut start = 0;
    let mut spans = Vec::new();
    let mut in_hunk = false;
    for line in source.split_inclusive('\n') {
        let end = start + line.trim_end_matches(['\r', '\n']).len();
        if line.starts_with("diff --git ") {
            in_hunk = false;
        } else if line.starts_with("@@") {
            in_hunk = true;
        }
        let color = if !in_hunk
            && (line.starts_with("+++ ")
                || line.starts_with("--- ")
                || line.starts_with("diff --git "))
        {
            Some(palette.header)
        } else {
            match line.as_bytes()[0] {
                b'+' => Some(palette.add),
                b'-' => Some(palette.remove),
                b'@' if line.starts_with("@@") => Some(palette.hunk),
                _ => None,
            }
        };
        if let Some(color) = color {
            spans.push((
                start..end,
                HighlightStyle {
                    color: Some(color),
                    background_color: Some(color.opacity(0.12)),
                    ..Default::default()
                },
            ));
        }
        start += line.len();
    }
    spans
}

#[derive(IntoElement, Clone)]
struct Syntax {
    code: SharedString,
    language: String,
    dark: bool,
    theme_name: SharedString,
    highlight_theme: Option<Arc<HighlightTheme>>,
    matches: Vec<Range<usize>>,
    highlight_color: Hsla,
}

#[derive(Clone, PartialEq)]
struct SyntaxKey {
    code: SharedString,
    language: String,
    dark: bool,
    theme_name: SharedString,
    highlight_theme: Option<Arc<HighlightTheme>>,
}

struct CachedSyntax {
    input: SyntaxKey,
    highlights: Highlights,
    _task: Task<()>,
}

impl RenderOnce for Syntax {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        // Highlight only visible snippets. Keep regex compilation and parsing
        // off the UI thread, and drop the cache when the row leaves the list.
        let key = SyntaxKey {
            code: self.code.clone(),
            language: self.language.clone(),
            dark: self.dark,
            theme_name: self.theme_name.clone(),
            highlight_theme: self.highlight_theme.clone(),
        };
        let state = window.use_state(cx, |_, _| None::<CachedSyntax>);
        if state.read(cx).as_ref().is_none_or(|s| s.input != key) {
            state.update(cx, |state, cx| {
                let input = self.clone();
                let worker = cx.background_spawn(async move { input.highlight() });
                let task = cx.spawn(async move |this, cx| {
                    let highlights = worker.await;
                    let _ = this.update(cx, |state, cx| {
                        if let Some(state) = state {
                            state.highlights = highlights;
                            cx.notify();
                        }
                    });
                });
                *state = Some(CachedSyntax {
                    input: key,
                    highlights: Vec::new(),
                    _task: task,
                });
            });
        }
        let ranges = merge_highlights(
            &state.read(cx).as_ref().unwrap().highlights,
            &self.matches,
            self.highlight_color,
        );
        SelectableText::new("selection", self.code)
            .in_paint_order()
            .highlights(ranges)
    }
}

fn semantic_scope_name(scope: Scope) -> Option<&'static str> {
    semantic_scope_name_str(&scope.build_string())
}

fn semantic_scope_name_str(scope: &str) -> Option<&'static str> {
    let is = |prefix: &str| {
        scope == prefix
            || scope
                .strip_prefix(prefix)
                .is_some_and(|rest| rest.starts_with('.'))
    };
    if is("meta.preprocessor") {
        return Some("preproc");
    }
    if is("meta.mapping.key") {
        return Some("property");
    }
    if is("punctuation.definition.string")
        || is("punctuation.definition.comment")
        || is("invalid")
        || is("meta")
        || is("source")
        || is("text")
    {
        return None;
    }
    Some(
        if is("comment.block.documentation") || is("comment.line.documentation") {
            "comment.doc"
        } else if is("comment") {
            "comment"
        } else if is("constant.character.escape") {
            "string.escape"
        } else if is("string.regexp") {
            "string.regex"
        } else if is("string") {
            "string"
        } else if is("constant.numeric") {
            "number"
        } else if is("constant.language.boolean") {
            "boolean"
        } else if is("constant") || is("support.constant") || is("entity.name.constant") {
            "constant"
        } else if is("keyword.operator") {
            "operator"
        } else if is("keyword.control.import") {
            "preproc"
        } else if is("keyword") || is("storage.modifier") {
            "keyword"
        } else if is("storage.type") {
            let is_decl = scope.strip_prefix("storage.type.").is_some_and(|rest| {
                rest.split('.').any(|seg| {
                    matches!(
                        seg,
                        "class"
                            | "enum"
                            | "function"
                            | "impl"
                            | "interface"
                            | "module"
                            | "namespace"
                            | "struct"
                            | "trait"
                            | "type"
                            | "let"
                            | "var"
                            | "const"
                    )
                })
            });
            if is_decl { "keyword" } else { "type" }
        } else if is("entity.name.function") || is("support.function") || is("variable.function") {
            "function"
        } else if is("entity.name.type")
            || is("entity.name.class")
            || is("entity.name.struct")
            || is("entity.name.enum")
            || is("entity.name.trait")
            || is("entity.name.interface")
            || is("entity.other.inherited-class")
            || is("support.type")
            || is("support.class")
        {
            "type"
        } else if is("entity.name.tag") {
            "tag"
        } else if is("entity.other.attribute-name") {
            "attribute"
        } else if is("entity.name.label") {
            "label"
        } else if is("entity.name.section") || is("markup.heading") {
            "title"
        } else if is("variable.language") {
            "variable.special"
        } else if is("variable.other.member")
            || is("variable.other.property")
            || is("support.variable.property")
        {
            "property"
        } else if is("variable") {
            "variable"
        } else if is("markup.bold") {
            "emphasis.strong"
        } else if is("markup.italic") {
            "emphasis"
        } else if is("markup.underline.link") {
            "link_uri"
        } else if is("markup.raw") {
            "text.literal"
        } else if is("punctuation.section") || is("punctuation.definition.block") {
            "punctuation.bracket"
        } else if is("punctuation.separator") || is("punctuation.terminator") {
            "punctuation.delimiter"
        } else if is("punctuation") {
            "punctuation"
        } else {
            return None;
        },
    )
}

impl Syntax {
    fn highlight(&self) -> Highlights {
        let set = syntaxes::syntax_set();
        let tag = match self.language.as_str() {
            "shell" | "bash" | "zsh" => "sh",
            "jsx" => "js",
            "typescript" => "ts",
            "yml" => "yaml",
            "docker" => "dockerfile",
            other => other,
        };
        let Some(syntax) = set.find_syntax_by_token(tag) else {
            return Vec::new();
        };
        if let Some(theme) = &self.highlight_theme {
            let colors = &theme.style.syntax;
            if colors != &SyntaxColors::default() {
                let mut parser = ParseState::new(syntax);
                let mut scopes = ScopeStack::new();
                let mut names = HashMap::<Scope, Option<&'static str>>::new();
                let mut spans: Highlights = Vec::new();
                let default_style = HighlightStyle {
                    color: theme.style.editor_foreground,
                    ..Default::default()
                };
                let mut push = |range: Range<usize>, scopes: &ScopeStack| {
                    if range.is_empty() {
                        return;
                    }
                    let style = scopes
                        .scopes
                        .iter()
                        .rev()
                        .find_map(|scope| {
                            let name = *names
                                .entry(*scope)
                                .or_insert_with(|| semantic_scope_name(*scope));
                            name.and_then(|n| colors.style(n))
                        })
                        .unwrap_or(default_style);
                    match spans.last_mut() {
                        Some((last, last_style))
                            if last.end == range.start && *last_style == style =>
                        {
                            last.end = range.end;
                        }
                        _ => spans.push((range, style)),
                    }
                };
                let mut offset = 0;
                for line in LinesWithEndings::from(&self.code) {
                    if let Ok(ops) = parser.parse_line(line, set) {
                        let mut cursor = 0;
                        for (index, op) in ops {
                            push(offset + cursor..offset + index, &scopes);
                            let _ = scopes.apply(&op);
                            cursor = index;
                        }
                        push(offset + cursor..offset + line.len(), &scopes);
                    } else {
                        push(offset..offset + line.len(), &scopes);
                    }
                    offset += line.len();
                }
                return spans;
            }
        }
        static THEMES: LazyLock<ThemeSet> = LazyLock::new(ThemeSet::load_defaults);
        let theme = if self.dark {
            "base16-ocean.dark"
        } else {
            "InspiredGitHub"
        };
        let mut highlighter = HighlightLines::new(syntax, &THEMES.themes[theme]);
        let mut spans = Vec::new();
        let mut start = 0;
        for line in LinesWithEndings::from(&self.code) {
            let Ok(parts) = highlighter.highlight_line(line, set) else {
                break;
            };
            for (style, text) in parts {
                let c = style.foreground;
                let color = rgb(u32::from_be_bytes([0, c.r, c.g, c.b]));
                spans.push((
                    start..start + text.len(),
                    HighlightStyle {
                        color: Some(color.into()),
                        ..Default::default()
                    },
                ));
                start += text.len();
            }
        }
        spans
    }
}

#[cfg(test)]
mod tests {
    use super::{Syntax, diff_styles, rich_text};
    use crate::content::{inline_spans, links};

    #[gpui_kit::test]
    fn link_click_opens_only_the_resolved_web_target(cx: &mut gpui_kit::TestAppContext) {
        use gpui_kit::{AppContext, base::Root, point, px, size, test::TestWindowExt};
        cx.update(crate::init);
        let window = cx.open_window(size(px(940.), px(620.)), |window, cx| {
            let mut chats = crate::preview::conversations();
            chats.truncate(1);
            chats[0].messages.truncate(1);
            chats[0].messages[0].body = "owner/project#42".into();
            let view = cx.new(|cx| {
                let mut inbox = super::Inbox::new(chats, window, cx);
                inbox.settings.links = true;
                inbox
            });
            Root::new(view, window, cx)
        });
        cx.update_window(window.into(), |_, window, cx| window.render_frame(cx))
            .unwrap();
        cx.run_until_parked();
        assert!(cx.opened_url().is_none());
        cx.update_window(window.into(), |_, window, cx| {
            window.click_at(("part", 0usize), point(px(8.), px(9.)), cx);
        })
        .unwrap();
        assert_eq!(
            cx.opened_url().as_deref(),
            Some("https://github.com/owner/project/issues/42")
        );
    }

    #[test]
    fn preserve_log_whitespace_with_links() {
        assert!(super::aligned("  check https://example.org"));
        assert!(super::aligned("ok  https://example.org"));
        assert!(super::aligned("ok\n https://example.org"));
        assert!(!super::aligned("check https://example.org"));
    }

    #[test]
    fn only_generated_anchors_are_markup() {
        let text = "https://example.org/?a=1&b=2\n<img src=\"hidden\">";
        let found = links(text, "");
        let spans = inline_spans(text, &found);
        let html = rich_text(text, &found, &spans, &[], &[], None);
        assert!(html.contains("href=\"https://example.org/?a=1&amp;b=2\""));
        assert!(html.contains("<br>&lt;img src=&quot;hidden&quot;&gt;"));
        let matches = super::find_ranges(text, "example");
        let marked = rich_text(text, &found, &spans, &[], &matches, Some("#11223344"));
        assert!(marked.contains("<mark color=\"#11223344\">example</mark>"));
    }

    #[test]
    fn emoji_images_fit_inside_formatting_and_keep_split_names_literal() {
        let text = "*:a: b* :c_d: <img>";
        let spans = inline_spans(text, &[]);
        let emoji = |name: &str| {
            let start = text.find(name).unwrap();
            super::InlineEmoji {
                range: start..start + name.len(),
                html: "<img src=\"x\">".into(),
                picture: None,
            }
        };
        let emojis = [emoji(":a:"), emoji(":c_d:")];
        assert_eq!(
            rich_text(text, &[], &spans, &emojis, &[], None),
            "<p><b><img src=\"x\"> b</b> <img src=\"x\"> &lt;img&gt;</p>"
        );
        // The bold span ends inside this name.
        let split = [emoji("b* :c")];
        assert_eq!(
            rich_text(text, &[], &spans, &split, &[], None),
            "<p><b>:a: b</b> :c_d: &lt;img&gt;</p>"
        );
    }

    #[test]
    fn diff_preserves_context_and_utf8_offsets() {
        let palette = super::DiffColors {
            add: gpui_kit::rgb(0xa6e3a1).into(),
            remove: gpui_kit::rgb(0xf38ba8).into(),
            hunk: gpui_kit::rgb(0x89b4fa).into(),
            header: gpui_kit::rgb(0xa6adc8).into(),
        };
        let text = "@@ -1 +1 @@\n context\n-🔧 old\n+🎉 new";
        let spans = diff_styles(text, palette);
        assert_eq!(spans.len(), 3);
        assert_eq!(&text[spans[1].0.clone()], "-🔧 old");
        assert_eq!(&text[spans[2].0.clone()], "+🎉 new");
        assert_ne!(spans[1].1.color, spans[2].1.color);

        let headers = "--- a/file\n+++ b/file\n@@ -1 +1 @@\n--- sql comment\n+new";
        let header_spans = diff_styles(headers, palette);
        assert_eq!(header_spans[0].1.color, header_spans[1].1.color);
        assert_ne!(header_spans[0].1.color, header_spans[3].1.color);
        assert_ne!(header_spans[1].1.color, header_spans[4].1.color);
    }

    #[test]
    fn syntax_spans_cover_multiline_unicode_source() {
        let input = Syntax {
            code: "fn main() {\n  let s = \"🪴\";\n}".into(),
            language: "rs".into(),
            dark: false,
            theme_name: "Default Light".into(),
            highlight_theme: None,
            matches: Vec::new(),
            highlight_color: gpui_kit::Hsla::default(),
        };
        let spans = input.highlight();
        let fragments: String = spans
            .iter()
            .map(|(range, _)| &input.code[range.clone()])
            .collect();
        assert_eq!(fragments, input.code.as_ref());
        assert!(
            spans
                .windows(2)
                .any(|parts| parts[0].1.color != parts[1].1.color)
        );
    }

    #[gpui_kit::test]
    fn theme_highlight_colors_drive_syntax_highlighting(cx: &mut gpui_kit::TestAppContext) {
        cx.update(crate::init);
        let highlight_theme = cx.update(|cx| {
            let mocha = crate::themes::ThemeCatalog::global(cx)
                .resolve(gpui_kit::component::ThemeMode::Dark, "Catppuccin Mocha");
            gpui_kit::component::Theme::update(cx, |theme| {
                theme.dark_theme = mocha;
            });
            gpui_kit::component::Theme::change(gpui_kit::component::ThemeMode::Dark, None, cx);
            gpui_kit::component::Theme::global(cx)
                .highlight_theme
                .clone()
        });
        let code = "fn main() { let msg = \"hello\"; }";
        let spans = Syntax {
            code: code.into(),
            language: "rs".into(),
            dark: true,
            theme_name: "Catppuccin Mocha".into(),
            highlight_theme: Some(highlight_theme.clone()),
            matches: Vec::new(),
            highlight_color: gpui_kit::Hsla::default(),
        }
        .highlight();
        let covered: String = spans.iter().map(|(r, _)| &code[r.clone()]).collect();
        assert_eq!(covered, code);
        let kw_color = highlight_theme.style.syntax.keyword.unwrap().color;
        let str_color = highlight_theme.style.syntax.string.unwrap().color;
        assert!(spans.iter().any(|(_, s)| s.color == kw_color));
        assert!(spans.iter().any(|(_, s)| s.color == str_color));
        // Switching to a minimal user theme with no highlight section must not reuse
        // Mocha's highlight colors (snippet passes None and falls back to syntect).
        let minimal: std::rc::Rc<gpui_kit::component::ThemeConfig> = serde_json::from_str(
            r##"{"name": "Minimal Dark", "mode": "dark", "colors": {"background": "#101218"}}"##,
        )
        .unwrap();
        let active_has_highlight = cx.update(|cx| {
            gpui_kit::component::Theme::global_mut(cx).dark_theme = minimal;
            gpui_kit::component::Theme::change(gpui_kit::component::ThemeMode::Dark, None, cx);
            gpui_kit::component::Theme::global(cx)
                .dark_theme
                .highlight
                .is_some()
        });
        assert!(!active_has_highlight);
    }

    #[test]
    fn semantic_scope_mapping_handles_storage_types_and_meta_scopes() {
        assert_eq!(
            super::semantic_scope_name_str("storage.type.primitive.rust"),
            Some("type")
        );
        assert_eq!(
            super::semantic_scope_name_str("storage.type.c"),
            Some("type")
        );
        assert_eq!(
            super::semantic_scope_name_str("storage.type.struct.rust"),
            Some("keyword")
        );
        assert_eq!(
            super::semantic_scope_name_str("storage.type.type.rust"),
            Some("keyword")
        );
        assert_eq!(
            super::semantic_scope_name_str("meta.preprocessor.c"),
            Some("preproc")
        );
        assert_eq!(
            super::semantic_scope_name_str("meta.mapping.key.yaml"),
            Some("property")
        );
        assert_eq!(super::semantic_scope_name_str("meta.block.rust"), None);
    }

    #[test]
    fn find_ranges_and_merge_highlights_preserve_utf8_and_order() {
        let text = "Café PAGE and page! 🔧 page İstanbul";
        let ranges = super::find_ranges(text, "page");
        assert_eq!(
            ranges.iter().map(|r| &text[r.clone()]).collect::<Vec<_>>(),
            ["PAGE", "page", "page"]
        );
        // Multi-char lowercase expansion ('İ' -> "i\u{307}") matches Goal::Find.
        let istanbul = super::find_ranges(text, &"İstanbul".to_lowercase());
        assert_eq!(
            istanbul
                .iter()
                .map(|r| &text[r.clone()])
                .collect::<Vec<_>>(),
            ["İstanbul"]
        );
        let base = vec![(
            0..text.len(),
            gpui_kit::HighlightStyle {
                color: Some(gpui_kit::rgb(0x112233).into()),
                ..Default::default()
            },
        )];
        let bg: gpui_kit::Hsla = gpui_kit::rgb(0x445566).into();
        let merged = super::merge_highlights(&base, &ranges, bg);
        assert!(merged.windows(2).all(|w| w[0].0.end <= w[1].0.start));
        let highlighted: Vec<_> = merged
            .iter()
            .filter(|(_, s)| s.background_color == Some(bg))
            .map(|(r, _)| &text[r.clone()])
            .collect();
        assert_eq!(highlighted, ["PAGE", "page", "page"]);
        assert!(merged.iter().all(|(_, s)| s.color == base[0].1.color));
    }

    #[test]
    fn extra_syntaxes_highlight_all_supported_languages() {
        for (lang, sample) in [
            ("ts", "export interface User { id: number; name: string; }"),
            ("tsx", "const el = <Button label=\"ok\" />;"),
            ("toml", "[package]\nname = \"keycap\"\nedition = 2024"),
            ("dockerfile", "FROM rust:1.85 AS builder\nRUN cargo build"),
            ("nix", "let x = 1; in if x == 1 then \"ok\" else null"),
            ("swift", "struct Item { let id: Int = 1 // note\n}"),
            ("kotlin", "data class Item(val id: Int, val name: String)"),
            ("zig", "pub fn main() void { const x: u32 = @intCast(1); }"),
        ] {
            let input = Syntax {
                code: sample.into(),
                language: lang.into(),
                dark: true,
                theme_name: "Default Dark".into(),
                highlight_theme: None,
                matches: Vec::new(),
                highlight_color: gpui_kit::Hsla::default(),
            };
            let spans = input.highlight();
            let covered: String = spans.iter().map(|(r, _)| &sample[r.clone()]).collect();
            assert_eq!(covered, sample, "coverage mismatch for {lang}");
            assert!(
                spans.windows(2).any(|w| w[0].1.color != w[1].1.color),
                "expected multiple highlight colors for {lang}"
            );
            // Child string/comment contexts should coalesce spans rather than emitting 1-char spans.
            assert!(
                spans.len() < sample.len(),
                "too many spans ({}) for {lang}",
                spans.len()
            );
        }
        // Unclosed apostrophe on a JSX line must not bleed string styling onto the next line.
        let tsx = "<p>Don't</p>\nexport const ok = 1;";
        let spans = Syntax {
            code: tsx.into(),
            language: "tsx".into(),
            dark: true,
            theme_name: "Default Dark".into(),
            highlight_theme: None,
            matches: Vec::new(),
            highlight_color: gpui_kit::Hsla::default(),
        }
        .highlight();
        let line2_start = tsx.find("export").unwrap();
        let line2: Vec<_> = spans
            .iter()
            .filter(|(r, _)| r.start >= line2_start)
            .collect();
        assert!(
            line2.windows(2).any(|w| w[0].1.color != w[1].1.color),
            "expected normal highlighting after unclosed quote"
        );
    }

    #[test]
    fn rich_text_formats_inline_spans_without_allowing_raw_html() {
        let text = "run `ls <dir>` and *bold* _it_ ~old~ <img src=\"x\"> https://example.org";
        let found = links(text, "");
        let spans = inline_spans(text, &found);
        let html = rich_text(text, &found, &spans, &[], &[], None);
        assert!(html.contains("<code>ls &lt;dir&gt;</code>"));
        assert!(html.contains("<b>bold</b>"));
        assert!(html.contains("<i>it</i>"));
        assert!(html.contains("<s>old</s>"));
        assert!(html.contains("&lt;img src=&quot;x&quot;&gt;"));
        assert!(html.contains("href=\"https://example.org/\""));
    }

    #[test]
    fn self_mentions_match_case_insensitively_at_word_boundaries() {
        let text = "Hey @Maya,  email a@maya.io or `@maya` or https://medium.com/@maya or @maya_2, cc @maya!";
        let found = links(text, "");
        let spans = inline_spans(text, &found);
        let ranges = super::find_self_mentions(text, "maya", &found, &spans);
        let matched: Vec<_> = ranges.iter().map(|r| &text[r.clone()]).collect();
        assert_eq!(matched, vec!["@Maya", "@maya"]);
        assert!(super::find_self_mentions(text, "", &found, &spans).is_empty());
    }

    #[gpui_kit::test]
    fn copy_button_shows_transient_copied_state(cx: &mut gpui_kit::TestAppContext) {
        use gpui_kit::{AppContext, base::Root, px, size, test::TestWindowExt};
        use std::time::Duration;
        cx.update(crate::init);
        let window = cx.open_window(size(px(940.), px(620.)), |window, cx| {
            let view = cx.new(|cx| super::Inbox::new(crate::preview::conversations(), window, cx));
            Root::new(view, window, cx)
        });
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            assert_eq!(window.find("copy").label(), Some("Copy"));
            window.click("copy", cx);
            window.render_frame(cx);
            assert_eq!(window.find("copy").label(), Some("Copied"));
        })
        .unwrap();
        cx.executor().advance_clock(Duration::from_millis(1600));
        cx.run_until_parked();
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            assert_eq!(window.find("copy").label(), Some("Copy"));
        })
        .unwrap();
    }
}
