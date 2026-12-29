//! Local message formatting. Link recognition is shared with optional previews.
use std::ops::Range;
use url::Url;

#[derive(Debug, PartialEq)]
pub enum Block<'a> {
    Prose(&'a str),
    Quote(&'a str),
    Code { language: &'a str, source: &'a str },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InlineKind {
    Code,
    Bold,
    Italic,
    Strike,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InlineSpan {
    pub outer: Range<usize>,
    pub inner: Range<usize>,
    pub kind: InlineKind,
}

fn push_prose_and_quotes<'a>(parts: &mut Vec<Block<'a>>, text: &'a str) {
    if text.is_empty() {
        return;
    }
    let is_quote = |line: &str| {
        let trimmed = line.trim_end_matches(['\r', '\n']);
        trimmed.starts_with("> ") || trimmed == ">"
    };
    let mut start = 0;
    let mut in_quote = false;
    let mut offset = 0;
    for line in text.split_inclusive('\n') {
        let quoted = is_quote(line);
        if offset == 0 {
            in_quote = quoted;
        } else if quoted != in_quote {
            let chunk = text[start..offset]
                .strip_suffix('\n')
                .unwrap_or(&text[start..offset]);
            let chunk = chunk.strip_suffix('\r').unwrap_or(chunk);
            if !chunk.is_empty() {
                parts.push(if in_quote {
                    Block::Quote(chunk)
                } else {
                    Block::Prose(chunk)
                });
            }
            start = offset;
            in_quote = quoted;
        }
        offset += line.len();
    }
    if start < text.len() {
        parts.push(if in_quote {
            Block::Quote(&text[start..])
        } else {
            Block::Prose(&text[start..])
        });
    }
}

fn fence_len(line: &str) -> Option<usize> {
    let n = line.bytes().take_while(|&b| b == b'`').count();
    (n >= 3).then_some(n)
}

fn code_block(body: &str) -> Option<(&str, &str)> {
    let n = fence_len(body)?;
    let (body, closing) = body.rsplit_once('\n')?;
    let closing = closing.trim_end();
    if closing.len() < n || !closing.bytes().all(|b| b == b'`') {
        return None;
    }
    let inner = body[n..].strip_suffix('\r').unwrap_or(&body[n..]);
    if n == 3 && inner.contains("```") {
        return None;
    }
    if let Some((language, code)) = inner.split_once('\n') {
        let language = language.trim_end();
        let code = code.strip_suffix('\r').unwrap_or(code);
        // Keybase messages may start the code on the same line as the fence.
        // Only interpret a single tag-like token as a language.
        let tag = language
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"_+-.#".contains(&c));
        Some(if tag { (language, code) } else { ("", inner) })
    } else {
        let language = inner.trim_end();
        let tag = language
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"_+-.#".contains(&c));
        Some(if tag { (language, "") } else { ("", inner) })
    }
}

fn is_patch(text: &str) -> bool {
    text.starts_with("diff --git ") || (text.starts_with("--- ") && text.contains("\n+++ "))
}

/// Split complete, line-delimited fences. Incomplete fences stay literal.
pub fn blocks(body: &str) -> Vec<Block<'_>> {
    if is_patch(body) {
        return vec![Block::Code {
            language: "diff",
            source: body,
        }];
    }
    let mut parts = Vec::new();
    let mut prose_start = 0;
    let mut opening: Option<(usize, usize)> = None;
    let mut offset = 0;
    for line in body.split_inclusive('\n') {
        let end = offset + line.len();
        let trimmed = line.trim_end();
        if let Some((start, n)) = opening {
            if trimmed.len() >= n && trimmed.bytes().all(|b| b == b'`') {
                let fenced = &body[start..offset + trimmed.len()];
                if let Some((language, source)) = code_block(fenced) {
                    let text = body[prose_start..start]
                        .strip_suffix('\n')
                        .unwrap_or_default();
                    let text = text.strip_suffix('\r').unwrap_or(text);
                    push_prose_and_quotes(&mut parts, text);
                    let language = if language.is_empty() && is_patch(source) {
                        "diff"
                    } else {
                        language
                    };
                    parts.push(Block::Code { language, source });
                    prose_start = end;
                }
                opening = None;
            }
        } else if let Some(n) = fence_len(trimmed)
            && !trimmed[n..].contains("```")
        {
            opening = Some((offset, n));
        }
        offset = end;
    }
    if prose_start < body.len() {
        push_prose_and_quotes(&mut parts, &body[prose_start..]);
    }
    parts
}

