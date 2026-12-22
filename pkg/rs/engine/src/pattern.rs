//! The regex primitive the schema surface names: the pinned type, and
//! the whole-string matching discipline the engine's pattern
//! constraints compile with.
use std::collections::BTreeSet;

pub use regex::Regex;
use regex_syntax::hir::{Class, Hir, HirKind};

/// The whole-string anchored pattern, as the engine compiles every
/// string-type pattern, codec pattern, and codec match: the pattern
/// must cover the whole line. `Err` carries the compile error.
pub(crate) fn anchored(pattern: &str) -> Result<Regex, regex::Error> {
    Regex::new(&format!("^(?:{pattern})$"))
}

/// The pattern as written, compiled with no anchors added: the text a
/// `regex` string format holds is a regular expression of its own.
pub(crate) fn compile(pattern: &str) -> Result<Regex, regex::Error> {
    Regex::new(pattern)
}

/// What is wrong with a pattern, in one line: the error itself shows the
/// pattern as it is compiled, over several.
pub(crate) fn fault(error: &regex::Error) -> String {
    let message = error.to_string();
    let mut lines = message.lines().rev();
    let said = lines.find_map(|line| line.trim().strip_prefix("error: "));
    said.unwrap_or(message.trim()).to_owned()
}

/// As [`fault`], of the `pattern` as a schema writes it, with the place:
/// what stands there, and of a pattern over several lines on which.
pub(crate) fn fault_in(pattern: &str, error: &regex::Error) -> String {
    /// The most characters of the pattern shown.
    const SHOWN: usize = 24;
    let Err(regex_syntax::Error::Parse(error)) = regex_syntax::parse(pattern) else {
        return fault(error);
    };
    let start = error.span().start;
    let rest = pattern.get(start.offset..).unwrap_or_default();
    let line = rest.lines().next().unwrap_or_default().trim_end();
    let mut shown: String = line.chars().take(SHOWN).collect();
    if shown.len() < line.len() {
        shown.push('…');
    }
    let mut told = error.kind().to_string();
    if shown.is_empty() {
        told.push_str(", at the end");
    } else {
        told.push_str(&format!(", at {shown}"));
    }
    if pattern.trim_end().contains('\n') {
        told.push_str(&format!(" on line {} of the pattern", start.line));
    }
    told
}

/// Whether `line` matches `pattern` in full: the pattern must cover the
/// whole line, never a fragment, exactly as the engine's pattern
/// constraints require. A pattern that fails to compile matches nothing.
pub fn matches_line(pattern: &str, line: &str) -> bool {
    anchored(pattern).is_ok_and(|regex| regex.is_match(line))
}

/// Whether a text beginning with `prefix` may match `pattern` whole. False
/// is certain; true is not, as an assertion such as `\\b` is taken to hold.
pub(crate) fn may_begin(pattern: &str, prefix: &str) -> bool {
    let Ok(hir) = regex_syntax::parse(pattern) else {
        return true;
    };
    let ends = ends(&hir, &BTreeSet::from([0]), prefix);
    ends.contains(&prefix.len())
}

/// How far into `prefix` a match of `hir` from each of `starts` may reach;
/// its length stands for that and every place past it.
fn ends(hir: &Hir, starts: &BTreeSet<usize>, prefix: &str) -> BTreeSet<usize> {
    let last = prefix.len();
    match hir.kind() {
        HirKind::Empty | HirKind::Look(_) => starts.clone(),
        HirKind::Literal(literal) => {
            let reached = starts.iter().filter_map(|start| {
                let rest = &prefix.as_bytes()[*start..];
                let shared = rest.len().min(literal.0.len());
                (rest[..shared] == literal.0[..shared]).then_some(start + shared)
            });
            reached.collect()
        }
        HirKind::Class(class) => {
            let reached = starts.iter().filter_map(|start| {
                let rest = &prefix[*start..];
                let Some(ch) = rest.chars().next() else {
                    return Some(last);
                };
                let held = match class {
                    Class::Unicode(class) => {
                        let mut ranges = class.iter();
                        ranges.any(|range| (range.start()..=range.end()).contains(&ch))
                    }
                    // A pattern over text holds no class of bytes past
                    // ASCII.
                    Class::Bytes(class) => {
                        let mut ranges = class.iter();
                        u8::try_from(ch).is_ok_and(|byte| {
                            ranges.any(|range| (range.start()..=range.end()).contains(&byte))
                        })
                    }
                };
                held.then(|| start + ch.len_utf8())
            });
            reached.collect()
        }
        HirKind::Capture(capture) => ends(&capture.sub, starts, prefix),
        HirKind::Concat(parts) => {
            let mut reached = starts.clone();
            for part in parts {
                reached = ends(part, &reached, prefix);
            }
            reached
        }
        HirKind::Alternation(parts) => {
            let reached = parts.iter().map(|part| ends(part, starts, prefix));
            reached.flatten().collect()
        }
        HirKind::Repetition(repetition) => {
            // The places only grow and are at most the prefix's length, so
            // this comes to rest whatever the bounds are.
            let mut from = starts.clone();
            let mut reached = BTreeSet::new();
            if repetition.min == 0 {
                reached.extend(starts);
            }
            let mut turn: u32 = 0;
            while repetition.max.is_none_or(|max| turn < max) && !from.is_empty() {
                turn = turn.saturating_add(1);
                let next = ends(&repetition.sub, &from, prefix);
                if next == from {
                    // Every later turn reaches the same places.
                    reached.extend(&from);
                    break;
                }
                from = next;
                let before = reached.len();
                if turn >= repetition.min {
                    reached.extend(&from);
                    if reached.len() == before {
                        break;
                    }
                }
            }
            reached
        }
    }
}
