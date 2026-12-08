//! The grammars of the semantic string formats: `duration`,
//! `byte-size`, `url`, `http-method`, `glob`, `regex`, `timestamp`, and
//! `selector`. Each checker is a small hand parser with no dependency
//! beyond the regex crate the engine's patterns already use, and
//! returns the first rule a value breaks, in words that name the rule
//! and the offending byte offset where there is one. The grammars are
//! stated in `context/profiles/usage/packages/authoring/reference/types.md`;
//! this file is their implementation, and the two move together.

/// The shape every checker returns: `Ok` when the whole text follows
/// the grammar, else the rule that failed.
pub(crate) type Check = Result<(), String>;

fn at(text: &str, offset: usize) -> String {
    match text.get(offset..).and_then(|rest| rest.chars().next()) {
        Some(found) => format!("{found:?} at byte {offset}"),
        None => "the end of the text".to_owned(),
    }
}

fn digits(text: &str, from: usize) -> usize {
    text.as_bytes()[from..]
        .iter()
        .take_while(|b| b.is_ascii_digit())
        .count()
}

/// `1h30m`, `250ms`, `0s`: one or more `<digits><unit>` groups, units
/// from `d h m s ms`, each at most once and in descending order.
pub(crate) fn duration(text: &str) -> Check {
    const UNITS: [&str; 5] = ["d", "h", "m", "s", "ms"];
    if text.is_empty() {
        return Err("a duration is not empty".to_owned());
    }
    let mut previous: Option<usize> = None;
    let mut position = 0;
    while position < text.len() {
        let count = digits(text, position);
        if count == 0 {
            return Err(format!(
                "expected digits for a duration group, found {}",
                at(text, position)
            ));
        }
        position += count;
        let letters = text.as_bytes()[position..]
            .iter()
            .take_while(|b| b.is_ascii_alphabetic())
            .count();
        let unit = &text[position..position + letters];
        let Some(found) = UNITS.iter().position(|known| *known == unit) else {
            return Err(if letters == 0 {
                format!(
                    "expected a unit (d, h, m, s, ms) after the digits, found {}",
                    at(text, position)
                )
            } else {
                format!("{unit:?} is not a duration unit; the units are d, h, m, s, ms")
            });
        };
        match previous {
            Some(earlier) if earlier == found => {
                return Err(format!("unit {unit} appears twice"));
            }
            Some(earlier) if earlier > found => {
                return Err(format!(
                    "unit {unit} follows a smaller unit; groups run in the order d, h, m, s, ms"
                ));
            }
            _ => {}
        }
        previous = Some(found);
        position += letters;
    }
    Ok(())
}

/// `512KiB`: digits, then exactly one of `B KB MB GB TB KiB MiB GiB
/// TiB`, case as written.
pub(crate) fn byte_size(text: &str) -> Check {
    const UNITS: [&str; 9] = ["B", "KB", "MB", "GB", "TB", "KiB", "MiB", "GiB", "TiB"];
    let count = digits(text, 0);
    if count == 0 {
        return Err(format!("expected digits first, found {}", at(text, 0)));
    }
    let unit = &text[count..];
    if UNITS.contains(&unit) {
        Ok(())
    } else if unit.is_empty() {
        Err("expected a unit after the digits (B, KB, MB, GB, TB, KiB, MiB, GiB, TiB)".to_owned())
    } else {
        Err(format!(
            "{unit:?} is not a byte-size unit; the units are B, KB, MB, GB, TB, KiB, MiB, GiB, TiB, exact case"
        ))
    }
}

const METHODS: [&str; 9] = [
    "GET", "HEAD", "POST", "PUT", "DELETE", "CONNECT", "OPTIONS", "TRACE", "PATCH",
];

/// One of the nine request methods of RFC 9110 and RFC 5789, uppercase.
pub(crate) fn http_method(text: &str) -> Check {
    if METHODS.contains(&text) {
        Ok(())
    } else {
        Err(format!(
            "{text:?} is not an HTTP method; the methods are {}, uppercase",
            METHODS.join(", ")
        ))
    }
}

