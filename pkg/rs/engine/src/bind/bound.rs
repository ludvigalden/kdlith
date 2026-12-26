//! Exact comparison of the spellings of two numbers. Numbers stay their
//! source spelling, so the comparison reads the digits rather than
//! routing through a binary float.

use std::cmp::Ordering;

use crate::types::Range;

/// The exact value of a spelling: `0.DIGITS` times ten to the `point`,
/// whose digits neither begin nor end with a zero. Zero has none.
struct Exact {
    negative: bool,
    digits: String,
    point: i64,
}

/// The longest number in base 2, 8 or 16 whose digits are worked out, which
/// takes time as the square of its length: a longer one is greater than
/// every other.
const LONGEST: usize = 1 << 14;

impl Range {
    /// Whether a number's spelling lies in the range. One with no finite
    /// value lies in every range.
    pub(crate) fn holds(&self, text: &str) -> bool {
        let is = |end: &Option<String>, broken: &[Ordering]| {
            let end = end.as_deref().and_then(|end| compare(text, end));
            end.is_none_or(|order| !broken.contains(&order))
        };
        is(&self.min, &[Ordering::Less])
            && is(&self.max, &[Ordering::Greater])
            && is(&self.above, &[Ordering::Less, Ordering::Equal])
            && is(&self.below, &[Ordering::Greater, Ordering::Equal])
    }
}

/// How the numbers two spellings stand for compare; `None` where one has
/// no finite value (`#inf`, `#-inf`, `#nan`) or is not a number.
pub(crate) fn compare(left: &str, right: &str) -> Option<Ordering> {
    let (left, right) = (exact(left)?, exact(right)?);
    let sign = |of: &Exact| match (of.digits.is_empty(), of.negative) {
        (true, _) => 0,
        (_, true) => -1,
        _ => 1,
    };
    let signs = sign(&left).cmp(&sign(&right));
    if signs.is_ne() || left.digits.is_empty() {
        return Some(signs);
    }
    let size = left.point.cmp(&right.point);
    let size = size.then_with(|| left.digits.cmp(&right.digits));
    Some(if left.negative { size.reverse() } else { size })
}

/// One spelling for every number of a value: `None` where the spelling has
/// no finite value, or one too long to work out.
pub(crate) fn one_spelling(text: &str) -> Option<String> {
    let of = exact(text).filter(|of| of.point != i64::MAX)?;
    let sign = if of.negative && !of.digits.is_empty() {
        "-"
    } else {
        ""
    };
    let point = if of.digits.is_empty() { 0 } else { of.point };
    Some(format!("{sign}{}e{point}", of.digits))
}

fn exact(text: &str) -> Option<Exact> {
    let (negative, unsigned) = match text.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, text.strip_prefix('+').unwrap_or(text)),
    };
    let radix = [("0x", 16), ("0o", 8), ("0b", 2)]
        .into_iter()
        .find_map(|(prefix, radix)| unsigned.strip_prefix(prefix).map(|rest| (rest, radix)));
    let (digits, point) = match radix {
        Some((digits, radix)) => based(digits, radix)?,
        None => decimal(unsigned)?,
    };
    let zeros = digits.len() - digits.trim_start_matches('0').len();
    Some(Exact {
        negative,
        digits: digits[zeros..].trim_end_matches('0').to_owned(),
        point: point.saturating_sub(i64::try_from(zeros).ok()?),
    })
}

/// The decimal digits of a whole number in another base, and how many
/// there are.
fn based(digits: &str, radix: u32) -> Option<(String, i64)> {
    let digits: String = digits.chars().filter(|c| *c != '_').collect();
    if digits.is_empty() || !digits.chars().all(|c| c.is_digit(radix)) {
        return None;
    }
    match digits.trim_start_matches('0') {
        "" => Some((String::new(), 0)),
        digits if digits.len() > LONGEST => Some(("1".to_owned(), i64::MAX)),
        digits => {
            let value = in_decimal(digits, radix);
            let width = i64::try_from(value.len()).ok()?;
            Some((value, width))
        }
    }
}

/// A whole number's digits in base ten.
fn in_decimal(digits: &str, radix: u32) -> String {
    const LIMB: u64 = 1_000_000_000;
    // Nine digits a limb, the lowest first.
    let mut limbs: Vec<u64> = Vec::new();
    for digit in digits.chars().filter_map(|c| c.to_digit(radix)) {
        let mut carry = u64::from(digit);
        for limb in &mut limbs {
            let more = *limb * u64::from(radix) + carry;
            *limb = more % LIMB;
            carry = more / LIMB;
        }
        if carry > 0 {
            limbs.push(carry);
        }
    }
    let mut limbs = limbs.iter().rev();
    let first = limbs.next().map(u64::to_string).unwrap_or_default();
    limbs.fold(first, |text, limb| format!("{text}{limb:09}"))
}

