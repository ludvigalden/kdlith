//! Where a part of a bound text stands in the source that spells it.

use kdlith_diagnostic::ByteSpan;

/// One run of a string literal as it reads: where it starts in the text
/// the literal reads as, where in the source, and, for a character the
/// source spells with an escape or a newline, how long that spelling is.
struct Run {
    text: usize,
    source: usize,
    spelled: Option<usize>,
}

/// A string literal of the source: the text it reads as, and where each
/// character of that text is spelled.
struct Literal {
    text: String,
    runs: Vec<Run>,
}

impl Literal {
    /// Read `source`, one whole string the parser accepted.
    fn read(source: &str) -> Self {
        let mut literal = Self {
            text: String::with_capacity(source.len()),
            runs: Vec::new(),
        };
        let unhashed = source.trim_start_matches('#');
        let hashes = source.len() - unhashed.len();
        let quotes = match unhashed.as_bytes() {
            [b'"', b'"', b'"', ..] => 3,
            [b'"', ..] => 1,
            _ => {
                literal.verbatim(source, 0);
                return literal;
            }
        };
        let open = hashes + quotes;
        let close = source.len().saturating_sub(open).max(open);
        let body = source.get(open..close).unwrap_or_default();
        if quotes == 1 {
            literal.line(body, open, hashes == 0);
            return literal;
        }
        // The first line holds the opener alone, the last the
        // indentation every line drops.
        let indent = body.rsplit(is_newline).next().unwrap_or_default();
        let mut at = open;
        let mut lines = body.split_inclusive(is_newline).peekable();
        let mut first = true;
        let mut previous = None;
        // Whether an escape took the newline, so the line goes on.
        let mut continued = false;
        while let Some(line) = lines.next() {
            let start = at;
            at += line.len();
            // The two characters of a CRLF end one line.
            if previous == Some('\r') && line == "\n" {
                previous = None;
                continue;
            }
            previous = line.chars().next_back().filter(|ch| is_newline(*ch));
            let held = line.trim_end_matches(is_newline);
            if first {
                first = false;
                continue;
            }
            if lines.peek().is_none() && previous.is_none() {
                break;
            }
            if !held.trim().is_empty() {
                let dropped = if continued {
                    held.len() - held.trim_start().len()
                } else if held.starts_with(indent) {
                    indent.len()
                } else {
                    0
                };
                continued = literal.line(&held[dropped..], start + dropped, hashes == 0);
            }
            if !continued {
                literal.escaped('\n', start + held.len(), line.len() - held.len());
            }
        }
        // The newline before the closing line is not the text's.
        if literal.text.pop().is_some() {
            literal.runs.pop();
        }
        literal
    }

    /// Text the source spells as it reads.
    fn verbatim(&mut self, text: &str, source: usize) {
        if !text.is_empty() {
            self.runs.push(Run {
                text: self.text.len(),
                source,
                spelled: None,
            });
            self.text.push_str(text);
        }
    }

    /// One character the source spells in `len` bytes.
    fn escaped(&mut self, ch: char, source: usize, len: usize) {
        self.runs.push(Run {
            text: self.text.len(),
            source,
            spelled: Some(len),
        });
        self.text.push(ch);
    }

    /// The text of one line, `at` where it starts in the source; whether
    /// it ends in an escape that takes the whitespace after it.
    fn line(&mut self, mut line: &str, mut at: usize, escapes: bool) -> bool {
        while let Some(plain) = line.find('\\').filter(|_| escapes) {
            self.verbatim(&line[..plain], at);
            line = &line[plain..];
            at += plain;
            let (ch, len) = escape(line);
            if let Some(ch) = ch {
                self.escaped(ch, at, len);
            }
            line = &line[len..];
            at += len;
            if ch.is_none() && line.is_empty() {
                return true;
            }
        }
        self.verbatim(line, at);
        false
    }

