//! The grammars of the semantic string formats: `duration`,
//! `byte-size`, `url`, `http-method`, `glob`, `regex`, `timestamp`,
//! `selector`, and `date`. Each checker is a small hand parser with no dependency
//! beyond the regex crate the engine's patterns already use, and
//! returns the first rule a value breaks, in words that name the rule
//! and the offending byte offset where there is one. The grammars are
//! stated in `context/profiles/usage/packages/authoring/reference/types.md`;
//! this file is their implementation, and the two move together.

use crate::types::{DatePrecision, QuantitySpelling, UrlScheme};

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

/// A number of units: its digits without the point, and how many of them
/// follow it.
struct Amount<'t> {
    whole: &'t str,
    fraction: &'t str,
}

/// Why an amount of units is no count of the smallest one.
enum Uncounted {
    /// It is finer than the smallest unit.
    Finer,
    /// It is past what is counted.
    Past,
}

impl Amount<'_> {
    /// The amount times `per`, exactly.
    fn times(&self, per: u128) -> Result<u128, Uncounted> {
        let written = |b: &u8| *b != b'_';
        let fraction: Vec<u8> = (self.fraction.trim_end_matches(['0', '_']).bytes())
            .filter(written)
            .collect();
        // No digits after the point end in a zero, so they are whole units
        // only where a power of ten as long divides by twos or by fives.
        let fives = (0..).take_while(|n| per % 5u128.pow(n + 1) == 0).count();
        if fraction.len() > fives.max(per.trailing_zeros() as usize) {
            return Err(Uncounted::Finer);
        }
        // The fraction times `per`, from its last digit: every digit left
        // after the point must be a zero.
        let mut carried: u128 = 0;
        for digit in fraction.iter().rev() {
            let held = u128::from(digit - b'0') * per + carried;
            if held % 10 != 0 {
                return Err(Uncounted::Finer);
            }
            carried = held / 10;
        }
        let mut whole: u128 = 0;
        for digit in self.whole.bytes().filter(written) {
            whole = (whole.checked_mul(10))
                .and_then(|held| held.checked_add(u128::from(digit - b'0')))
                .ok_or(Uncounted::Past)?;
        }
        (whole.checked_mul(per))
            .and_then(|held| held.checked_add(carried))
            .ok_or(Uncounted::Past)
    }
}

/// The number `text` starts with, and what follows it. A fraction is read
/// only where the spelling admits one, and `_` between the digits, as KDL
/// writes them in a number, where they are `separated`.
fn amount(text: &str, spelling: QuantitySpelling, separated: bool) -> Option<(Amount<'_>, &str)> {
    let grouped = |text: &str| {
        let end = text.find(|c: char| !c.is_ascii_digit() && c != '_');
        end.unwrap_or(text.len())
    };
    let count = digits(text, 0);
    if count == 0 {
        return None;
    }
    let count = if separated { grouped(text) } else { count };
    let (whole, rest) = text.split_at(count);
    if spelling == QuantitySpelling::Free
        && let Some(after) = rest.strip_prefix('.')
        && digits(after, 0) > 0
    {
        let count = if separated {
            grouped(after)
        } else {
            digits(after, 0)
        };
        let (fraction, rest) = after.split_at(count);
        return Some((Amount { whole, fraction }, rest));
    }
    let fraction = "";
    Some((Amount { whole, fraction }, rest))
}

const SECOND: u128 = 1_000_000_000;
const DAY: u128 = 86_400 * SECOND;

/// A duration's units, from the longest, each with its nanoseconds.
const DURATION_UNITS: [(&str, u128); 9] = [
    ("w", 7 * DAY),
    ("d", DAY),
    ("h", 3_600 * SECOND),
    ("m", 60 * SECOND),
    ("s", SECOND),
    ("ms", 1_000_000),
    ("us", 1_000),
    ("µs", 1_000),
    ("ns", 1),
];

/// The units `strict` admits, `d` to `ms`.
const STRICT_UNITS: std::ops::Range<usize> = 1..6;

