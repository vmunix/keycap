//! Local message formatting. Link recognition is shared with optional previews.
use std::ops::Range;
use url::Url;

#[derive(Debug, PartialEq)]
pub enum Block<'a> {
    Prose(&'a str),
    Code { language: &'a str, source: &'a str },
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
                    if !text.is_empty() {
                        parts.push(Block::Prose(text));
                    }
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
        parts.push(Block::Prose(&body[prose_start..]));
    }
    parts
}

pub fn prose(body: &str) -> impl Iterator<Item = &str> {
    blocks(body).into_iter().filter_map(|part| match part {
        Block::Prose(text) => Some(text),
        Block::Code { .. } => None,
    })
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
}