/// The digits of a decimal spelling, and where its point stands in them.
fn decimal(text: &str) -> Option<(String, i64)> {
    let text: String = text.chars().filter(|c| *c != '_').collect();
    let (mantissa, exponent) = match text.find(['e', 'E']) {
        Some(at) => (&text[..at], exponent(&text[at + 1..])?),
        None => (text.as_str(), 0),
    };
    let (whole, fraction) = mantissa.split_once('.').unwrap_or((mantissa, ""));
    let digits = |part: &str| part.bytes().all(|b| b.is_ascii_digit());
    if whole.is_empty() || !digits(whole) || !digits(fraction) {
        return None;
    }
    let point = i64::try_from(whole.len()).ok()? + exponent;
    Some((format!("{whole}{fraction}"), point))
}

/// A signed decimal exponent, clamped far beyond any a bound is written
/// with.
fn exponent(text: &str) -> Option<i64> {
    const CLAMP: i64 = 1 << 40;
    let (negative, digits) = match text.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, text.strip_prefix('+').unwrap_or(text)),
    };
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let value = digits.parse::<i64>().unwrap_or(CLAMP).min(CLAMP);
    Some(if negative { -value } else { value })
}

/// A double with every digit it has: the shorter spelling that reads as it
/// may stand on the other side of a number near it.
fn exactly(near: f64) -> String {
    format!("{near:.1100}")
}

/// The double next to a finite one, above it or below.
fn beside(near: f64, above: bool) -> f64 {
    if near == 0.0 {
        let least = f64::from_bits(1);
        return if above { least } else { -least };
    }
    let further = (near > 0.0) == above;
    f64::from_bits(if further {
        near.to_bits() + 1
    } else {
        near.to_bits() - 1
    })
}

/// The number as JSON writes one: exactly where it is whole and fits, or
/// the nearest there is that is no less, or with `down` no greater, so that
/// a range told with it holds every number the range does.
pub(crate) fn plain(text: &str, down: bool) -> Option<serde_json::Value> {
    let Exact {
        negative,
        digits,
        point,
    } = exact(text)?;
    let sign = if negative && !digits.is_empty() {
        "-"
    } else {
        ""
    };
    let missing = usize::try_from(point).ok();
    let missing = missing.and_then(|point| point.checked_sub(digits.len()));
    if let Some(zeros) = missing.filter(|zeros| *zeros < 20) {
        let whole = format!(
            "{sign}{digits:0<width$}",
            width = (digits.len() + zeros).max(1)
        );
        // One past what an integer holds is read as a double, and rounded.
        if let Ok(whole) = serde_json::from_str::<serde_json::Value>(&whole)
            && !whole.is_f64()
        {
            return Some(whole);
        }
    }
    let near: f64 = format!("{sign}0.{digits}e{point}").parse().ok()?;
    // Where a double's shortest spelling is the number itself, as of 0.1,
    // it is written as it is: rounding keeps the order, so a reader of
    // doubles takes every number of the range.
    if compare(&format!("{near}"), text) == Some(Ordering::Equal) {
        return serde_json::Number::from_f64(near).map(serde_json::Value::Number);
    }
    // A reader takes the spelling for the double it is nearest to, or for
    // the number it spells: neither may stand within the range.
    let within = |held: &str| {
        let order = compare(held, text);
        order
            == Some(if down {
                Ordering::Greater
            } else {
                Ordering::Less
            })
    };
    let near = match within(&exactly(near)) || within(&near.to_string()) {
        true => beside(near, !down),
        false => near,
    };
    serde_json::Number::from_f64(near).map(serde_json::Value::Number)
}

/// The spelling a JSON number has for the same value, with every digit it
/// was written with; `None` for one with no finite value, and for one in
/// base 2, 8 or 16 of more than [`LONGEST`] digits.
pub(crate) fn json(text: &str) -> Option<String> {
    let (sign, unsigned) = match text.strip_prefix('-') {
        Some(rest) => ("-", rest),
        None => ("", text.strip_prefix('+').unwrap_or(text)),
    };
    let unsigned: String = unsigned.chars().filter(|c| *c != '_').collect();
    let based = [("0x", 16), ("0o", 8), ("0b", 2)]
        .into_iter()
        .find_map(|(prefix, radix)| unsigned.strip_prefix(prefix).map(|rest| (rest, radix)));
    if let Some((digits, radix)) = based {
        let valid = !digits.is_empty() && digits.chars().all(|c| c.is_digit(radix));
        let digits = digits.trim_start_matches('0');
        // Past this, the decimal digits are not worked out: see [`LONGEST`].
        let whole = (valid && digits.len() <= LONGEST).then(|| in_decimal(digits, radix))?;
        let whole = if whole.is_empty() { "0" } else { &whole };
        return Some(format!("{sign}{whole}"));
    }
    decimal(&unsigned)?;
    let end = unsigned.find(['.', 'e', 'E']).unwrap_or(unsigned.len());
    let (whole, rest) = unsigned.split_at(end);
    let whole = whole.trim_start_matches('0');
    let whole = if whole.is_empty() { "0" } else { whole };
    Some(format!("{sign}{whole}{rest}"))
}