/// The nanoseconds of a duration. `strict` is `1h30m`, `250ms`, `0s`: one
/// or more `<digits><unit>` groups, units from `d h m s ms`, each at most
/// once and in descending order. `free` also admits `w`, `us` (or `µs`)
/// and `ns`, a fraction, and the ISO 8601 form (`PT2M`, `P1DT12H`). A
/// strict one of any length is a duration, and counts as the longest.
pub(crate) fn nanoseconds(text: &str, spelling: QuantitySpelling) -> Result<u128, String> {
    let (units, said) = match spelling {
        QuantitySpelling::Strict => (&DURATION_UNITS[STRICT_UNITS], "d, h, m, s, ms"),
        QuantitySpelling::Free => (&DURATION_UNITS[..], "w, d, h, m, s, ms, us, ns"),
    };
    if text.is_empty() {
        return Err("a duration is not empty".to_owned());
    }
    if spelling == QuantitySpelling::Free
        && let Some(period) = text.strip_prefix('P')
    {
        return iso_period(period);
    }
    let mut total: u128 = 0;
    let mut previous: Option<u128> = None;
    let mut rest = text;
    while !rest.is_empty() {
        let position = text.len() - rest.len();
        let Some((amount, after)) = amount(rest, spelling, false) else {
            return Err(format!(
                "expected digits for a duration group, found {}",
                at(text, position)
            ));
        };
        let letters = after.find(|c: char| !c.is_alphabetic());
        let (unit, next) = after.split_at(letters.unwrap_or(after.len()));
        let Some((_, per)) = units.iter().find(|(known, _)| *known == unit) else {
            return Err(if unit.is_empty() {
                format!(
                    "expected a unit ({said}) after the digits, found {}",
                    at(text, text.len() - after.len())
                )
            } else {
                format!("{unit:?} is not a duration unit; the units are {said}")
            });
        };
        match previous {
            Some(earlier) if earlier == *per => {
                return Err(format!("unit {unit} appears twice"));
            }
            Some(earlier) if earlier < *per => {
                return Err(format!(
                    "unit {unit} follows a smaller unit; groups run in the order {said}"
                ));
            }
            _ => {}
        }
        previous = Some(*per);
        total = lengthened(total, &amount, *per, spelling)?;
        rest = next;
    }
    Ok(total)
}

/// `total` and one more group.
fn lengthened(
    total: u128,
    amount: &Amount<'_>,
    per: u128,
    spelling: QuantitySpelling,
) -> Result<u128, String> {
    let sum = (amount.times(per)).and_then(|more| total.checked_add(more).ok_or(Uncounted::Past));
    match (sum, spelling) {
        (Ok(sum), _) => Ok(sum),
        (Err(_), QuantitySpelling::Strict) => Ok(u128::MAX),
        (Err(Uncounted::Finer), _) => Err("it is finer than a nanosecond".to_owned()),
        (Err(Uncounted::Past), _) => Err("it is longer than 2^128 nanoseconds".to_owned()),
    }
}

/// What follows the `P` of an ISO 8601 duration of a fixed length: weeks
/// and days, then after a `T` hours, minutes and seconds.
fn iso_period(period: &str) -> Result<u128, String> {
    const DATE: [(char, u128); 2] = [('W', 7 * DAY), ('D', DAY)];
    const TIME: [(char, u128); 3] = [('H', 3_600 * SECOND), ('M', 60 * SECOND), ('S', SECOND)];
    let (date, time) = match period.split_once('T') {
        Some((_, "")) => {
            return Err("T is followed by no hours, minutes or seconds".to_owned());
        }
        Some((date, time)) => (date, time),
        None if period.is_empty() => return Err("P is followed by no amount".to_owned()),
        None => (period, ""),
    };
    let mut total = 0;
    for (part, designators) in [(date, &DATE[..]), (time, &TIME[..])] {
        let (mut rest, mut allowed) = (part, designators);
        while !rest.is_empty() {
            let Some((amount, after)) = amount(rest, QuantitySpelling::Free, false) else {
                return Err(format!("expected digits, found {rest:?}"));
            };
            let Some(designator) = after.chars().next() else {
                return Err("its last amount has no designator".to_owned());
            };
            if designators.len() == DATE.len() && matches!(designator, 'Y' | 'M') {
                return Err(
                    "years and months have no fixed length; write weeks or days (P30D)".to_owned(),
                );
            }
            let Some(at) = allowed.iter().position(|(known, _)| *known == designator) else {
                return Err(format!(
                    "{designator:?} is out of place; the form is P1W2DT3H4M5S, any part of it left out"
                ));
            };
            total = lengthened(total, &amount, allowed[at].1, QuantitySpelling::Free)?;
            allowed = &allowed[at + 1..];
            rest = &after[designator.len_utf8()..];
        }
    }
    Ok(total)
}