pub fn prose_and_quotes(body: &str) -> Vec<Block<'_>> {
    let mut parts = Vec::new();
    push_prose_and_quotes(&mut parts, body);
    parts
}

pub fn prose(body: &str) -> impl Iterator<Item = &str> {
    blocks(body).into_iter().filter_map(|part| match part {
        Block::Prose(text) | Block::Quote(text) => Some(text),
        Block::Code { .. } => None,
    })
}

pub fn strip_quote_markers(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for (i, line) in raw.split('\n').enumerate() {
        if i > 0 {
            out.push('\n');
        }
        let line = line.strip_suffix('\r').unwrap_or(line);
        let stripped = line
            .strip_prefix("> ")
            .or_else(|| line.strip_prefix('>'))
            .unwrap_or(line);
        out.push_str(stripped);
    }
    out
}

/// Parse single-line inline `` `code` ``, `*bold*`, `**bold**`, `_italic_`, and
/// `~strike~` spans without crossing newlines or overlapping detected links.
pub fn inline_spans(text: &str, links: &[Link]) -> Vec<InlineSpan> {
    let overlaps_link = |range: &Range<usize>| {
        links
            .iter()
            .any(|l| l.range.start < range.end && range.start < l.range.end)
    };
    let mut spans = Vec::new();
    let mut line_start = 0;
    for line in text.split_inclusive('\n') {
        let line_text = line.trim_end_matches(['\r', '\n']);
        let line_end = line_start + line_text.len();
        let bytes = text.as_bytes();
        // Once a delimiter has no valid closer on this line, don't rescan O(N^2).
        let mut no_close = [false; 4];
        let mut pos = line_start;
        while pos < line_end {
            if let Some(link) = links
                .iter()
                .find(|l| l.range.start <= pos && pos < l.range.end)
            {
                pos = link.range.end.min(line_end);
                continue;
            }
            let b = bytes[pos];
            if b == b'`' {
                if let Some(rel) = text[pos + 1..line_end].find('`') {
                    let close = pos + 1 + rel;
                    let outer = pos..close + 1;
                    if close == pos + 1 {
                        pos = close + 1;
                        continue;
                    }
                    if !overlaps_link(&outer) {
                        spans.push(InlineSpan {
                            outer,
                            inner: pos + 1..close,
                            kind: InlineKind::Code,
                        });
                        pos = close + 1;
                        continue;
                    }
                }
                pos += 1;
                continue;
            }
            if matches!(b, b'*' | b'_' | b'~') {
                let double = b == b'*' && text[pos..line_end].starts_with("**");
                let slot = match (b, double) {
                    (b'*', true) => 0,
                    (b'*', false) => 1,
                    (b'_', _) => 2,
                    (b'~', _) => 3,
                    _ => unreachable!(),
                };
                if !no_close[slot] {
                    let delim_len = if double { 2 } else { 1 };
                    let delim = if double { "**" } else { &text[pos..pos + 1] };
                    let prev_ok = text[line_start..pos]
                        .chars()
                        .next_back()
                        .is_none_or(|c| c.is_whitespace() || "([{\"'".contains(c));
                    let after_open = pos + delim_len;
                    let next_ok = after_open < line_end
                        && text[after_open..line_end]
                            .chars()
                            .next()
                            .is_some_and(|c| !c.is_whitespace() && c != b as char);
                    if prev_ok && next_ok {
                        let mut search = after_open;
                        let mut matched = None;
                        let mut saw_link_blocked = false;
                        while let Some(rel) = text[search..line_end].find(delim) {
                            let close = search + rel;
                            let before_close_ok = close > after_open
                                && text[after_open..close]
                                    .chars()
                                    .next_back()
                                    .is_some_and(|c| !c.is_whitespace());
                            let after_close = close + delim_len;
                            let after_close_ok = text[after_close..line_end]
                                .chars()
                                .next()
                                .is_none_or(|c| c.is_whitespace() || ".,:;!?)]}\"'".contains(c));
                            let outer = pos..after_close;
                            if before_close_ok && after_close_ok {
                                if !overlaps_link(&outer) {
                                    matched = Some((outer, after_open..close));
                                    break;
                                }
                                saw_link_blocked = true;
                            }
                            search = close + 1;
                        }
                        if let Some((outer, inner)) = matched {
                            let kind = match b {
                                b'*' => InlineKind::Bold,
                                b'_' => InlineKind::Italic,
                                b'~' => InlineKind::Strike,
                                _ => unreachable!(),
                            };
                            pos = outer.end;
                            spans.push(InlineSpan { outer, inner, kind });
                            continue;
                        }
                        if !saw_link_blocked {
                            no_close[slot] = true;
                        }
                    }
                }
            }
            let ch = text[pos..line_end].chars().next().unwrap();
            pos += ch.len_utf8();
        }
        line_start += line.len();
    }
    spans
}