/// `http://` or `https://`, a host, an optional port, then an optional
/// path, query, and fragment.
pub(crate) fn url(text: &str) -> Check {
    let rest = if let Some(rest) = text.strip_prefix("https://") {
        rest
    } else if let Some(rest) = text.strip_prefix("http://") {
        rest
    } else {
        return Err("a url starts with http:// or https:// (lowercase)".to_owned());
    };
    let base = text.len() - rest.len();
    let authority_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let authority = &rest[..authority_end];
    if authority.contains('@') {
        return Err("a url carries no user information (user@host)".to_owned());
    }
    let (host, port) = if let Some(inner) = authority.strip_prefix('[') {
        let Some(close) = inner.find(']') else {
            return Err("an IPv6 host opened with [ is closed with ]".to_owned());
        };
        let (literal, after) = (&inner[..close], &inner[close + 1..]);
        ipv6_literal(literal)?;
        match after {
            "" => (&authority[..close + 2], None),
            _ => match after.strip_prefix(':') {
                Some(port) => (&authority[..close + 2], Some(port)),
                None => {
                    return Err(format!(
                        "expected : or the end after ], found {}",
                        at(text, base + close + 2)
                    ));
                }
            },
        }
    } else {
        match authority.split_once(':') {
            Some((host, port)) => (host, Some(port)),
            None => (authority, None),
        }
    };
    if host.is_empty() {
        return Err("the host is not empty".to_owned());
    }
    if !host.starts_with('[') {
        hostname(host)?;
    }
    if let Some(port) = port {
        if port.is_empty() || port.len() > 5 || !port.bytes().all(|b| b.is_ascii_digit()) {
            return Err(format!("{port:?} is not a port: one to five digits"));
        }
        if port.parse::<u32>().is_ok_and(|value| value > 65_535) {
            return Err(format!("port {port} is above 65535"));
        }
    }
    let tail = &rest[authority_end..];
    let (before_fragment, fragment) = match tail.split_once('#') {
        Some((before, fragment)) => (before, Some(fragment)),
        None => (tail, None),
    };
    let (path, query) = match before_fragment.split_once('?') {
        Some((path, query)) => (path, Some(query)),
        None => (before_fragment, None),
    };
    uri_text(path, false, "path")?;
    if let Some(query) = query {
        uri_text(query, true, "query")?;
    }
    if let Some(fragment) = fragment {
        uri_text(fragment, true, "fragment")?;
    }
    Ok(())
}

/// A registered name: dot-separated labels of ASCII letters, digits,
/// `-` and `_`, none empty and none starting or ending with `-`, with
/// one optional trailing dot.
fn hostname(host: &str) -> Check {
    let host = host.strip_suffix('.').unwrap_or(host);
    if host.is_empty() {
        return Err("the host is not empty".to_owned());
    }
    for label in host.split('.') {
        if label.is_empty() {
            return Err("a host has no empty label (a doubled or leading dot)".to_owned());
        }
        if let Some(bad) = label
            .chars()
            .find(|c| !(c.is_ascii_alphanumeric() || *c == '-' || *c == '_'))
        {
            return Err(format!("{bad:?} is not allowed in a host name"));
        }
        if label.starts_with('-') || label.ends_with('-') {
            return Err(format!("host label {label:?} starts or ends with -"));
        }
    }
    Ok(())
}

/// The text between the brackets of an IPv6 host: an address as
/// `std::net::Ipv6Addr` parses it (RFC 4291 text forms, an embedded
/// IPv4 tail included). A zone identifier (`%25eth0`) is rejected: a
/// zone names an interface of one machine, which no URL a document
/// carries can mean.
fn ipv6_literal(literal: &str) -> Check {
    literal
        .parse::<std::net::Ipv6Addr>()
        .map(|_| ())
        .map_err(|_| format!("{literal:?} is not an IPv6 address"))
}