/// The bytes of a byte size. `strict` is `512KiB`: digits, then exactly one
/// of `B KB MB GB TB KiB MiB GiB TiB`, case as written. `free` is an amount
/// that may have a fraction and `_` among its digits, a space or none, and one of `B kB MB GB TB PB
/// KiB MiB GiB TiB PiB` or no unit, up to 2^64 - 1 whole bytes. A strict
/// one of any size is a byte size, and counts as the largest.
pub(crate) fn bytes(text: &str, spelling: QuantitySpelling) -> Result<u128, String> {
    const UNITS: [(&str, u128); 12] = [
        ("B", 1),
        ("KB", 1_000),
        ("kB", 1_000),
        ("MB", 1_000_000),
        ("GB", 1_000_000_000),
        ("TB", 1_000_000_000_000),
        ("PB", 1_000_000_000_000_000),
        ("KiB", 1 << 10),
        ("MiB", 1 << 20),
        ("GiB", 1 << 30),
        ("TiB", 1 << 40),
        ("PiB", 1 << 50),
    ];
    let free = spelling == QuantitySpelling::Free;
    // The units of the other spelling alone.
    let other: &[&str] = if free { &["KB"] } else { &["kB", "PB", "PiB"] };
    let Some((amount, unit)) = amount(text, spelling, free) else {
        return Err(format!("expected digits first, found {}", at(text, 0)));
    };
    let unit = match unit.strip_prefix(' ') {
        Some("") => return Err("it ends in a space".to_owned()),
        Some(unit) if free => unit,
        _ => unit,
    };
    let known = UNITS.iter().filter(|(name, _)| !other.contains(name));
    let per = match unit {
        "" if free => 1,
        "" => {
            return Err(
                "expected a unit after the digits (B, KB, MB, GB, TB, KiB, MiB, GiB, TiB)"
                    .to_owned(),
            );
        }
        "KB" if free => {
            return Err("\"KB\" may be 1000 or 1024 bytes; write kB or KiB".to_owned());
        }
        unit => {
            let names: Vec<&str> = known.clone().map(|(name, _)| *name).collect();
            let found = known.clone().find(|(name, _)| *name == unit);
            let unknown = || {
                format!(
                    "{unit:?} is not a byte-size unit; the units are {}, exact case",
                    names.join(", ")
                )
            };
            found.ok_or_else(unknown)?.1
        }
    };
    match amount.times(per) {
        Ok(bytes) if !free || bytes <= u128::from(u64::MAX) => Ok(bytes),
        Err(Uncounted::Finer) => Err("it is not a whole number of bytes".to_owned()),
        _ if free => Err("it is more than 2^64 - 1 bytes".to_owned()),
        _ => Ok(u128::MAX),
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

/// A URL of one of `schemes`, each in lowercase and checked by its own
/// grammar.
pub(crate) fn url(text: &str, schemes: &[UrlScheme]) -> Check {
    let opened = |scheme: &UrlScheme| match scheme {
        UrlScheme::Http => "http://",
        UrlScheme::Https => "https://",
        UrlScheme::Mailto => "mailto:",
        UrlScheme::Tel => "tel:",
    };
    for scheme in schemes {
        let Some(rest) = text.strip_prefix(opened(scheme)) else {
            continue;
        };
        return match scheme {
            UrlScheme::Http | UrlScheme::Https => web_url(text, rest),
            UrlScheme::Mailto => mailto(rest),
            UrlScheme::Tel => tel(rest),
        };
    }
    let spelled: Vec<&str> = schemes.iter().map(opened).collect();
    Err(format!(
        "a url starts with {} (lowercase)",
        spelled.join(" or ")
    ))
}

/// The rest of a `mailto` URL (RFC 6068): addresses separated by commas,
/// then optional header fields after `?`. The addresses may be left out
/// when header fields follow.
fn mailto(rest: &str) -> Check {
    let (addresses, fields) = match rest.split_once('?') {
        Some((addresses, fields)) => (addresses, Some(fields)),
        None => (rest, None),
    };
    if let Some(fields) = fields {
        uri_text(fields, true, "header fields")?;
        if let Some(bad) = fields.split('&').find(|field| !field.contains('=')) {
            return Err(format!("the header field {bad:?} is not name=value"));
        }
    }
    if addresses.is_empty() && fields.is_some() {
        return Ok(());
    }
    for address in addresses.split(',') {
        let Some((local, host)) = address.rsplit_once('@') else {
            return Err(format!("{address:?} is not an address (name@host)"));
        };
        if local.is_empty() {
            return Err("an address has a name before the @".to_owned());
        }
        if let Some(bad) = local.chars().find(|c| matches!(c, '@' | '/')) {
            return Err(format!(
                "{bad:?} is not allowed in an address (percent-encode it)"
            ));
        }
        uri_text(local, false, "address")?;
        hostname(host)?;
    }
    Ok(())
}

/// The rest of a `tel` URL (RFC 3966): an optional `+`, digits with the
/// visual separators `-` `.` `(` `)`, then `;name=value` parameters. A
/// local number needs no `phone-context`, so `tel:112` is one.
fn tel(rest: &str) -> Check {
    let mut parts = rest.split(';');
    let number = parts.next().unwrap_or_default();
    let digits = number.strip_prefix('+').unwrap_or(number);
    if let Some(bad) = digits
        .chars()
        .find(|c| !(c.is_ascii_digit() || matches!(c, '-' | '.' | '(' | ')')))
    {
        return Err(format!("{bad:?} is not allowed in a telephone number"));
    }
    if !digits.bytes().any(|b| b.is_ascii_digit()) {
        return Err("a telephone number has at least one digit".to_owned());
    }
    for parameter in parts {
        let name = parameter.split('=').next().unwrap_or_default();
        if name.is_empty() || !name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') {
            return Err(format!("{parameter:?} is not a parameter (;name=value)"));
        }
        uri_text(parameter, false, "parameter")?;
    }
    Ok(())
}

/// What follows `http://` or `https://`: a host, an optional port, then
/// an optional path, query, and fragment.
fn web_url(text: &str, rest: &str) -> Check {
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
        let detail = crate::pattern::fault(&error);
        let reason = format!("the regular expression does not compile: {detail}");
        LAST_REGEX_FAILURE
            .with(|last| *last.borrow_mut() = Some((text.to_owned(), reason.clone())));
        reason
    })
}

