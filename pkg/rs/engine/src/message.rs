//! The author's own message of a rule, written `message="…"` on a
//! constraint, a child group or a rule of a string type. It is the whole
//! text a breach reports, in which `{FIELD}` stands for what the node holds
//! in a field and `{FIELD.count}` for how many elements a list holds. A brace of the
//! text itself is written twice.

use kdlith_model::Value;

use crate::decode;

/// The one field the message of a string type's rule has: the refused text.
pub(crate) const REFUSED: &str = "value";

/// The longest text a message shows of a value.
const SHOWN: usize = 120;

/// What a placeholder stands for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Slot<'a> {
    pub(crate) field: &'a str,
    /// The number of elements rather than the value.
    pub(crate) count: bool,
}

enum Piece<'a> {
    Text(&'a str),
    Slot(Slot<'a>),
}

/// The message as its schema means it: on one line, each run of
/// whitespace one space.
pub(crate) fn folded(message: &str) -> String {
    message.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The placeholders of a message, or what is wrong with how it is written.
pub(crate) fn slots(message: &str) -> Result<Vec<Slot<'_>>, String> {
    if message.is_empty() {
        return Err("says nothing".to_owned());
    }
    let mut slots = Vec::new();
    for piece in pieces(message) {
        if let Piece::Slot(slot) = piece? {
            slots.push(slot);
        }
    }
    Ok(slots)
}

/// The message with every placeholder as `told` tells it. The schema was
/// refused where the message is written wrong, so nothing is wrong here.
pub(crate) fn filled(message: &str, told: impl Fn(Slot<'_>) -> String) -> String {
    let mut out = String::with_capacity(message.len());
    for piece in pieces(message) {
        match piece {
            Ok(Piece::Text(text)) => out.push_str(text),
            Ok(Piece::Slot(slot)) => out.push_str(&told(slot)),
            Err(_) => {}
        }
    }
    out
}

/// What the message of a rule over a node group calls the member at hand.
pub(crate) const MEMBER: &str = "child";

/// The message of a rule over a node group as the rule of one member has it.
pub(crate) fn of_member(message: &str, member: &str) -> String {
    message
        .replace("{child}", member)
        .replace("{child.count}", &format!("{{{member}.count}}"))
}

/// What a message says of the value a field holds, `None` for a value
/// that has no text of its own. Only what is shown of it is read.
pub(crate) fn shown(value: &Value) -> Option<String> {
    let mut out = Shown::default();
    out.value(value)?;
    Some(out.text)
}

/// A name as a message shows it, cut where it is long.
pub(crate) fn cut(name: &str) -> String {
    let mut out = Shown::default();
    out.push(name);
    out.text
}

/// What a message says of what a field holds: `(no FIELD)` for a list
/// without elements, and a value that has no text by its kind.
pub(crate) fn told(field: &str, value: &Value) -> String {
    match value {
        Value::List(items) if items.is_empty() => absent(field),
        value => shown(value).unwrap_or_else(|| decode::found(value)),
    }
}

/// Whether a text reads otherwise once it stands in a line: one that is
/// empty, whose spaces are not single ones between words, or that holds
/// a character no reader sees. Only what is shown of it is looked at.
fn reads_otherwise(text: &str) -> bool {
    let end = text.char_indices().nth(SHOWN + 1).map(|(at, _)| at);
    let text = &text[..end.unwrap_or(text.len())];
    let mut before = ' ';
    let mut chars = text.chars();
    let uneven = chars.any(|ch| {
        let odd = unseen(ch) || ch == ' ' && before == ' ';
        before = ch;
        odd
    });
    uneven || end.is_none() && before == ' '
}

/// Whether a reader sees nothing of a character, or a space that is not
/// one: breaks, controls, and the marks that join, hide or turn a text
/// around. The joiners and marks a script writes its words with are part of
/// what is seen.
fn unseen(ch: char) -> bool {
    ch.is_control()
        || ch.is_whitespace() && ch != ' '
        || matches!(
            ch,
            '\u{ad}'
                | '\u{200b}'
                | '\u{200e}'
                | '\u{200f}'
                | '\u{202a}'..='\u{202e}'
                | '\u{2060}'..='\u{2069}'
                | '\u{feff}'
        )
}

/// The text of a value on one line, cut where it is long.
#[derive(Default)]
struct Shown {
    text: String,
    length: usize,
    spaced: bool,
    full: bool,
}

impl Shown {
    fn value(&mut self, value: &Value) -> Option<()> {
        match value {
            Value::Null => self.push("#null"),
            Value::Bool(flag) => self.push(if *flag { "true" } else { "false" }),
            Value::Number(text) => self.push(text),
            Value::String(text) if reads_otherwise(text) => self.quoted(text),
            Value::String(text) => self.push(text),
            Value::Reference(reference) => self.push(&reference.written),
            Value::Asset(asset) => self.push(&asset.location.to_string()),
            Value::List(items) => {
                for (at, item) in items.iter().enumerate() {
                    if self.full {
                        break;
                    }
                    if at > 0 {
                        self.push(", ");
                    }
                    self.value(item)?;
                }
            }
            _ => return None,
        }
        Some(())
    }

    /// A text between quotes, its spaces kept and what no reader sees
    /// escaped.
    fn quoted(&mut self, text: &str) {
        if std::mem::take(&mut self.spaced) {
            self.text.push(' ');
            self.length += 1;
        }
        let left = SHOWN.saturating_sub(self.length);
        let cut = text.chars().nth(left).is_some();
        self.text.push('"');
        for ch in text.chars().take(left) {
            if unseen(ch) || matches!(ch, '"' | '\\') {
                self.text.extend(ch.escape_default());
            } else {
                self.text.push(ch);
            }
        }
        self.text.push('"');
        self.length = self.length.saturating_add(text.chars().take(left).count());
        if cut {
            self.full = true;
            self.text.push('…');
        }
    }

    fn push(&mut self, text: &str) {
        for ch in text.chars() {
            if self.full {
                return;
            }
            if ch.is_whitespace() {
                self.spaced = !self.text.is_empty();
                continue;
            }
            let spaced = std::mem::take(&mut self.spaced);
            self.length += usize::from(spaced) + 1;
            if self.length > SHOWN {
                self.full = true;
                self.text.push('…');
                return;
            }
            if spaced {
                self.text.push(' ');
            }
            if ch.is_control() {
                self.text.extend(ch.escape_default());
            } else {
                self.text.push(ch);
            }
        }
    }
}

/// What a message says of a field whose value is refused, which its own
/// error tells of.
pub(crate) fn refused(field: &str) -> String {
    format!("({field} refused)")
}

/// What a message says of a field that holds nothing.
pub(crate) fn absent(field: &str) -> String {
    format!("(no {field})")
}

fn pieces(message: &str) -> impl Iterator<Item = Result<Piece<'_>, String>> {
    let mut rest = message;
    std::iter::from_fn(move || {
        if rest.is_empty() {
            return None;
        }
        let Some(at) = rest.find(['{', '}']) else {
            return Some(Ok(Piece::Text(std::mem::take(&mut rest))));
        };
        let brace = &rest[at..=at];
        if rest[at + 1..].starts_with(brace) {
            let text = &rest[..=at];
            rest = &rest[at + 2..];
            return Some(Ok(Piece::Text(text)));
        }
        if at > 0 {
            let (text, after) = rest.split_at(at);
            rest = after;
            return Some(Ok(Piece::Text(text)));
        }
        if brace == "}" {
            rest = "";
            return Some(Err(
                "has a } that closes nothing: write }} for a brace".to_owned()
            ));
        }
        let Some(end) = rest.find('}') else {
            rest = "";
            return Some(Err(
                "has a { that nothing closes: write {{ for a brace".to_owned()
            ));
        };
        let named = &rest[1..end];
        rest = &rest[end + 1..];
        let (field, count) = match named.strip_suffix(".count") {
            Some(field) => (field, true),
            None => (named, false),
        };
        Some(Ok(Piece::Slot(Slot { field, count })))
    })
}