/// The characters of a path, query, or fragment: unreserved, sub-delims,
/// `:`, `@`, `/` and (query and fragment) `?`, with percent escapes of
/// two hex digits. A path is empty or starts with `/`.
fn uri_text(text: &str, question: bool, part: &str) -> Check {
    if part == "path" && !text.is_empty() && !text.starts_with('/') {
        return Err("a path starts with /".to_owned());
    }
    let bytes = text.as_bytes();
    let mut index = 0;
    while index < bytes.len() {
        let b = bytes[index];
        let plain = b.is_ascii_alphanumeric()
            || b"-._~!$&'()*+,;=:@/".contains(&b)
            || (question && b == b'?');
        if b == b'%' {
            let pair = bytes.get(index + 1..index + 3);
            if !pair.is_some_and(|pair| pair.iter().all(u8::is_ascii_hexdigit)) {
                return Err(format!("a % in the {part} is followed by two hex digits"));
            }
            index += 3;
        } else if plain {
            index += 1;
        } else {
            let found = text[index..].chars().next().unwrap_or(' ');
            return Err(format!(
                "{found:?} is not allowed in the {part} (percent-encode it)"
            ));
        }
    }
    Ok(())
}

/// A glob over `*`, `**`, `?`, classes `[a-z]` and `[!x]`, and
/// alternations `{a,b}`.
pub(crate) fn glob(text: &str) -> Check {
    if text.is_empty() {
        return Err("a glob is not empty".to_owned());
    }
    let chars: Vec<char> = text.chars().collect();
    let mut index = 0;
    let mut braces: Option<usize> = None;
    let mut alternatives = 0;
    let mut tokens = 0;
    while index < chars.len() {
        match chars[index] {
            '\\' => {
                if index + 1 >= chars.len() {
                    return Err("a trailing \\ escapes nothing".to_owned());
                }
                index += 2;
                tokens += 1;
            }
            '*' => {
                let run = chars[index..].iter().take_while(|c| **c == '*').count();
                if run > 2 {
                    return Err(format!(
                        "a run of {run} * at character {index}: write * or **"
                    ));
                }
                index += run;
                tokens += 1;
            }
            '?' => {
                index += 1;
                tokens += 1;
            }
            '[' => {
                index = glob_class(&chars, index)?;
                tokens += 1;
            }
            ']' => return Err(format!("] at character {index} closes no class")),
            '{' => {
                if braces.is_some() {
                    return Err(format!(
                        "{{ at character {index} nests inside an alternation"
                    ));
                }
                braces = Some(index);
                alternatives = 1;
                tokens = 0;
                index += 1;
            }
            ',' if braces.is_some() => {
                if tokens == 0 {
                    return Err(format!(
                        "an empty alternative before the , at character {index}"
                    ));
                }
                alternatives += 1;
                tokens = 0;
                index += 1;
            }
            '}' => {
                let Some(open) = braces else {
                    return Err(format!("}} at character {index} closes no alternation"));
                };
                if tokens == 0 {
                    return Err(format!(
                        "an empty alternative before the }} at character {index}"
                    ));
                }
                if alternatives < 2 {
                    return Err(format!(
                        "the alternation at character {open} has one alternative: write {{a,b}} with a comma"
                    ));
                }
                braces = None;
                tokens = 1;
                index += 1;
            }
            _ => {
                index += 1;
                tokens += 1;
            }
        }
    }
    if let Some(open) = braces {
        return Err(format!("the {{ at character {open} is never closed"));
    }
    Ok(())
}

/// The class opened at `open`: an optional `!` or `^`, then members
/// (a character, an escape, or a range `a-z`), up to `]`. Returns the
/// index after the `]`.
fn glob_class(chars: &[char], open: usize) -> Result<usize, String> {
    let mut index = open + 1;
    if matches!(chars.get(index), Some('!' | '^')) {
        index += 1;
    }
    let mut members = 0;
    let mut previous: Option<char> = None;
    loop {
        let Some(&c) = chars.get(index) else {
            return Err(format!("the [ at character {open} is never closed"));
        };
        match c {
            ']' => {
                if members == 0 {
                    return Err(format!("the class at character {open} is empty"));
                }
                return Ok(index + 1);
            }
            '[' => {
                return Err(format!(
                    "[ at character {index} inside a class: escape it as \\["
                ));
            }
            '-' if previous.is_some() && chars.get(index + 1).is_some_and(|c| *c != ']') => {
                let (end, next) = match chars[index + 1] {
                    '\\' => match chars.get(index + 2) {
                        Some(&escaped) => (escaped, index + 3),
                        None => return Err("a trailing \\ escapes nothing".to_owned()),
                    },
                    '[' => {
                        return Err(format!(
                            "[ at character {} inside a class: escape it as \\[",
                            index + 1
                        ));
                    }
                    other => (other, index + 2),
                };
                let start = previous.take().unwrap_or(end);
                if end < start {
                    return Err(format!("the range {start}-{end} runs backwards"));
                }
                index = next;
            }
            '\\' => {
                let Some(&escaped) = chars.get(index + 1) else {
                    return Err("a trailing \\ escapes nothing".to_owned());
                };
                previous = Some(escaped);
                members += 1;
                index += 2;
            }
            other => {
                previous = Some(other);
                members += 1;
                index += 1;
            }
        }
    }
}

