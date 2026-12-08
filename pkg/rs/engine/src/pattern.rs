//! The regex primitive the schema surface names: the pinned type, and
//! the whole-string matching discipline the engine's pattern
//! constraints compile with.
pub use regex::Regex;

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

/// Whether `line` matches `pattern` in full: the pattern must cover the
/// whole line, never a fragment, exactly as the engine's pattern
/// constraints require. A pattern that fails to compile matches nothing.
pub fn matches_line(pattern: &str, line: &str) -> bool {
    anchored(pattern).is_ok_and(|regex| regex.is_match(line))
}
