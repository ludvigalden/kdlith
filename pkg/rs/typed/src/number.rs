//! Number spellings as the parser keeps them: their lexical class and
//! their integer values in any KDL radix, and a value's short rendering
//! for a mismatch.

use kdlith_model::Value;

/// The lexical class of a number spelling.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Class {
    Integer,
    Fraction,
    /// `#inf`, `#-inf`, or `#nan`.
    Special,
}

/// The lexical class of a number spelling as the parser keeps it.
pub fn class(text: &str) -> Class {
    if text.starts_with('#') {
        return Class::Special;
    }
    let digits = text.trim_start_matches(['+', '-']);
    let radix = ["0x", "0o", "0b"].iter().any(|p| digits.starts_with(p));
    if !radix && digits.contains(['.', 'e', 'E']) {
        Class::Fraction
    } else {
        Class::Integer
    }
}

/// A short rendering of a value for diagnostics.
pub fn found(value: &Value) -> String {
    match value {
        Value::Null => "#null".to_owned(),
        Value::Bool(flag) => format!("#{flag}"),
        Value::Number(text) => format!("number {text}"),
        Value::String(text) => format!("string {text:?}"),
        Value::List(_) => "a list".to_owned(),
        Value::Map(_) => "a node with fields".to_owned(),
        Value::Reference(reference) => format!("reference {:?}", reference.written),
        Value::Asset(asset) => format!("asset {:?}", asset.location),
        Value::Raw(raw) => format!("raw KDL ({} bytes)", raw.text.len()),
        _ => "an unsupported value".to_owned(),
    }
}

/// A non-negative integer spelled in any KDL radix, with separators.
pub fn parse_u64(text: &str) -> Option<u64> {
    let text = text.strip_prefix('+').unwrap_or(text);
    let (digits, radix) = radix_digits(text)?;
    u64::from_str_radix(&digits, radix).ok()
}

/// A signed integer spelled in any KDL radix, with separators.
pub fn parse_i64(text: &str) -> Option<i64> {
    let (negative, unsigned) = match text.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, text.strip_prefix('+').unwrap_or(text)),
    };
    let (digits, radix) = radix_digits(unsigned)?;
    // The sign joins the digits before parsing, so `i64::MIN` parses.
    let signed = if negative {
        format!("-{digits}")
    } else {
        digits
    };
    i64::from_str_radix(&signed, radix).ok()
}

/// An unsigned spelling's digits without radix prefix or separators, and
/// its radix; `None` when a digit does not belong to the radix.
fn radix_digits(text: &str) -> Option<(String, u32)> {
    let (digits, radix) = if let Some(rest) = text.strip_prefix("0x") {
        (rest, 16)
    } else if let Some(rest) = text.strip_prefix("0o") {
        (rest, 8)
    } else if let Some(rest) = text.strip_prefix("0b") {
        (rest, 2)
    } else {
        (text, 10)
    };
    let cleaned: String = digits.chars().filter(|ch| *ch != '_').collect();
    if cleaned.is_empty() || !cleaned.chars().all(|ch| ch.is_digit(radix)) {
        return None;
    }
    Some((cleaned, radix))
}