thread_local! {
    /// The last regex that failed to compile and its message. A value
    /// that fails to decode is classified right after, and reads this
    /// instead of compiling the same text again.
    static LAST_REGEX_FAILURE: std::cell::RefCell<Option<(String, String)>> =
        const { std::cell::RefCell::new(None) };
}

/// A regular expression the engine's regex support compiles, as the
/// text stands: no anchors are added around it, as a `pattern` adds.
pub(crate) fn regex(text: &str) -> Check {
    if let Some(reason) = LAST_REGEX_FAILURE.with(|last| {
        last.borrow()
            .as_ref()
            .filter(|(failed, _)| failed == text)
            .map(|(_, reason)| reason.clone())
    }) {
        return Err(reason);
    }
    crate::pattern::compile(text).map(|_| ()).map_err(|error| {
        let message = error.to_string();
        let detail = message
            .lines()
            .rev()
            .find_map(|line| line.trim().strip_prefix("error: "))
            .unwrap_or(message.trim());
        let reason = format!("the regular expression does not compile: {detail}");
        LAST_REGEX_FAILURE
            .with(|last| *last.borrow_mut() = Some((text.to_owned(), reason.clone())));
        reason
    })
}

/// RFC 3339 `date-time` with a mandatory offset: `YYYY-MM-DDTHH:MM:SS`,
/// an optional `.` and one or more fraction digits, then `Z` or
/// `+hh:mm` / `-hh:mm`.
pub(crate) fn timestamp(text: &str) -> Check {
    let bytes = text.as_bytes();
    let number = |from: usize, len: usize, what: &str| -> Result<u32, String> {
        let slice = bytes.get(from..from + len);
        match slice {
            Some(slice) if slice.iter().all(u8::is_ascii_digit) => Ok(slice
                .iter()
                .fold(0u32, |sum, b| sum * 10 + u32::from(b - b'0'))),
            _ => Err(format!(
                "expected {len} digits for the {what} at byte {from}"
            )),
        }
    };
    let expect = |from: usize, want: u8| -> Check {
        match bytes.get(from) {
            Some(found) if *found == want => Ok(()),
            _ => Err(format!("expected {:?} at byte {from}", want as char)),
        }
    };
    let year = number(0, 4, "year")?;
    expect(4, b'-')?;
    let month = number(5, 2, "month")?;
    expect(7, b'-')?;
    let day = number(8, 2, "day")?;
    expect(10, b'T')?;
    let hour = number(11, 2, "hour")?;
    expect(13, b':')?;
    let minute = number(14, 2, "minute")?;
    expect(16, b':')?;
    let second = number(17, 2, "second")?;
    if !(1..=12).contains(&month) {
        return Err(format!("month {month:02} is outside 01-12"));
    }
    let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
    let longest = match month {
        2 if leap => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    };
    if !(1..=longest).contains(&day) {
        return Err(format!(
            "day {day:02} is outside 01-{longest} for {year:04}-{month:02}"
        ));
    }
    if hour > 23 {
        return Err(format!("hour {hour:02} is outside 00-23"));
    }
    if minute > 59 {
        return Err(format!("minute {minute:02} is outside 00-59"));
    }
    let mut position = 19;
    if bytes.get(position) == Some(&b'.') {
        let count = digits(text, position + 1);
        if count == 0 {
            return Err("a fraction has at least one digit after the .".to_owned());
        }
        position += 1 + count;
    }
    let offset_minutes: i32 = match bytes.get(position) {
        Some(b'Z') => {
            position += 1;
            0
        }
        Some(sign @ (b'+' | b'-')) => {
            let hours = number(position + 1, 2, "offset hour")?;
            expect(position + 3, b':')?;
            let minutes = number(position + 4, 2, "offset minute")?;
            if hours > 23 {
                return Err(format!("offset hour {hours:02} is outside 00-23"));
            }
            if minutes > 59 {
                return Err(format!("offset minute {minutes:02} is outside 00-59"));
            }
            position += 6;
            let magnitude = (hours * 60 + minutes) as i32;
            if *sign == b'-' { -magnitude } else { magnitude }
        }
        _ => {
            return Err(
                "the offset is required: Z, or + or - and hh:mm (the text ends without one or has another character)"
                    .to_owned(),
            );
        }
    };
    if position != text.len() {
        return Err(format!(
            "unexpected {} after the offset",
            at(text, position)
        ));
    }
    if second > 60 {
        return Err(format!("second {second:02} is outside 00-60"));
    }
    if second == 60 {
        // A leap second: only the last minute of a UTC day carries one.
        let utc = (hour as i32 * 60 + minute as i32 - offset_minutes).rem_euclid(24 * 60);
        if utc != 23 * 60 + 59 {
            return Err("second 60 is only valid at 23:59 UTC".to_owned());
        }
    }
    Ok(())
}