/// The month, and the day if one is given, are ones the Gregorian
/// calendar has.
fn calendar(year: u32, month: u32, day: Option<u32>) -> Check {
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
    match day {
        Some(day) if !(1..=longest).contains(&day) => Err(format!(
            "day {day:02} is outside 01-{longest} for {year:04}-{month:02}"
        )),
        _ => Ok(()),
    }
}

/// A calendar date: `YYYY-MM-DD`, or as short as `precision` admits.
pub(crate) fn date(text: &str, precision: DatePrecision) -> Check {
    let forms = match precision {
        DatePrecision::Year => "YYYY, YYYY-MM or YYYY-MM-DD",
        DatePrecision::Month => "YYYY-MM or YYYY-MM-DD",
        DatePrecision::Day => "YYYY-MM-DD",
    };
    let shape = || format!("a date is written {forms}");
    let mut parts = Vec::new();
    for (at, part) in text.split('-').enumerate() {
        let width = if at == 0 { 4 } else { 2 };
        if at > 2 || part.len() != width || !part.bytes().all(|b| b.is_ascii_digit()) {
            return Err(shape());
        }
        parts.push(part.parse::<u32>().map_err(|_| shape())?);
    }
    let least = match precision {
        DatePrecision::Year => 1,
        DatePrecision::Month => 2,
        DatePrecision::Day => 3,
    };
    if parts.len() < least {
        return Err(shape());
    }
    match parts[..] {
        [year, month] => calendar(year, month, None),
        [year, month, day] => calendar(year, month, Some(day)),
        _ => Ok(()),
    }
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
    calendar(year, month, Some(day))?;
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

/// CSS whitespace: space, tab, line feed, carriage return, form feed.
fn css_space(b: u8) -> bool {
    matches!(b, b' ' | b'\t' | b'\n' | b'\r' | 0x0c)
}

/// How deep functional pseudos may nest. A stack-bound guard for
/// untrusted text, far above anything written by hand.
const SELECTOR_MAX_DEPTH: usize = 128;

/// A selector list as CSS Selectors Level 4 writes it in a stylesheet
/// rule's prelude or hands it to `querySelector`: complex selectors
/// separated by `,`, and every simple selector, pseudo-class,
/// pseudo-element, combinator, namespace, escape, string, comment, and
/// the nesting selector `&` the grammar has.
///
/// What is decided, where the specification leaves a choice:
///
/// - The text starts and ends with a selector token: leading or
///   trailing whitespace is rejected, though browsers trim it, so one
///   value has one spelling, and so is a comment that starts or ends
///   the text (simpler than trimming comments: the first and last
///   bytes are checked). Whitespace inside follows CSS: only the
///   descendant combinator needs it, and it is optional around `>`,
///   `+`, `~`, `||`, and `,`, and inside `[]` and `()`. Comments
///   (`/* … */`) count as nothing: they sit between the parts of a
///   compound (`a/**/.b`) and neither join nor separate tokens, so
///   `a/**/b` is two names with no combinator and is rejected. A
///   backslash at the end of the text is rejected, though CSS Syntax
///   recovers it as U+FFFD.
/// - A pseudo-element (`::before`, and the one-colon `:before`,
///   `:after`, `:first-line`, `:first-letter`) ends its complex
///   selector: only a comma or the end follows it. It is not valid
///   inside `:not()`, `:is()`, `:where()`, `:has()`, `:host()`,
///   `:host-context()`, `::slotted()`, or an `of` list, and `:has()` is
///   not valid inside `:has()`. These are the syntactic rules; what
///   stays unchecked is the rest of the specifications' semantic
///   restrictions (which pseudo-classes may follow which pseudo-element,
///   what a given pseudo-element may be combined with) and every name.
/// - A leading combinator (`> a`) is a relative selector, which only
///   `:has()` takes; at the top level it is rejected.
/// - Pseudo-class and pseudo-element NAMES are not checked against a
///   list: any identifier is accepted, so a selector naming a feature a
///   later specification adds still validates, and a vendor name
///   (`::-webkit-scrollbar`) does too. The syntax is checked, not the
///   vocabulary. The functional forms the specifications define have
///   their argument grammar checked (`:not() :is() :where() :has()
///   :nth-*() :lang() :dir() :state() :host() :host-context()
///   ::slotted() ::part()`), and a name of that set written without its
///   parentheses is rejected. Any other functional form holds a
///   balanced, non-empty run of tokens.
/// - `:is()` and `:where()` accept an empty list and empty entries
///   (`:is(a,,b)`), as the forgiving list allows; a non-empty entry must
///   still be a valid complex selector, where a browser would drop it.
///   `:not()`, `:has()`, and the `of` list of `:nth-child()` are not
///   forgiving.
/// - A name holding an escape (`:n\6ft(a)`) is not matched against the
///   functional set; it is an unknown name.
pub(crate) fn selector(text: &str) -> Check {
    let bytes = text.as_bytes();
    let (Some(&first), Some(&last)) = (bytes.first(), bytes.last()) else {
        return Err("a selector is not empty".to_owned());
    };
    if css_space(first) || css_space(last) {
        return Err("a selector has no leading or trailing whitespace".to_owned());
    }
    if bytes.starts_with(b"/*") || bytes.ends_with(b"*/") {
        return Err("a selector has no leading or trailing comment".to_owned());
    }
    let mut parser = SelectorParser {
        text,
        bytes,
        index: 0,
        depth: 0,
        real: false,
        in_has: false,
    };
    parser.list(Items::Complex)?;
    if parser.index < bytes.len() {
        return Err(format!(
            "expected the end of the selector, found {}",
            parser.found()
        ));
    }
    Ok(())
}

/// What a comma list holds.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Items {
    /// Complex selectors, none empty.
    Complex,
    /// Complex selectors, each with an optional leading combinator.
    Relative,
    /// Complex selectors, any of them empty.
    Forgiving,
}

