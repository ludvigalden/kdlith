//! Where a line ends as the grammar joins lines: over a `\` before a
//! newline, a comment and a text of several lines.

use crate::chars::{is_newline, is_space};

/// The end of the line `from` stands on in `text`, before its newline. The
/// text need not parse: a quote that closes nothing is a character.
pub fn line_end(text: &str, from: usize) -> usize {
    let mut at = from;
    // Whether a `\` stands before what follows, with only space and
    // comments after it.
    let mut joined = false;
    while let Some(ch) = text.get(at..).and_then(|rest| rest.chars().next()) {
        let rest = &text[at..];
        if is_newline(ch) {
            if !joined {
                return at;
            }
            joined = false;
            at += if rest.starts_with("\r\n") {
                2
            } else {
                ch.len_utf8()
            };
        } else if rest.starts_with("//") {
            at += rest.find(is_newline).unwrap_or(rest.len());
        } else if rest.starts_with("/*") {
            at += comment(rest);
        } else if let Some(length) = quoted(rest) {
            joined = false;
            at += length;
        } else {
            joined = ch == '\\' || joined && is_space(ch);
            at += ch.len_utf8();
        }
    }
    text.len()
}

/// Where the value of an entry that begins at `from` in `text` begins: past
/// the type annotation it may have.
pub fn past_annotation(text: &str, from: usize) -> usize {
    let Some(rest) = text.get(from..).filter(|rest| rest.starts_with('(')) else {
        return from;
    };
    let mut at = 1;
    let mut closed = false;
    while let Some(ch) = rest[at..].chars().next() {
        let held = &rest[at..];
        if held.starts_with("/*") {
            at += comment(held);
        } else if closed && !is_space(ch) {
            break;
        } else if let Some(length) = quoted(held) {
            at += length;
        } else {
            closed |= ch == ')';
            at += ch.len_utf8();
        }
    }
    from + at
}

/// The end of the quoted string that begins at `from` in `text`, if one
/// does.
pub fn quoted_end(text: &str, from: usize) -> Option<usize> {
    let rest = text.get(from..)?;
    quoted(rest).map(|length| from + length)
}

/// An entry commented out with `/-`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Commented<'a> {
    /// The name of a property, as it is written.
    pub name: Option<&'a str>,
    /// Whether its value is written whole in quotes.
    pub quoted: bool,
    /// Whether it is a block of children.
    pub block: bool,
}

/// What is commented out with `/-` in `text`, which begins between two
/// entries or two nodes and has nothing else that is read before the `{` of
/// a block: the entries before that, and what follows it, if it is there.
/// A block commented out counts as an entry, and ends them.
pub fn commented_entries(text: &str) -> (Vec<Commented<'_>>, Option<&str>) {
    let mut entries = Vec::new();
    let mut at = 0;
    while let Some(ch) = text[at..].chars().next() {
        let rest = &text[at..];
        if let Some(length) = gap(rest) {
            at += length;
        } else if rest.starts_with("/-") {
            at += 2;
            at += spaces(&text[at..]);
            let first = token(text, &mut at);
            let mut entry = Commented {
                name: None,
                quoted: first.starts_with(['"', '#']) && first.ends_with(['"', '#']),
                block: first.is_empty() && text[at..].starts_with('{'),
            };
            let value = at + spaces(&text[at..]);
            if entry.block {
                entries.push(entry);
                return (entries, None);
            }
            if text[value..].starts_with('=') {
                at = value + 1;
                at += spaces(&text[at..]);
                let held = token(text, &mut at);
                entry.name = Some(first);
                entry.quoted = held.starts_with(['"', '#']) && held.ends_with(['"', '#']);
            }
            entries.push(entry);
        } else if ch == '{' {
            return (entries, Some(&rest[1..]));
        } else {
            at += ch.len_utf8();
        }
    }
    (entries, None)
}

/// Whether something in `text`, which has nothing that is read, is commented
/// out with `/-`.
pub fn comments_out(text: &str) -> bool {
    let mut at = 0;
    while let Some(ch) = text[at..].chars().next() {
        let rest = &text[at..];
        if rest.starts_with("/-") {
            return true;
        }
        at += gap(rest).unwrap_or(ch.len_utf8());
    }
    false
}

/// The value or the name at `at` in `text`, without its type annotation;
/// `at` moves to its end.
fn token<'a>(text: &'a str, at: &mut usize) -> &'a str {
    let from = past_annotation(text, *at);
    let rest = &text[from..];
    let length = quoted(rest).unwrap_or_else(|| {
        let ends = |ch: char| {
            matches!(ch, '=' | ';' | '{' | '}' | '/' | '\\') || is_space(ch) || is_newline(ch)
        };
        rest.find(ends).unwrap_or(rest.len())
    });
    *at = from + length;
    &rest[..length]
}

/// The length of the space, line breaks and comments `text` starts with.
fn spaces(text: &str) -> usize {
    let mut at = 0;
    while let Some(ch) = text[at..].chars().next() {
        at += match gap(&text[at..]) {
            Some(length) => length,
            None if ch == '\\' || is_space(ch) || is_newline(ch) => ch.len_utf8(),
            None => break,
        };
    }
    at
}

/// The length of the comment `text` starts with, if it does.
fn gap(text: &str) -> Option<usize> {
    if text.starts_with("//") {
        Some(text.find(is_newline).unwrap_or(text.len()))
    } else {
        text.starts_with("/*").then(|| comment(text))
    }
}

/// The length of the comment `text` starts with; comments nest.
fn comment(text: &str) -> usize {
    let mut depth = 0_usize;
    let mut at = 0;
    while let Some(found) = text[at..].find(['/', '*']) {
        at += found;
        if text[at..].starts_with("/*") {
            depth += 1;
            at += 2;
        } else if text[at..].starts_with("*/") {
            depth -= 1;
            at += 2;
            if depth == 0 {
                return at;
            }
        } else {
            at += 1;
        }
    }
    text.len()
}

/// The length of the quoted string `text` starts with, raw or not, where it
/// is closed: one of a single `"` on its line, but for a newline after `\`.
fn quoted(text: &str) -> Option<usize> {
    let hashes = text.len() - text.trim_start_matches('#').len();
    let body = &text[hashes..];
    let quotes = if body.starts_with("\"\"\"") {
        3
    } else if body.starts_with('"') {
        1
    } else {
        return None;
    };
    let close = format!("{}{}", &"\"\"\""[..quotes], &text[..hashes]);
    let mut at = hashes + quotes;
    while let Some(ch) = text[at..].chars().next() {
        if text[at..].starts_with(&close) {
            return Some(at + close.len());
        }
        if ch == '\\' && hashes == 0 {
            at += 1;
            let spaces = text[at..].trim_start_matches(|ch| is_space(ch) || is_newline(ch));
            let spaces = text.len() - at - spaces.len();
            at += match text[at..].chars().next() {
                Some(next) if spaces == 0 => next.len_utf8(),
                _ => spaces,
            };
            continue;
        }
        if quotes == 1 && is_newline(ch) {
            return None;
        }
        at += ch.len_utf8();
    }
    None
}