/// Find `:name:` tokens the way Keybase does when it attaches custom emoji.
/// Every token consumes its colons, so `:a:b:` contains only `:a:`.
pub fn shortcodes(text: &str) -> Vec<Range<usize>> {
    let mut found = Vec::new();
    let mut pos = 0;
    while let Some(rel) = text[pos..].find(':') {
        let start = pos + rel;
        let name = start + 1;
        pos = name;
        // URL paths are literal even when clickable links are disabled or
        // formatting surrounds the address. Skip ports and path colons too.
        if text[name..].starts_with("//") {
            pos += text[name..]
                .find(|c: char| c.is_whitespace() || matches!(c, '<' | '>' | '"' | '`'))
                .unwrap_or(text.len() - name);
            continue;
        }
        if let Some(len) = text[name..].find(|c: char| c == ':' || c.is_ascii_whitespace())
            && len > 0
            && text.as_bytes()[name + len] == b':'
        {
            pos = name + len + 1;
            found.push(start..pos);
        }
    }
    found
}

#[derive(Debug)]
pub struct Link {
    pub range: Range<usize>,
    pub url: Url,
}

pub fn repository_path(repo: &str) -> bool {
    let Some((owner, project)) = repo.split_once('/') else {
        return false;
    };
    [owner, project].iter().all(|part| {
        !matches!(*part, "" | "." | "..")
            && part
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
    })
}

fn commit(hash: &str) -> bool {
    (7..=40).contains(&hash.len()) && hash.bytes().all(|c| c.is_ascii_hexdigit())
}

fn destination(token: &str, repository: &str) -> Option<Url> {
    if token
        .get(..8)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("https://"))
        || token
            .get(..7)
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case("http://"))
    {
        if token.contains('\\') || token.chars().any(char::is_control) {
            return None;
        }
        let url = Url::parse(token).ok()?;
        return (url.has_host() && url.username().is_empty() && url.password().is_none())
            .then_some(url);
    }
    let (repo, kind, value) = if let Some(index) = token.find(['#', '!', '@']) {
        let (repo, reference) = token.split_at(index);
        let value = &reference[1..];
        let number = !value.starts_with('+') && value.parse::<u32>().is_ok_and(|v| v > 0);
        let kind = match reference.as_bytes()[0] {
            b'@' if commit(value) => "commit",
            b'#' if number => "issues",
            b'!' if number => "pull",
            _ => return None,
        };
        (if repo.is_empty() { repository } else { repo }, kind, value)
    } else if commit(token)
        && token.bytes().any(|b| b.is_ascii_digit())
        && token.bytes().any(|b| b.is_ascii_alphabetic())
    {
        (repository, "commit", token)
    } else {
        return None;
    };
    if !repository_path(repo) {
        return None;
    }
    Url::parse(&format!("https://github.com/{repo}/{kind}/{value}")).ok()
}

fn push_link(found: &mut Vec<Link>, base_offset: usize, mut token: &str, repository: &str) {
    loop {
        let before = token;
        token = token.trim_end_matches(['.', ',', ':', ';', '!', '?', '\'']);
        for (open, close) in [('(', ')'), ('[', ']'), ('{', '}')] {
            while token.ends_with(close)
                && token.matches(close).count() > token.matches(open).count()
            {
                token = &token[..token.len() - 1];
            }
        }
        if token == before {
            break;
        }
    }
    if let Some(url) = destination(token, repository) {
        found.push(Link {
            range: base_offset..base_offset + token.len(),
            url,
        });
    }
}