    /// Where the source spells the character starting at `at`, `len`
    /// bytes long in the text.
    fn character(&self, at: usize, len: usize) -> Option<(usize, usize)> {
        let run = self.runs.partition_point(|run| run.text <= at);
        let run = self.runs.get(run.checked_sub(1)?)?;
        let start = run.source + (at - run.text);
        Some(match run.spelled {
            Some(len) => (run.source, run.source + len),
            None => (start, start + len),
        })
    }
}

/// Where the value starts in `source`, an argument, a scalar child's
/// text, or a property as it is written, name and all.
fn value_start(source: &str) -> usize {
    let named = blank_end(source, name_end(source, 0));
    let at = match source[named..].strip_prefix('=') {
        Some(_) => blank_end(source, named + 1),
        None => 0,
    };
    // A type annotation stands before the value it annotates.
    if !source[at..].starts_with('(') {
        return at;
    }
    let closed = blank_end(source, name_end(source, blank_end(source, at + 1)));
    match source[closed..].strip_prefix(')') {
        Some(_) => blank_end(source, closed + 1),
        None => at,
    }
}

/// Where the space at `at` ends in `source`: whitespace, comments and
/// the escapes that carry a line on.
fn blank_end(source: &str, mut at: usize) -> usize {
    loop {
        let rest = &source[at..];
        let blank = |ch: char| ch.is_whitespace() || ch == '\\' || ch == '\u{FEFF}';
        let skipped = rest.len() - rest.trim_start_matches(blank).len();
        let commented = match &rest.as_bytes()[skipped..] {
            [b'/', b'/', ..] => rest[skipped..].find(is_newline),
            [b'/', b'*', ..] => comment_len(&rest[skipped..]),
            _ => None,
        };
        at += skipped;
        match commented {
            Some(len) => at += len,
            None => return at,
        }
    }
}

/// How long the block comment `source` starts with is, those within it
/// counted in.
fn comment_len(source: &str) -> Option<usize> {
    let bytes = source.as_bytes();
    let (mut at, mut depth) = (0, 0usize);
    while let Some(pair) = bytes.get(at..at + 2) {
        match pair {
            b"/*" => depth += 1,
            b"*/" => depth -= 1,
            _ => {
                at += 1;
                continue;
            }
        }
        at += 2;
        if depth == 0 {
            return Some(at);
        }
    }
    None
}

/// Where the string at `at`, a property's name or a type's, ends in
/// `source`.
fn name_end(source: &str, at: usize) -> usize {
    let name = &source[at..];
    let unhashed = name.trim_start_matches('#');
    let hashes = name.len() - unhashed.len();
    let quotes = if unhashed.starts_with("\"\"\"") { 3 } else { 1 };
    let Some(body) = unhashed.strip_prefix(&"\"\"\""[..quotes]) else {
        let ends = |ch: char| "=()[]{}/\\\";#".contains(ch) || ch.is_whitespace();
        return at + name.find(ends).unwrap_or(name.len());
    };
    let open = hashes + quotes;
    let closer = format!("{}{}", &"\"\"\""[..quotes], &name[..hashes]);
    let mut escaped = false;
    for (offset, ch) in body.char_indices() {
        if ch == '"' && !escaped && body[offset..].starts_with(&closer) {
            return at + open + offset + closer.len();
        }
        escaped = hashes == 0 && ch == '\\' && !escaped;
    }
    source.len()
}

/// The character an escape at the start of `text` spells, none for one
/// that skips whitespace, and the escape's length.
fn escape(text: &str) -> (Option<char>, usize) {
    let mut rest = text[1..].chars();
    let Some(written) = rest.next() else {
        return (None, text.len());
    };
    let ch = match written {
        'n' => '\n',
        'r' => '\r',
        't' => '\t',
        'b' => '\u{8}',
        'f' => '\u{C}',
        's' => ' ',
        'u' => {
            let len = text.find('}').map_or(text.len(), |end| end + 1);
            let digits = text.get(3..len.saturating_sub(1)).unwrap_or_default();
            let ch = u32::from_str_radix(digits, 16)
                .ok()
                .and_then(char::from_u32);
            return (ch, len);
        }
        ch if ch.is_whitespace() => {
            let skipped = text[1..].trim_start();
            return (None, text.len() - skipped.len());
        }
        ch => ch,
    };
    (Some(ch), 1 + written.len_utf8())
}

