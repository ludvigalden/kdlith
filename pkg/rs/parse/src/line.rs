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