fn css_ident(text: &[u8], from: usize) -> Option<usize> {
    let mut index = from;
    if text.get(index) == Some(&b'-') {
        index += 1;
    }
    match text.get(index) {
        Some(b) if b.is_ascii_alphabetic() || *b == b'_' => index += 1,
        _ => return None,
    }
    while text
        .get(index)
        .is_some_and(|b| b.is_ascii_alphanumeric() || *b == b'_' || *b == b'-')
    {
        index += 1;
    }
    Some(index)
}

fn css_space(b: u8) -> bool {
    matches!(b, b' ' | b'\t' | b'\n' | b'\r' | 0x0c)
}

/// A comma list of complex selectors in the subset: type or `*`, `#id`,
/// `.class`, `[attr]`, `[attr OP value]`, `:pseudo`, `:pseudo(...)`,
/// joined by descendant (whitespace), `>`, `+`, and `~` combinators.
pub(crate) fn selector(text: &str) -> Check {
    let bytes = text.as_bytes();
    if bytes.is_empty() {
        return Err("a selector is not empty".to_owned());
    }
    if css_space(bytes[0]) || css_space(bytes[bytes.len() - 1]) {
        return Err("a selector has no leading or trailing whitespace".to_owned());
    }
    let mut index = 0;
    loop {
        index = compound(text, index)?;
        // After a compound: end, a comma, or a combinator.
        let space_start = index;
        while bytes.get(index).is_some_and(|b| css_space(*b)) {
            index += 1;
        }
        let spaced = index > space_start;
        match bytes.get(index) {
            None => return Ok(()),
            Some(b',') => {
                index += 1;
                skip_space(bytes, &mut index);
            }
            Some(b'>' | b'+' | b'~') => {
                index += 1;
                skip_space(bytes, &mut index);
            }
            Some(_) if spaced => {}
            Some(_) => return Err(format!("unexpected {}", at(text, index))),
        }
        if index >= bytes.len() {
            return Err("a combinator or comma is followed by a selector".to_owned());
        }
    }
}

fn skip_space(bytes: &[u8], index: &mut usize) {
    while bytes.get(*index).is_some_and(|b| css_space(*b)) {
        *index += 1;
    }
}

/// One compound selector at `from`; returns the index after it.
fn compound(text: &str, from: usize) -> Result<usize, String> {
    let bytes = text.as_bytes();
    let mut index = from;
    let mut parts = 0;
    if bytes.get(index) == Some(&b'*') {
        index += 1;
        parts += 1;
    } else if let Some(end) = css_ident(bytes, index) {
        index = end;
        parts += 1;
    }
    loop {
        match bytes.get(index) {
            Some(b'#' | b'.') => {
                let Some(end) = css_ident(bytes, index + 1) else {
                    return Err(format!(
                        "expected a name after {}, found {}",
                        bytes[index] as char,
                        at(text, index + 1)
                    ));
                };
                index = end;
            }
            Some(b'[') => index = attribute(text, index)?,
            Some(b':') => {
                if bytes.get(index + 1) == Some(&b':') {
                    return Err(format!(
                        "pseudo-elements (::) are outside the subset, at byte {index}"
                    ));
                }
                let Some(end) = css_ident(bytes, index + 1) else {
                    return Err(format!(
                        "expected a pseudo-class name after :, found {}",
                        at(text, index + 1)
                    ));
                };
                index = end;
                if bytes.get(index) == Some(&b'(') {
                    index = pseudo_arguments(text, index)?;
                }
            }
            Some(b'*') if parts > 0 => {
                return Err(format!(
                    "* is only a compound's first part, at byte {index}"
                ));
            }
            _ => break,
        }
        parts += 1;
    }
    if parts == 0 {
        return Err(format!("expected a selector, found {}", at(text, index)));
    }
    Ok(index)
}