/// Whether KDL ends a line at `ch`.
fn is_newline(ch: char) -> bool {
    matches!(
        ch,
        '\r' | '\n' | '\u{85}' | '\u{B}' | '\u{C}' | '\u{2028}' | '\u{2029}'
    )
}

/// Where the parts of one bound text stand in the source.
pub(super) struct Spelling {
    literal: Literal,
    /// Where each byte offset of the bound text stands in the literal's,
    /// as runs of (bound, literal) that advance together; `None` when
    /// the bound text is not the literal's.
    aligned: Option<Vec<(usize, usize)>>,
    /// Where in `span` the literal starts.
    start: usize,
    span: ByteSpan,
}

impl Spelling {
    /// The spelling of `text`, bound from the value `source` holds at
    /// `span`.
    pub(super) fn new(text: &str, source: &str, span: ByteSpan) -> Self {
        let source = source
            .get(span.start as usize..span.end as usize)
            .unwrap_or_default();
        let start = value_start(source);
        // The span of an argument goes on through the space after it.
        let literal = Literal::read(&source[start..name_end(source, start)]);
        let aligned = align(text, &literal.text);
        Self {
            literal,
            aligned,
            start,
            span,
        }
    }

    /// Where the source spells `range` of `text`, the text this is the
    /// spelling of: the whole value's span when it cannot be told.
    pub(super) fn of(&self, text: &str, range: &std::ops::Range<usize>) -> ByteSpan {
        self.part(text, range).unwrap_or(self.span)
    }

    fn part(&self, text: &str, range: &std::ops::Range<usize>) -> Option<ByteSpan> {
        let part = text.get(range.clone())?;
        let last = part.chars().next_back()?;
        // A folded space stands for a run of them, of which it does not
        // say how far the match reaches.
        let folded = self.aligned.as_ref().is_some_and(|runs| runs.len() > 1);
        if folded && (last.is_whitespace() || part.starts_with(char::is_whitespace)) {
            return None;
        }
        let (start, _) = self.character(range.start, part.chars().next()?.len_utf8())?;
        let (_, end) = self.character(range.end - last.len_utf8(), last.len_utf8())?;
        let base = self.span.start as usize + self.start;
        Some(ByteSpan::new(
            u32::try_from(base + start).ok()?,
            u32::try_from(base + end).ok()?,
        ))
    }

    fn character(&self, at: usize, len: usize) -> Option<(usize, usize)> {
        let aligned = self.aligned.as_ref()?;
        let run = aligned.partition_point(|(bound, _)| *bound <= at);
        let (bound, literal) = aligned.get(run.checked_sub(1)?)?;
        self.literal.character(literal + (at - bound), len)
    }
}

/// How `text` was read from `literal`: the same text, the one part of it
/// a pattern captured, or the text with its whitespace folded.
fn align(text: &str, literal: &str) -> Option<Vec<(usize, usize)>> {
    if text == literal {
        return Some(vec![(0, 0)]);
    }
    if let Some(at) = literal.find(text) {
        // Found twice, it does not say which of the two was read.
        let next = at + text.chars().next().map_or(0, char::len_utf8);
        return (!literal[next..].contains(text)).then(|| vec![(0, at)]);
    }
    let space = |text: &str| text.len() - text.trim_start().len();
    let (mut bound, mut at) = (0, space(literal));
    let mut runs = vec![(bound, at)];
    while bound < text.len() {
        let (left, right) = (space(&text[bound..]), space(&literal[at..]));
        if (left == 0) != (right == 0) {
            return None;
        }
        if left > 0 {
            (bound, at) = (bound + left, at + right);
            runs.push((bound, at));
            continue;
        }
        let (ours, theirs) = (text[bound..].chars().next(), literal[at..].chars().next());
        if ours != theirs {
            return None;
        }
        let len = ours.map_or(1, char::len_utf8);
        (bound, at) = (bound + len, at + len);
    }
    literal[at..].trim().is_empty().then_some(runs)
}
