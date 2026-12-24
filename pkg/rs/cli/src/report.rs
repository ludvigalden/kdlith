//! Diagnostics on stderr: one `<severity>[CODE]: message` line per
//! record with its location, and the exit stratum the records decide;
//! `--diagnostics json` also mirrors each to stdout as a JSON line.

use std::collections::BTreeMap;
use std::fmt;
use std::io::Write as _;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, PoisonError};

use kdlith_diagnostic::{DiagnosticRecord, ExitStatus, Severity};
use kdlith_model::Unjudged;

/// `println!`, save that a reader that closed standard output ends no
/// command: what it asked for it has.
macro_rules! say {
    () => { $crate::report::say_line(format_args!("")) };
    ($($said:tt)+) => { $crate::report::say_line(format_args!($($said)+)) };
}
pub(crate) use say;

/// Write one line to standard output for [`say!`].
pub(crate) fn say_line(line: std::fmt::Arguments<'_>) {
    if let Err(error) = writeln!(std::io::stdout(), "{line}")
        && error.kind() != std::io::ErrorKind::BrokenPipe
    {
        panic!("failed printing to stdout: {error}");
    }
}

/// `tell!`, save that a standard error that cannot be written to ends
/// no command: it keeps its exit code.
macro_rules! tell {
    ($($said:tt)+) => { $crate::report::tell_line(format_args!($($said)+)) };
}
pub(crate) use tell;

/// Write one line to standard error for [`tell!`].
pub(crate) fn tell_line(line: std::fmt::Arguments<'_>) {
    tell_text(&format!("{line}\n"));
}

/// Write `text` to standard error, waiting where a non-blocking one is
/// full; on any other failure the rest of it is dropped.
pub(crate) fn tell_text(text: &str) {
    let mut left = text.as_bytes();
    let mut stderr = std::io::stderr().lock();
    while !left.is_empty() {
        match stderr.write(left) {
            Ok(0) => return,
            Ok(written) => left = &left[written..],
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
            Err(_) => return,
        }
    }
}

/// Whether a warning fails the run, as `--warnings-as-errors` says.
static WARNINGS_AS_ERRORS: AtomicBool = AtomicBool::new(false);

/// Whether every printed diagnostic is also written to stdout as one
/// compact JSON line, as `--diagnostics json` arms on the data verbs.
static DIAGNOSTICS_JSON: AtomicBool = AtomicBool::new(false);

/// How many diagnostics of each kind standard error shows, as
/// `--max-diagnostics` says.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Shown {
    AtMost(u64),
    All,
}

impl Default for Shown {
    fn default() -> Self {
        Self::AtMost(100)
    }
}

impl Shown {
    pub(crate) fn parse(text: &str) -> Result<Self, String> {
        if text == "all" {
            return Ok(Self::All);
        }
        let number = text.bytes().all(|b| b.is_ascii_digit());
        let most = number.then(|| text.parse().ok()).flatten();
        most.map(Self::AtMost)
            .ok_or_else(|| "expected a number, or all".to_owned())
    }

    fn admits(self, before: u64) -> bool {
        match self {
            Self::AtMost(most) => before < most,
            Self::All => true,
        }
    }
}

impl fmt::Display for Shown {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::AtMost(most) => write!(f, "{most}"),
            Self::All => f.write_str("all"),
        }
    }
}

/// What standard error has shown of the running command's diagnostics.
/// Errors are counted apart, so no run of warnings hides one.
struct Tally {
    most: Shown,
    errors: u64,
    others: u64,
    /// Those not shown, by code.
    rest: BTreeMap<String, u64>,
}

static TALLY: Mutex<Tally> = Mutex::new(Tally {
    most: Shown::All,
    errors: 0,
    others: 0,
    rest: BTreeMap::new(),
});

/// Start a command that shows at most `most` diagnostics of each kind.
pub(crate) fn show_at_most(most: Shown) {
    *TALLY.lock().unwrap_or_else(PoisonError::into_inner) = Tally {
        most,
        errors: 0,
        others: 0,
        rest: BTreeMap::new(),
    };
}

/// The codes that are shown whatever the limit: a file that differs, which
/// is what `--check` was asked for, one line each, and that the output of a
/// failed run is to be discarded.
const ALWAYS_SHOWN: [&str; 3] = ["KDLITH-FMT001", "KDLITH-GEN002", "KDLITH-EXP002"];

/// Count `record`, and say whether it is one of those shown.
fn is_shown(record: &DiagnosticRecord) -> bool {
    if ALWAYS_SHOWN.contains(&record.code.as_str()) {
        return true;
    }
    let mut tally = TALLY.lock().unwrap_or_else(PoisonError::into_inner);
    let most = tally.most;
    let before = match record.severity {
        Severity::Warning | Severity::Note => &mut tally.others,
        _ => &mut tally.errors,
    };
    let shown = most.admits(*before);
    *before += 1;
    if !shown {
        *tally.rest.entry(record.code.to_string()).or_default() += 1;
    }
    shown
}