pub fn links(text: &str, repository: &str) -> Vec<Link> {
    let mut found = Vec::new();
    let mut start = 0;
    let mut code = false;
    for (end, ch) in text.char_indices().chain([(text.len(), ' ')]) {
        if !ch.is_whitespace() && !matches!(ch, '<' | '>' | '"' | '`') {
            continue;
        }
        if !code && end > start {
            let raw = &text[start..end];
            if raw.contains("](") {
                // Support one or more Markdown links like [a](https://x.org/1),[b](https://x.org/2).
                let mut rest = raw;
                let mut rest_offset = start;
                while let Some(split) = rest.find("](") {
                    let url_start = rest_offset + split + 2;
                    let after = &rest[split + 2..];
                    let mut depth = 0usize;
                    let mut end_idx = after.len();
                    for (i, ch) in after.char_indices() {
                        match ch {
                            '(' => depth += 1,
                            ')' if depth == 0 => {
                                end_idx = i;
                                break;
                            }
                            ')' => depth -= 1,
                            _ => {}
                        }
                    }
                    push_link(&mut found, url_start, &after[..end_idx], repository);
                    let advance = split + 2 + end_idx + usize::from(end_idx < after.len());
                    rest = &rest[advance..];
                    rest_offset += advance;
                }
            } else {
                let trimmed = raw.trim_start_matches(['(', '[', '{', '\'']);
                push_link(&mut found, end - trimmed.len(), trimmed, repository);
            }
        }
        if ch == '`' {
            code = !code;
        } else if ch == '\n' {
            // Don't let an unmatched typo backtick suppress links on later lines.
            code = false;
        }
        start = end + ch.len_utf8();
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shortcodes_match_keybase_tokens() {
        let names = |text: &'static str| -> Vec<_> {
            shortcodes(text).into_iter().map(|r| &text[r]).collect()
        };
        assert_eq!(
            names("hi :party: 🎉:ship-it#2:!"),
            [":party:", ":ship-it#2:"]
        );
        // A token consumes both colons, and never spans whitespace.
        assert_eq!(names(":a:b:c:"), [":a:", ":c:"]);
        assert_eq!(names("::a: at 10:30 :no pe: :"), [":a:"]);
    }

    #[test]
    fn emoji_scan_leaves_urls_literal_without_link_detection() {
        let text = ":party: https://example.org:8443/:party:/details \
                    *https://example.org:8443/:party:/details* :wave:";
        let names: Vec<_> = shortcodes(text).into_iter().map(|r| &text[r]).collect();
        assert_eq!(names, [":party:", ":wave:"]);
    }

    #[test]
    fn mixed_blocks_preserve_indentation_and_keep_links_in_code_inert() {
        let text = "🍏 before\n```rs\n  // https://example.org\n```\nmiddle\n```SELECT *\n FROM a\n```\nafter";
        assert_eq!(
            blocks(text),
            vec![
                Block::Prose("🍏 before"),
                Block::Code {
                    language: "rs",
                    source: "  // https://example.org"
                },
                Block::Prose("middle"),
                Block::Code {
                    language: "",
                    source: "SELECT *\n FROM a"
                },
                Block::Prose("after")
            ]
        );
        assert_eq!(prose(text).flat_map(|s| links(s, "")).count(), 0);
        let unfinished = "before\n```sh\nls\n";
        assert_eq!(blocks(unfinished), [Block::Prose(unfinished)]);
    }

    #[test]
    fn pasted_patches_are_code_even_without_a_fence() {
        let patch = "--- a/file\n+++ b/file\n@@ -1 +1 @@\n-old\n+https://example.org";
        assert_eq!(
            blocks(patch),
            [Block::Code {
                language: "diff",
                source: patch
            }]
        );
        assert_eq!(prose(patch).count(), 0);
    }

    #[test]
    fn link_offsets_preserve_punctuation_and_unicode() {
        let text =
            "✅ (https://example.org/a_(b)). org/lib#12, !41 #17 @abc1234 org/lib@c0ffee0 fffd009";
        let rendered: Vec<_> = links(text, "me/app")
            .into_iter()
            .map(|link| (&text[link.range], link.url.path().to_owned()))
            .collect();
        assert_eq!(
            rendered,
            [
                ("https://example.org/a_(b)", "/a_(b)".into()),
                ("org/lib#12", "/org/lib/issues/12".into()),
                ("!41", "/me/app/pull/41".into()),
                ("#17", "/me/app/issues/17".into()),
                ("@abc1234", "/me/app/commit/abc1234".into()),
                ("org/lib@c0ffee0", "/org/lib/commit/c0ffee0".into()),
                ("fffd009", "/me/app/commit/fffd009".into())
            ]
        );
    }

    #[test]
    fn no_implicit_destinations_or_non_web_schemes() {
        for repo in ["", "https://example.org/a", "org/..", "org/name?query"] {
            let message = "file:///tmp/test javascript:alert(1) https://git.example@evil.example #5 @123abcd `https://example.org`";
            assert!(links(message, repo).is_empty());
        }
    }

    #[test]
    fn preserves_code_that_starts_on_the_opening_line() {
        assert_eq!(
            code_block("```SELECT *\nFROM users\n```"),
            Some(("", "SELECT *\nFROM users"))
        );
    }

    #[test]
    fn keeps_indentation_and_leaves_mixed_messages_alone() {
        assert_eq!(
            code_block("```rs\n    x\n  y\n```"),
            Some(("rs", "    x\n  y"))
        );
        assert_eq!(code_block("```rs\nx\n```\nnotes\n```rs\ny\n```"), None);
        assert_eq!(code_block("see `example`"), None);
        assert_eq!(
            code_block("```rs\r\n  fn x() {}\r\n```"),
            Some(("rs", "  fn x() {}"))
        );
        assert_eq!(code_block("```\n```"), Some(("", "")));
        assert_eq!(code_block("```rs\n```"), Some(("rs", "")));
    }

    #[test]
    fn four_backtick_fences_and_markdown_or_nested_links_parse_cleanly() {
        let nested = "````md\n```rs\nfn hi() {}\n```\n````\nafter";
        assert_eq!(
            blocks(nested),
            vec![
                Block::Code {
                    language: "md",
                    source: "```rs\nfn hi() {}\n```"
                },
                Block::Prose("after"),
            ]
        );
        let text = "see [docs](https://example.org/a),[two](https://example.org/a_(b)) ((https://example.org/b)) (https://example.org/c.) don`t\nhttps://example.org/d";
        let found: Vec<_> = links(text, "")
            .into_iter()
            .map(|l| (&text[l.range], l.url.as_str().to_owned()))
            .collect();
        assert_eq!(
            found,
            [
                ("https://example.org/a", "https://example.org/a".into()),
                (
                    "https://example.org/a_(b)",
                    "https://example.org/a_(b)".into()
                ),
                ("https://example.org/b", "https://example.org/b".into()),
                ("https://example.org/c", "https://example.org/c".into()),
                ("https://example.org/d", "https://example.org/d".into()),
            ]
        );
    }

    #[test]
    fn inline_formatting_and_blockquotes_respect_boundaries_and_links() {
        let msg = "intro\n> quoted https://example.org/a_b\n> second line\n>50ms stays prose";
        assert_eq!(
            blocks(msg),
            vec![
                Block::Prose("intro"),
                Block::Quote("> quoted https://example.org/a_b\n> second line"),
                Block::Prose(">50ms stays prose"),
            ]
        );
        assert_eq!(strip_quote_markers("> quoted\n>\n> line"), "quoted\n\nline");
        assert_eq!(prose(msg).flat_map(|s| links(s, "")).count(), 1);

        let text = "use `cargo test` for *bold*, **strong**, _italic_, and ~old~; keep snake_case_var, foo*bar, ~/dir, and https://example.org/a_b_c literal.";
        let found = links(text, "");
        let spans = inline_spans(text, &found);
        let rendered: Vec<_> = spans
            .iter()
            .map(|s| (s.kind, &text[s.inner.clone()]))
            .collect();
        assert_eq!(
            rendered,
            [
                (InlineKind::Code, "cargo test"),
                (InlineKind::Bold, "bold"),
                (InlineKind::Bold, "strong"),
                (InlineKind::Italic, "italic"),
                (InlineKind::Strike, "old"),
            ]
        );
        // Empty backtick pairs must not mis-pair with a later code span.
        let empty_pair = "foo `` bar `baz`";
        let spans = inline_spans(empty_pair, &[]);
        assert_eq!(
            spans
                .iter()
                .map(|s| &empty_pair[s.inner.clone()])
                .collect::<Vec<_>>(),
            ["baz"]
        );
        // Unmatched delimiters across a long line stay linear (no quadratic rescan).
        let long = "*a ".repeat(4000);
        assert!(inline_spans(&long, &[]).is_empty());
    }
}