/// `[name]` or `[name OP value FLAG?]` at `from`.
fn attribute(text: &str, from: usize) -> Result<usize, String> {
    let bytes = text.as_bytes();
    let mut index = from + 1;
    skip_space(bytes, &mut index);
    let Some(end) = css_ident(bytes, index) else {
        return Err(format!(
            "expected an attribute name, found {}",
            at(text, index)
        ));
    };
    index = end;
    skip_space(bytes, &mut index);
    match bytes.get(index) {
        Some(b']') => return Ok(index + 1),
        Some(b'=') => index += 1,
        Some(b'~' | b'|' | b'^' | b'$' | b'*') if bytes.get(index + 1) == Some(&b'=') => {
            index += 2;
        }
        _ => {
            return Err(format!(
                "expected ] or one of = ~= |= ^= $= *=, found {}",
                at(text, index)
            ));
        }
    }
    skip_space(bytes, &mut index);
    match bytes.get(index) {
        Some(quote @ (b'"' | b'\'')) => {
            index += 1;
            loop {
                match bytes.get(index) {
                    None => return Err("a quoted attribute value is never closed".to_owned()),
                    Some(b'\\') => {
                        if index + 1 >= bytes.len() {
                            return Err("a trailing \\ escapes nothing".to_owned());
                        }
                        index += 2;
                    }
                    Some(found) if found == quote => {
                        index += 1;
                        break;
                    }
                    Some(_) => index += 1,
                }
            }
        }
        _ => match css_ident(bytes, index) {
            Some(end) => index = end,
            None => {
                return Err(format!(
                    "expected a quoted string or a name as the attribute value, found {}",
                    at(text, index)
                ));
            }
        },
    }
    skip_space(bytes, &mut index);
    // An optional case flag, `i` or `s`, last before the bracket.
    if matches!(bytes.get(index), Some(b'i' | b's' | b'I' | b'S')) {
        let mut after = index + 1;
        skip_space(bytes, &mut after);
        if bytes.get(after) == Some(&b']') {
            index = after;
        }
    }
    if bytes.get(index) == Some(&b']') {
        Ok(index + 1)
    } else {
        Err(format!("expected ], found {}", at(text, index)))
    }
}

/// The parenthesised argument of a pseudo-class, opened at `open`:
/// balanced parentheses and terminated strings, not empty. What is
/// inside is not interpreted. Returns the index after `)`.
fn pseudo_arguments(text: &str, open: usize) -> Result<usize, String> {
    let bytes = text.as_bytes();
    let mut depth = 0;
    let mut index = open;
    let mut content = false;
    while let Some(&b) = bytes.get(index) {
        match b {
            b'(' => depth += 1,
            b')' => {
                depth -= 1;
                if depth == 0 {
                    if !content {
                        return Err(format!("the argument at byte {open} is empty"));
                    }
                    return Ok(index + 1);
                }
            }
            b'"' | b'\'' => {
                index += 1;
                loop {
                    match bytes.get(index) {
                        None => return Err("a quoted string is never closed".to_owned()),
                        Some(b'\\') => index += 1,
                        Some(found) if *found == b => break,
                        Some(_) => {}
                    }
                    index += 1;
                }
                content = true;
            }
            b'\\' => {
                index += 1;
                content = true;
            }
            other => {
                if !css_space(other) {
                    content = true;
                }
            }
        }
        index += 1;
    }
    Err(format!("the ( at byte {open} is never closed"))
}