/// Count, on the last line, the diagnostics that were not shown.
pub(crate) fn tell_rest() {
    let mut tally = TALLY.lock().unwrap_or_else(PoisonError::into_inner);
    let mut rest: Vec<(String, u64)> = std::mem::take(&mut tally.rest).into_iter().collect();
    if rest.is_empty() {
        return;
    }
    let count: u64 = rest.iter().map(|(_, count)| count).sum();
    rest.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    let codes: Vec<String> = (rest.iter())
        .map(|(code, count)| format!("{count} {code}"))
        .collect();
    let (what, them) = match count {
        1 => ("diagnostic is", "it"),
        _ => ("diagnostics are", "them"),
    };
    tell!(
        "kdlith: {count} more {what} not shown: {} (--max-diagnostics all shows {them})",
        codes.join(", ")
    );
}

/// Say, at the end, what an error left for the next run of `vet data`. A
/// node is held to its type's constraints and to what its case asks, and its
/// references are followed where they are `linked`, once its values are
/// read; that every declaration is referred to is judged of a reading
/// without an error, where the schema `asks` it; what a node passed over
/// holds, what a refused import names and what follows an error in the
/// syntax are not read.
pub(crate) fn tell_unjudged(
    unjudged: Unjudged,
    records: &[DiagnosticRecord],
    linked: bool,
    asks: bool,
) {
    let errors = || records.iter().filter(|r| r.severity == Severity::Error);
    let any = |codes: &[&str]| errors().any(|r| codes.contains(&r.code.as_str()));
    let mut left = Vec::new();
    let of_nodes = [
        ("the case", unjudged.cased),
        ("the constraints", unjudged.ruled),
        (
            "the references",
            if linked { unjudged.referring } else { 0 },
        ),
        ("the raw text", unjudged.raw),
    ];
    let mut told = String::new();
    let mut held = of_nodes.iter().filter(|(_, count)| *count > 0).peekable();
    while let Some((what, count)) = held.next() {
        if told.is_empty() {
            let nodes = if *count == 1 { "node" } else { "nodes" };
            told = format!("{what} of {count} refused {nodes}");
        } else {
            let and = if held.peek().is_some() { "," } else { " and" };
            told.push_str(&format!("{and} {what} of {count}"));
        }
    }
    if !told.is_empty() {
        left.push(told);
    }
    match unjudged.passed {
        0 => {}
        1 => left.push("what 1 node passed over holds".to_owned()),
        count => left.push(format!("what {count} nodes passed over hold")),
    }
    match unjudged.imports {
        0 => {}
        1 => left.push("what 1 refused import names".to_owned()),
        count => left.push(format!("what {count} refused imports name")),
    }
    if linked && asks && errors().next().is_some() && !any(&["KDLITH-REF007"]) {
        left.push("which declarations nothing refers to".to_owned());
    }
    if any(&["KDLITH-SYN001", "KDLITH-SYN002"]) {
        left.push("what a syntax error keeps from being read".to_owned());
    }
    if !left.is_empty() {
        tell!("kdlith: not checked yet: {}", left.join("; "));
    }
}

/// Say, at the end, that a definition that could not be read has checks to
/// come: each stage judges what the one before found no error in.
pub(crate) fn tell_undeclared(records: &[DiagnosticRecord]) {
    // A file that was not read has no rules to come.
    let mut errors = records.iter().filter(|r| r.severity == Severity::Error);
    let errors = errors.any(|r| r.code != "KDLITH-SRC001");
    if errors && !records.iter().any(|record| record.last_checks) {
        tell!(
            "kdlith: not checked yet: the rest of the schema's rules, which wait until it has \
             none of these errors"
        );
    }
}

/// Set whether a warning fails the run this command decides.
pub(crate) fn fail_on_warnings(on: bool) {
    WARNINGS_AS_ERRORS.store(on, Ordering::Relaxed);
}

/// Whether a warning fails the run this command decides.
pub(crate) fn warnings_fail() -> bool {
    WARNINGS_AS_ERRORS.load(Ordering::Relaxed)
}

/// Arm or disarm the stdout JSON mirror of every printed diagnostic.
pub(crate) fn mirror_diagnostics_as_json(on: bool) {
    DIAGNOSTICS_JSON.store(on, Ordering::Relaxed);
}

/// Print `record` and map it to its exit stratum.
pub(crate) fn report(record: &DiagnosticRecord) -> ExitStatus {
    report_all(std::slice::from_ref(record))
}

/// Print every record in order and map them to one exit stratum.
pub(crate) fn report_all(records: &[DiagnosticRecord]) -> ExitStatus {
    print_notes(records);
    let strict = warnings_fail();
    ExitStatus::from_diagnostics(
        records.iter().map(|r| (r.code.as_str(), r.severity)),
        strict,
    )
}

/// Print records without deciding an exit, as advisory records are: on
/// stderr as many as `--max-diagnostics` admits.
/// An armed mirror writes each record to stdout as one compact JSON
/// line, in print order; write errors there are ignored, as the stderr
/// write's are.
pub(crate) fn print_notes(records: &[DiagnosticRecord]) {
    let mirror = DIAGNOSTICS_JSON.load(Ordering::Relaxed);
    for record in records {
        if is_shown(record) {
            tell!("{}", record.render());
        }
        if mirror {
            let mut out = std::io::stdout().lock();
            let _ = serde_json::to_writer(&mut out, record);
            let _ = out.write_all(b"\n");
        }
    }
}
