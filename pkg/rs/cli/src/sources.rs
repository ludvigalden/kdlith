//! `kdlith sources plan|verify|list|lock`: report the sources a manifest
//! or kdlith.lock declares, one JSON line per source on stdout;
//! diagnostics on stderr. `lock` pins the lock's origins in place.
//! Nothing is fetched.

use crate::report::tell;
use kdlith_diagnostic::{DiagnosticRecord, ExitStatus};
use std::path::PathBuf;

use kdlith_engine::{
    LOCK_FILE, LockReport, ReadOptions, SourcesReport, list_sources, lock_sources, plan_sources,
    verify_sources,
};

use crate::inspect::write_lines;
use crate::report::report_all;
use crate::usage;
use crate::vet::DataOptions;
use crate::{SourcesCommand, SourcesVerbArgs};

type Report = fn(&ReadOptions) -> Result<SourcesReport, Vec<DiagnosticRecord>>;

/// Run a parsed `sources` subcommand. `plan` and `verify` report the
/// origins of a manifest or a lock, so they need `--sources` or a lock
/// (`KDLITH-CLI001`); `lock` needs a lock. The lock is `--lock`, else
/// `kdlith.lock` in the root when one is there.
pub(crate) fn run(command: SourcesCommand) -> ExitStatus {
    let (mut args, report, needs_manifest): (SourcesVerbArgs, Option<Report>, bool) = match command
    {
        SourcesCommand::Plan(args) => (args, Some(plan_sources), true),
        SourcesCommand::Verify(args) => (args, Some(verify_sources), true),
        SourcesCommand::List(args) => (args, Some(list_sources), false),
        SourcesCommand::Lock(args) => (args, None, false),
    };
    if args.locations.lock.is_none() {
        let beside = args
            .locations
            .root()
            .map_or_else(|| PathBuf::from(LOCK_FILE), |root| root.join(LOCK_FILE));
        let found = matches!(
            kdlith_engine::default_host().file_kind(&beside),
            Ok(kdlith_engine::EntryKind::File)
        );
        if found {
            args.locations.lock = Some(beside);
        }
    }
    let has_lock = args.locations.lock.is_some();
    if needs_manifest && args.locations.manifest.is_none() && !has_lock {
        return usage::report_invalid_argument(
            "the sources plan and verify forms need --sources FILE or a kdlith.lock (--lock FILE or one in the root)",
        );
    }
    let options = args
        .locations
        .apply(DataOptions::new(None, Vec::new()))
        .read_options();
    let Some(report) = report else {
        if !has_lock {
            return usage::report_invalid_argument(
                "sources lock needs a kdlith.lock (--lock FILE or one in the root)",
            );
        }
        return lock(&options);
    };
    match report(&options) {
        Ok(SourcesReport { lines, records, .. }) => print(&lines, &records),
        Err(records) => report_all(&records),
    }
}

/// `sources lock`: pin every origin of the lock, then rewrite it in one
/// step when a pin changed. Any error writes nothing.
fn lock(options: &ReadOptions) -> ExitStatus {
    let LockReport {
        report,
        path,
        rewritten,
        ..
    } = match lock_sources(options) {
        Ok(report) => report,
        Err(records) => return report_all(&records),
    };
    if let Some(text) = rewritten
        && let Err(error) = crate::fmt::replace(&path, &text)
    {
        tell!("kdlith: cannot write {}: {error}", path.display());
        return ExitStatus::Failure;
    }
    print(&report.lines, &report.records)
}

/// The report's lines on stdout, then its records on stderr.
fn print(lines: &[serde_json::Value], records: &[DiagnosticRecord]) -> ExitStatus {
    let printed = write_lines(lines);
    let status = report_all(records);
    match printed {
        ExitStatus::Success => status,
        failed => failed,
    }
}