struct SelectorParser<'a> {
    text: &'a str,
    bytes: &'a [u8],
    index: usize,
    depth: usize,
    /// Inside an argument that takes no pseudo-element.
    real: bool,
    /// Inside the argument of `:has()`.
    in_has: bool,
}

fn is_name_start(b: u8) -> bool {
    b.is_ascii_alphabetic() || b == b'_' || b >= 0x80
}

fn is_name(b: u8) -> bool {
    is_name_start(b) || b.is_ascii_digit() || b == b'-'
}

impl SelectorParser<'_> {
    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.index).copied()
    }

    fn peek_at(&self, ahead: usize) -> Option<u8> {
        self.bytes.get(self.index + ahead).copied()
    }

    fn found(&self) -> String {
        at(self.text, self.index)
    }

    fn eat(&mut self, byte: u8) -> bool {
        let found = self.peek() == Some(byte);
        if found {
            self.index += 1;
        }
        found
    }

    /// Step over one character, however many bytes it takes.
    fn skip_char(&mut self) {
        if let Some(found) = self
            .text
            .get(self.index..)
            .and_then(|rest| rest.chars().next())
        {
            self.index += found.len_utf8();
        }
    }

    fn digits(&mut self) -> usize {
        let count = digits(self.text, self.index);
        self.index += count;
        count
    }

    /// Skip whitespace and comments; whether any whitespace was seen.
    /// A comment is transparent: it joins no tokens and separates none.
    fn space(&mut self) -> Result<bool, String> {
        let mut seen = false;
        loop {
            match self.peek() {
                Some(b) if css_space(b) => {
                    seen = true;
                    self.index += 1;
                }
                Some(b'/') if self.peek_at(1) == Some(b'*') => self.comment()?,
                _ => return Ok(seen),
            }
        }
    }

    fn comment(&mut self) -> Result<(), String> {
        let open = self.index;
        match self.text[open + 2..].find("*/") {
            Some(close) => {
                self.index = open + 2 + close + 2;
                Ok(())
            }
            None => Err(format!("the comment opened at byte {open} is never closed")),
        }
    }

    /// A `\` that escapes something: not at the end, not before a line
    /// break.
    fn valid_escape(&self, at: usize) -> bool {
        self.bytes.get(at) == Some(&b'\\')
            && self
                .bytes
                .get(at + 1)
                .is_some_and(|next| !matches!(next, b'\n' | b'\r' | 0x0c))
    }

    /// An escape at the cursor, which `valid_escape` accepted: one to
    /// six hex digits and one whitespace after them, or one character.
    fn escape(&mut self) {
        self.index += 1;
        if self.peek().is_some_and(|b| b.is_ascii_hexdigit()) {
            let mut count = 0;
            while count < 6 && self.peek().is_some_and(|b| b.is_ascii_hexdigit()) {
                self.index += 1;
                count += 1;
            }
            match self.peek() {
                Some(b'\r') => {
                    self.index += 1;
                    self.eat(b'\n');
                }
                Some(b' ' | b'\t' | b'\n' | 0x0c) => self.index += 1,
                _ => {}
            }
        } else {
            self.skip_char();
        }
    }

    fn ident_starts(&self, at: usize) -> bool {
        match self.bytes.get(at) {
            Some(b'-') => match self.bytes.get(at + 1) {
                Some(b'-') => true,
                Some(&next) if is_name_start(next) => true,
                _ => self.valid_escape(at + 1),
            },
            Some(&b) if is_name_start(b) => true,
            _ => self.valid_escape(at),
        }
    }

    /// An identifier at the cursor, if there is one.
    fn ident(&mut self) -> bool {
        if !self.ident_starts(self.index) {
            return false;
        }
        loop {
            match self.peek() {
                Some(b) if is_name(b) => self.index += 1,
                Some(b'\\') if self.valid_escape(self.index) => self.escape(),
                _ => return true,
            }
        }
    }

    /// A quoted string at the cursor, which holds its quote.
    fn string(&mut self) -> Check {
        let open = self.index;
        let quote = self.bytes[open];
        self.index += 1;
        loop {
            match self.peek() {
                None => return Err(format!("the string opened at byte {open} is never closed")),
                Some(b'\n' | b'\r' | 0x0c) => {
                    return Err(format!(
                        "a string holds no unescaped line break, found one at byte {}",
                        self.index
                    ));
                }
                Some(b'\\') => {
                    let backslash = self.index;
                    self.index += 1;
                    match self.peek() {
                        None => {
                            return Err(format!("the \\ at byte {backslash} escapes nothing"));
                        }
                        Some(b'\r') => {
                            self.index += 1;
                            self.eat(b'\n');
                        }
                        Some(_) => self.skip_char(),
                    }
                }
                Some(found) if found == quote => {
                    self.index += 1;
                    return Ok(());
                }
                Some(_) => self.index += 1,
            }
        }
    }

    /// Comma-separated complex selectors from the cursor; stops before
    /// whatever follows the last one.
    fn list(&mut self, items: Items) -> Check {
        loop {
            self.space()?;
            let empty = matches!(self.peek(), None | Some(b')' | b','));
            if !(items == Items::Forgiving && empty) {
                self.complex(items == Items::Relative)?;
            }
            self.space()?;
            if !self.eat(b',') {
                return Ok(());
            }
        }
    }

    fn combinator(&mut self) -> bool {
        match self.peek() {
            Some(b'>' | b'+' | b'~') => {
                self.index += 1;
                true
            }
            Some(b'|') if self.peek_at(1) == Some(b'|') => {
                self.index += 2;
                true
            }
            _ => false,
        }
    }

    fn complex(&mut self, relative: bool) -> Check {
        if relative && self.combinator() {
            self.space()?;
        }
        let mut ended = self.compound()?;
        loop {
            let spaced = self.space()?;
            if matches!(self.peek(), None | Some(b',' | b')')) {
                return Ok(());
            } else if ended {
                return Err(format!(
                    "a pseudo-element ends its selector, so only a comma or the end follows it, found {}",
                    self.found()
                ));
            } else if self.combinator() {
                self.space()?;
                ended = self.compound()?;
            } else if spaced {
                ended = self.compound()?;
            } else {
                return Err(format!(
                    "expected a combinator, a comma, or the end of the selector, found {}",
                    self.found()
                ));
            }
        }
    }

    /// One compound selector: an optional type selector, then simple
    /// selectors, then any number of pseudo-elements each followed only
    /// by pseudo-classes. Not empty. Comments between its parts are
    /// skipped; whitespace ends it. Whether it holds a pseudo-element,
    /// which ends the complex selector.
    fn compound(&mut self) -> Result<bool, String> {
        let start = self.index;
        let mut element = false;
        self.type_selector()?;
        loop {
            match self.peek() {
                Some(b'/') if self.peek_at(1) == Some(b'*') => self.comment()?,
                Some(b'#' | b'.' | b'[' | b'&') if element => {
                    return Err(format!(
                        "only pseudo-classes and pseudo-elements follow a pseudo-element, found {}",
                        self.found()
                    ));
                }
                Some(b'#') => {
                    self.index += 1;
                    if !self.ident() {
                        return Err(format!(
                            "expected an id name after #, found {}",
                            self.found()
                        ));
                    }
                }
                Some(b'.') => {
                    self.index += 1;
                    if !self.ident() {
                        return Err(format!(
                            "expected a class name after ., found {}",
                            self.found()
                        ));
                    }
                }
                Some(b'[') => self.attribute()?,
                Some(b'&') => self.index += 1,
                Some(b':') => element |= self.pseudo()?,
                _ => break,
            }
        }
        if self.index == start {
            return Err(format!(
                "expected a selector (a type, *, #id, .class, [attribute], :pseudo-class, ::pseudo-element, or &), found {}",
                self.found()
            ));
        }
        Ok(element)
    }

    /// `name`, `*`, `ns|name`, `*|name`, `|name`, `ns|*`, `*|*`, `|*`,
    /// or nothing. A `||` is the column combinator, not a prefix.
    fn type_selector(&mut self) -> Check {
        let _ = self.eat(b'*') || self.ident();
        if self.peek() == Some(b'|') && self.peek_at(1) != Some(b'|') {
            self.index += 1;
            if !(self.eat(b'*') || self.ident()) {
                return Err(format!(
                    "expected a name or * after the namespace separator |, found {}",
                    self.found()
                ));
            }
        }
        Ok(())
    }

    /// `[name]`, or `[name OP value FLAG?]`, the name optionally behind
    /// a namespace prefix.
    fn attribute(&mut self) -> Check {
        self.index += 1;
        self.space()?;
        let star = self.eat(b'*');
        let named = !star && self.ident();
        if self.peek() == Some(b'|') && !matches!(self.peek_at(1), Some(b'=' | b'|')) {
            self.index += 1;
            if !self.ident() {
                return Err(format!(
                    "expected an attribute name after the namespace separator |, found {}",
                    self.found()
                ));
            }
        } else if !named {
            return Err(format!(
                "expected an attribute name (optionally ns|name), found {}",
                self.found()
            ));
        }
        self.space()?;
        match self.peek() {
            Some(b']') => {
                self.index += 1;
                return Ok(());
            }
            Some(b'=') => self.index += 1,
            Some(b'~' | b'|' | b'^' | b'$' | b'*') if self.peek_at(1) == Some(b'=') => {
                self.index += 2;
            }
            _ => {
                return Err(format!(
                    "expected ] or one of = ~= |= ^= $= *=, found {}",
                    self.found()
                ));
            }
        }
        self.space()?;
        if matches!(self.peek(), Some(b'"' | b'\'')) {
            self.string()?;
        } else if !self.ident() {
            return Err(format!(
                "expected a quoted string or a name as the attribute value, found {}",
                self.found()
            ));
        }
        self.space()?;
        let flag_at = self.index;
        if self.ident() {
            let flag = &self.text[flag_at..self.index];
            if !(flag.eq_ignore_ascii_case("i") || flag.eq_ignore_ascii_case("s")) {
                return Err(format!(
                    "expected the case flag i or s, or ], found {flag:?} at byte {flag_at}"
                ));
            }
            self.space()?;
        }
        if self.eat(b']') {
            Ok(())
        } else {
            Err(format!("expected ], found {}", self.found()))
        }
    }

    /// `:name`, `:name(…)`, `::name`, `::name(…)` at the cursor;
    /// whether it was a pseudo-element.
    fn pseudo(&mut self) -> Result<bool, String> {
        let colon = self.index;
        self.index += 1;
        let element = self.eat(b':');
        let (kind, mark) = if element {
            ("pseudo-element", "::")
        } else {
            ("pseudo-class", ":")
        };
        let name_at = self.index;
        if !self.ident() {
            return Err(format!(
                "expected a {kind} name after {mark}, found {}",
                self.found()
            ));
        }
        let name = self.text[name_at..self.index].to_ascii_lowercase();
        // The one-colon spellings of the first pseudo-elements.
        let element = element
            || matches!(
                name.as_str(),
                "before" | "after" | "first-line" | "first-letter"
            );
        if element && self.real {
            return Err(format!(
                "a pseudo-element is not valid inside :not(), :is(), :where(), :has(), :host(), ::slotted(), or the of list of :nth-child(), found {mark}{name} at byte {colon}"
            ));
        }
        if self.eat(b'(') {
            self.arguments(element, &name, self.index - 1)?;
        } else if takes_argument(element, &name) {
            return Err(format!(
                "{mark}{name} takes an argument, written {mark}{name}(…), at byte {colon}"
            ));
        }
        Ok(element)
    }

    /// The argument of a functional pseudo, after its `(` at `open`,
    /// through its `)`.
    fn arguments(&mut self, element: bool, name: &str, open: usize) -> Check {
        self.depth += 1;
        if self.depth > SELECTOR_MAX_DEPTH {
            return Err(format!(
                "functional pseudos nest more than {SELECTOR_MAX_DEPTH} deep, at byte {open}"
            ));
        }
        let result = self.argument_grammar(element, name, open);
        self.depth -= 1;
        result
    }

    fn argument_grammar(&mut self, element: bool, name: &str, open: usize) -> Check {
        let (real, in_has) = (self.real, self.in_has);
        if matches!(
            (element, name),
            (
                false,
                "not" | "is" | "where" | "has" | "host" | "host-context"
            ) | (true, "slotted")
        ) {
            self.real = true;
        }
        if (element, name) == (false, "has") {
            if in_has {
                return Err(format!(":has() is not valid inside :has(), at byte {open}"));
            }
            self.in_has = true;
        }
        let result = self.argument_grammar_inner(element, name, open);
        (self.real, self.in_has) = (real, in_has);
        result
    }

    fn argument_grammar_inner(&mut self, element: bool, name: &str, open: usize) -> Check {
        match (element, name) {
            (false, "not") => self.list(Items::Complex)?,
            (false, "is" | "where") => self.list(Items::Forgiving)?,
            (false, "has") => self.list(Items::Relative)?,
            (false, "nth-child" | "nth-last-child") => {
                self.an_plus_b()?;
                self.of_clause()?;
            }
            (false, "nth-of-type" | "nth-last-of-type" | "nth-col" | "nth-last-col") => {
                self.an_plus_b()?;
            }
            (false, "lang") => loop {
                self.space()?;
                if matches!(self.peek(), Some(b'"' | b'\'')) {
                    self.string()?;
                } else if !self.ident() {
                    return Err(format!(
                        "expected a language range (a name or a string), found {}",
                        self.found()
                    ));
                }
                self.space()?;
                if !self.eat(b',') {
                    break;
                }
            },
            (false, "dir" | "state") => {
                self.space()?;
                if !self.ident() {
                    return Err(format!("expected a name, found {}", self.found()));
                }
            }
            (false, "host" | "host-context") | (true, "slotted") => {
                self.space()?;
                self.compound()?;
            }
            (true, "part") => {
                self.space()?;
                if !self.ident() {
                    return Err(format!("expected a part name, found {}", self.found()));
                }
                loop {
                    self.space()?;
                    if !self.ident() {
                        break;
                    }
                }
            }
            _ => return self.any_value(open),
        }
        self.space()?;
        if self.eat(b')') {
            Ok(())
        } else {
            Err(format!(
                "expected ) to close the ( at byte {open}, found {}",
                self.found()
            ))
        }
    }

    /// The micro-syntax `An+B`: `odd`, `even`, an integer, or `An`,
    /// `-n`, `+n`, `n` with an optional signed `B`, whitespace allowed
    /// around the sign of `B` and nowhere else.
    fn an_plus_b(&mut self) -> Check {
        self.space()?;
        for word in ["odd", "even"] {
            let end = self.index + word.len();
            if self
                .text
                .get(self.index..end)
                .is_some_and(|found| found.eq_ignore_ascii_case(word))
                && !self
                    .bytes
                    .get(end)
                    .is_some_and(|b| is_name(*b) || *b == b'\\')
            {
                self.index = end;
                return Ok(());
            }
        }
        let expected = |parser: &Self| {
            format!(
                "expected an An+B value (odd, even, an integer, or a form such as 2n+1, -n+3, n), found {}",
                parser.found()
            )
        };
        if matches!(self.peek(), Some(b'+' | b'-')) {
            self.index += 1;
        }
        let digits = self.digits();
        if !matches!(self.peek(), Some(b'n' | b'N')) {
            return if digits == 0 {
                Err(expected(self))
            } else {
                Ok(())
            };
        }
        self.index += 1;
        let after_n = self.index;
        self.space()?;
        if matches!(self.peek(), Some(b'+' | b'-')) {
            self.index += 1;
            self.space()?;
            if self.digits() == 0 {
                return Err(format!(
                    "expected the digits of B after the sign, found {}",
                    self.found()
                ));
            }
        } else {
            self.index = after_n;
        }
        Ok(())
    }

    /// The optional `of S` after the `An+B` of `:nth-child()`.
    fn of_clause(&mut self) -> Check {
        let before = self.index;
        self.space()?;
        let spaced = self.index > before;
        let word_at = self.index;
        if spaced && self.ident() {
            let word = &self.text[word_at..self.index];
            if !word.eq_ignore_ascii_case("of") {
                return Err(format!(
                    "expected of or ), found {word:?} at byte {word_at}"
                ));
            }
            let real = self.real;
            self.real = true;
            let result = self.list(Items::Complex);
            self.real = real;
            result?;
        }
        Ok(())
    }

    /// An unknown functional pseudo's argument, after its `(` at
    /// `open`: one or more tokens, brackets balanced and nested, strings
    /// closed, no `;` or `!` outside a bracket. Through the `)`.
    fn any_value(&mut self, open: usize) -> Check {
        let mut closers: Vec<u8> = Vec::new();
        let mut content = false;
        loop {
            match self.peek() {
                None => return Err(format!("the ( at byte {open} is never closed")),
                Some(b'"' | b'\'') => {
                    self.string()?;
                    content = true;
                }
                Some(b'\\') => {
                    if !self.valid_escape(self.index) {
                        return Err(format!("a \\ at byte {} escapes nothing", self.index));
                    }
                    self.escape();
                    content = true;
                }
                Some(b'/') if self.peek_at(1) == Some(b'*') => self.comment()?,
                Some(opener @ (b'(' | b'[' | b'{')) => {
                    closers.push(match opener {
                        b'(' => b')',
                        b'[' => b']',
                        _ => b'}',
                    });
                    self.index += 1;
                    content = true;
                }
                Some(closer @ (b')' | b']' | b'}')) => match closers.pop() {
                    Some(expected) if expected == closer => self.index += 1,
                    Some(expected) => {
                        return Err(format!(
                            "expected {} before {}",
                            expected as char,
                            self.found()
                        ));
                    }
                    None if closer == b')' => {
                        if !content {
                            return Err(format!("the argument of the ( at byte {open} is empty"));
                        }
                        self.index += 1;
                        return Ok(());
                    }
                    None => {
                        return Err(format!("{} closes nothing", self.found()));
                    }
                },
                Some(b';' | b'!') if closers.is_empty() => {
                    return Err(format!(
                        "{} is not allowed in a pseudo's argument",
                        self.found()
                    ));
                }
                Some(b) => {
                    content |= !css_space(b);
                    self.index += 1;
                }
            }
        }
    }
}

/// The pseudo-classes and pseudo-elements the specifications define
/// only with an argument.
fn takes_argument(element: bool, name: &str) -> bool {
    if element {
        matches!(name, "slotted" | "part")
    } else {
        matches!(
            name,
            "not"
                | "is"
                | "where"
                | "has"
                | "nth-child"
                | "nth-last-child"
                | "nth-of-type"
                | "nth-last-of-type"
                | "nth-col"
                | "nth-last-col"
                | "lang"
                | "dir"
                | "state"
                | "host-context"
        )
    }
}
