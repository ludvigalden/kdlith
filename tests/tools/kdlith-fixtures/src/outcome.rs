//! Running one materialized scenario and judging the run against its
//! declared expectation. Every judgement is a plain comparison made by the
//! harness; the processor's output is evidence, never an interpreter.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::path::Path;
use std::process::{Command, Output, Stdio};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use rustix::fd::OwnedFd;

use crate::fxbin::{
    EMBEDDED_HELPER, ENV_KDLITH, ENV_SCENARIO, ENV_SCRATCH, ENV_SUITE, ENV_VERSION, MEM_FLAG,
    VERSION,
};
use crate::scenario::{
    Expectation, GoldenFile, Goldens, Invocation, PlantKind, ScratchCheck, expand_args,
};
use crate::walk::{self, Expected, RelPath};

/// The content of every planted foreign file.
const PLANTED_FILE: &[u8] = b"kdlith-fixtures planted foreign file\n";

/// The paths a run exports to the processor's environment.
pub(crate) struct RunEnv<'a> {
    pub(crate) kdlith: &'a Path,
    pub(crate) suite: &'a Path,
    pub(crate) scratch: &'a Path,
    pub(crate) bin_dir: &'a Path,
    /// The run root, opened once with `walk::open_root`; every scratch
    /// classification walks below it without following a link.
    pub(crate) root_fd: &'a OwnedFd,
    /// Whether kdlith reads through the in-memory backing
    /// (`--fx-fs mem`): every run goes through the embedded helper.
    pub(crate) mem: bool,
    /// Whether `--fx-kdlith` runs kdlith's WASI build (`--fx-fs wasi`):
    /// an embedded pair then runs the native helper first, renews the
    /// scenario copy, and runs the WASI build last, so the files judged
    /// are the WASI build's alone.
    pub(crate) wasi: bool,
}

/// Run the processor in `cwd` with the invocation's argv and judge it.
/// `source` is the scenario's committed source directory, the baseline
/// the materialized copy is classified against. `Err` carries the full
/// failure report.
pub(crate) fn execute(
    invocation: &Invocation,
    cwd: &Path,
    env: &RunEnv<'_>,
    source: &Path,
) -> Result<(), String> {
    let args = expand_args(&invocation.args, env.suite);
    let stdin = invocation.stdin.as_ref().map(|file| file.bytes.as_slice());
    let suite = env.suite.to_string_lossy();
    let vars: Vec<(String, String)> = invocation
        .env
        .iter()
        .map(|(name, value)| (name.clone(), value.replace("{fx-suite}", &suite)))
        .collect();
    let mut failures = Vec::new();
    let helper_path = env.bin_dir.join(EMBEDDED_HELPER);
    let output = if invocation.embedded.is_empty() && env.mem {
        let mut helper = vec![MEM_FLAG.to_owned(), "--".to_owned()];
        helper.extend(args);
        spawn(&helper_path, &helper, cwd, env, (stdin, &vars))?
    } else if invocation.embedded.is_empty() {
        spawn(env.kdlith, &args, cwd, env, (stdin, &vars))?
    } else {
        // The pair: the same command line, its sources registered as
        // directories through the binary, then as embedded files through
        // the helper. Any difference fails before the expectation is
        // judged against the last of the two runs.
        let mut sourced = args.clone();
        let mut helper = Vec::with_capacity(args.len() + invocation.embedded.len() + 2);
        if env.mem {
            helper.push(MEM_FLAG.to_owned());
        }
        for (name, dir) in &invocation.embedded {
            sourced.push("--source".to_owned());
            sourced.push(format!("{name}={dir}"));
            helper.push(format!("{name}={dir}"));
        }
        helper.push("--".to_owned());
        helper.extend(args);
        let run_dir = || {
            if env.mem {
                let mut mem = vec![MEM_FLAG.to_owned(), "--".to_owned()];
                mem.extend(sourced.clone());
                spawn(&helper_path, &mem, cwd, env, (stdin, &vars))
            } else {
                spawn(env.kdlith, &sourced, cwd, env, (stdin, &vars))
            }
        };
        // Both runs write into the one copy. Under `--fx-fs wasi` the
        // native helper runs first, then the copy is materialized
        // afresh, so the files judged are the WASI build's alone (the
        // streams judged are the embedded run's either way, since a
        // directory run's sources digest names directories, not
        // embedded files).
        let (dir_run, embedded_run) = if env.wasi {
            let embedded_run = spawn(&helper_path, &helper, cwd, env, (stdin, &vars))?;
            rematerialize(cwd, source)?;
            (run_dir()?, embedded_run)
        } else {
            let dir_run = run_dir()?;
            (
                dir_run,
                spawn(&helper_path, &helper, cwd, env, (stdin, &vars))?,
            )
        };
        let names: Vec<&str> = invocation
            .embedded
            .iter()
            .map(|(name, _)| name.as_str())
            .collect();
        failures.extend(equivalence(&dir_run, &embedded_run, &names));
        embedded_run
    };
    failures.extend(judge(&invocation.expectation, &output));
    if let Expectation::Positive { goldens, .. } = &invocation.expectation {
        failures.extend(judge_goldens(goldens, &output, cwd));
    }
    if let Some(check) = &invocation.scratch_check {
        failures.extend(scratch_check(check, cwd, env, source));
    }
    if failures.is_empty() {
        Ok(())
    } else {
        Err(report(&failures, &output))
    }
}

/// Replace the scenario copy at `cwd` with a fresh copy of `source`, so
/// nothing an earlier run wrote is seen by the next.
fn rematerialize(cwd: &Path, source: &Path) -> Result<(), String> {
    let left = crate::cleanrun::remove_tree(cwd);
    if !left.is_empty() {
        return Err(format!(
            "cannot clear {}: {}",
            cwd.display(),
            left.join(", ")
        ));
    }
    std::fs::create_dir(cwd).map_err(|e| format!("cannot create {}: {e}", cwd.display()))?;
    crate::scratch::copy_tree(source, cwd)
}

/// Run `program` over `args` in `cwd` under the run's environment, with
/// `stdin` as its standard input (empty without it) and the scenario's
/// `env` entries set. `KDLITH_WORKSPACE_DIRS` is always cleared first,
/// so a developer's own never reaches a run.
fn spawn(
    program: &Path,
    args: &[String],
    cwd: &Path,
    env: &RunEnv<'_>,
    (stdin, vars): (Option<&[u8]>, &[(String, String)]),
) -> Result<Output, String> {
    let mut path = OsString::from(env.bin_dir.as_os_str());
    if let Some(inherited) = std::env::var_os("PATH") {
        path.push(":");
        path.push(inherited);
    }
    let failed = |e: std::io::Error| format!("cannot run {}: {e}", program.display());
    let mut command = Command::new(program);
    command.env_remove("KDLITH_WORKSPACE_DIRS");
    for (name, value) in vars {
        command.env(name, value);
    }
    let mut child = command
        .args(args)
        .current_dir(cwd)
        .env("PATH", path)
        .env(ENV_SUITE, env.suite)
        .env(ENV_KDLITH, env.kdlith)
        .env(ENV_SCRATCH, env.scratch)
        .env(ENV_SCENARIO, cwd)
        .env(ENV_VERSION, VERSION)
        .stdin(if stdin.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(failed)?;
    // The input is written while the output is read, so a child that
    // answers before it has read everything cannot block either side.
    let writer = stdin.zip(child.stdin.take()).map(|(bytes, mut pipe)| {
        let bytes = bytes.to_vec();
        std::thread::spawn(move || {
            use std::io::Write as _;
            // A child that stops reading closes the pipe; that is its
            // verdict, not a harness fault.
            let _ = pipe.write_all(&bytes);
        })
    });
    let output = child.wait_with_output().map_err(failed)?;
    if let Some(writer) = writer {
        let _ = writer.join();
    }
    Ok(output)
}

/// Where the embedded run departs from the `--source` run: its exit
/// code, then each stream at its first differing byte. Only the paired
/// sources' declared kind and pin may differ (see [`paired_sources`]).
fn equivalence(dir_run: &Output, embedded_run: &Output, names: &[&str]) -> Vec<String> {
    let mut failures = Vec::new();
    let dir_stdout = paired_sources(&dir_run.stdout, names, ("dir", false), &mut failures);
    let embedded_stdout = paired_sources(
        &embedded_run.stdout,
        names,
        ("embedded", true),
        &mut failures,
    );
    let (sourced, embedded) = (dir_run.status.code(), embedded_run.status.code());
    if sourced != embedded {
        failures.push(format!(
            "source-embedded: exit {} differs from the --source run's {}",
            describe(embedded),
            describe(sourced)
        ));
    }
    for (stream, left, right) in [
        ("stdout", &dir_stdout, &embedded_stdout),
        ("stderr", &dir_run.stderr, &embedded_run.stderr),
    ] {
        if left != right {
            let at = left
                .iter()
                .zip(right.iter())
                .position(|(a, b)| a != b)
                .unwrap_or_else(|| left.len().min(right.len()));
            failures.push(format!(
                "source-embedded: {stream} differs from the --source run's at byte {at} ({} vs {} bytes)\n--- --source {stream} ---\n{}",
                right.len(),
                left.len(),
                String::from_utf8_lossy(left)
            ));
        }
    }
    failures
}

/// `stdout` with each sources item's entries for the paired `names`
/// checked to declare `kind` and `pinned` as `expected` (a directory is
/// unpinned, an embedded tree pinned), then those two fields blanked.
fn paired_sources(
    stdout: &[u8],
    names: &[&str],
    expected: (&str, bool),
    failures: &mut Vec<String>,
) -> Vec<u8> {
    let mut out = Vec::with_capacity(stdout.len());
    for line in stdout.split_inclusive(|b| *b == b'\n') {
        let parsed = serde_json::from_slice::<serde_json::Value>(line)
            .ok()
            .filter(|item| item.get("item").and_then(|i| i.as_str()) == Some("sources"));
        let Some(mut item) = parsed else {
            out.extend_from_slice(line);
            continue;
        };
        let entries = item
            .pointer_mut("/data/sources")
            .and_then(|sources| sources.as_array_mut());
        for entry in entries.into_iter().flatten() {
            let name = entry.get("name").and_then(|n| n.as_str()).unwrap_or("");
            if !names.contains(&name) {
                continue;
            }
            let kind = entry.get("kind").and_then(|k| k.as_str());
            let pinned = entry.get("pinned").and_then(serde_json::Value::as_bool);
            if kind != Some(expected.0) || pinned != Some(expected.1) {
                failures.push(format!(
                    "source-embedded: the sources item declares {name} as kind {kind:?} pinned {pinned:?}, not {} pinned {}",
                    expected.0, expected.1
                ));
            }
            if let Some(entry) = entry.as_object_mut() {
                entry.insert("kind".to_owned(), serde_json::Value::Null);
                entry.insert("pinned".to_owned(), serde_json::Value::Null);
            }
        }
        out.extend_from_slice(item.to_string().as_bytes());
        out.push(b'\n');
    }
    out
}

/// Every unmet assertion, in declaration order.
fn judge(expectation: &Expectation, output: &Output) -> Vec<String> {
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    let code = output.status.code();
    let mut failures = Vec::new();
    match expectation {
        Expectation::Positive {
            exit,
            stdout_contains,
            stdout_not_contains,
            stderr_contains,
            stderr_not_contains,
            ..
        } => {
            if code != Some(*exit) {
                failures.push(format!("exit: expected {exit}, got {}", describe(code)));
            }
            for needle in stdout_contains {
                if !stdout.contains(needle.as_str()) {
                    failures.push(format!("stdout does not contain {needle:?}"));
                }
            }
            for needle in stdout_not_contains {
                if stdout.contains(needle.as_str()) {
                    failures.push(format!("stdout contains forbidden {needle:?}"));
                }
            }
            for needle in stderr_contains {
                if !stderr.contains(needle.as_str()) {
                    failures.push(format!("stderr does not contain {needle:?}"));
                }
            }
            for needle in stderr_not_contains {
                if stderr.contains(needle.as_str()) {
                    failures.push(format!("stderr contains forbidden {needle:?}"));
                }
            }
        }
        Expectation::Invalid { input, codes } => {
            if !matches!(code, Some(c) if c != 0) {
                failures.push(format!(
                    "expect-invalid {}: expected a nonzero exit, got {}",
                    input.display(),
                    describe(code)
                ));
            }
            for c in codes {
                if !stderr.contains(c.as_str()) {
                    failures.push(format!(
                        "expect-invalid {}: declared code {c} not found in stderr",
                        input.display()
                    ));
                }
            }
        }
    }
    failures
}

/// The byte-exact pins: each stream golden against the captured stream,
/// each declared file against its golden (the file must be a regular
/// file, never followed through a link), and each absent path missing.
fn judge_goldens(goldens: &Goldens, output: &Output, cwd: &Path) -> Vec<String> {
    let mut failures = Vec::new();
    for (stream, actual, golden) in [
        ("stdout", &output.stdout, &goldens.stdout),
        ("stderr", &output.stderr, &goldens.stderr),
    ] {
        if let Some(golden) = golden {
            if let Some(diff) = golden_diff(actual, golden) {
                failures.push(format!("{stream} {diff}"));
            }
        }
    }
    for (produced, golden) in &goldens.files {
        let path = cwd.join(produced);
        match path.symlink_metadata() {
            Ok(meta) if meta.file_type().is_file() => match std::fs::read(&path) {
                Ok(bytes) => {
                    if let Some(diff) = golden_diff(&bytes, golden) {
                        failures.push(format!("file {produced:?} {diff}"));
                    }
                }
                Err(e) => failures.push(format!("file {produced:?} is unreadable: {e}")),
            },
            Ok(_) => failures.push(format!("file {produced:?} is not a regular file")),
            Err(e) => failures.push(format!("file {produced:?} is missing: {e}")),
        }
    }
    for path in &goldens.absent {
        if cwd.join(path).symlink_metadata().is_ok() {
            failures.push(format!("path {path:?} exists but must be absent"));
        }
    }
    failures
}

/// `None` when the bytes equal the golden, else where they first differ.
fn golden_diff(actual: &[u8], golden: &GoldenFile) -> Option<String> {
    let expected = expand_version(&golden.bytes);
    if actual == expected.as_slice() {
        return None;
    }
    let at = actual
        .iter()
        .zip(&expected)
        .position(|(a, b)| a != b)
        .unwrap_or_else(|| actual.len().min(expected.len()));
    Some(format!(
        "differs from golden {:?} at byte {at} ({} vs {} bytes)",
        golden.path,
        actual.len(),
        expected.len()
    ))
}

/// The golden's bytes with every `{fx-version}` token replaced by the
/// version the binary under test is built at, so a release that bumps the
/// workspace version leaves the goldens alone while a binary writing any
/// other version still differs.
fn expand_version(bytes: &[u8]) -> Vec<u8> {
    const TOKEN: &[u8] = b"{fx-version}";
    let mut out = Vec::with_capacity(bytes.len());
    let mut rest = bytes;
    while let Some(at) = rest.windows(TOKEN.len()).position(|w| w == TOKEN) {
        out.extend_from_slice(&rest[..at]);
        out.extend_from_slice(VERSION.as_bytes());
        rest = &rest[at + TOKEN.len()..];
    }
    out.extend_from_slice(rest);
    out
}

fn describe(code: Option<i32>) -> String {
    match code {
        Some(c) => c.to_string(),
        None => "termination by signal".to_string(),
    }
}

fn report(failures: &[String], output: &Output) -> String {
    let mut text = String::new();
    for f in failures {
        text.push_str("  - ");
        text.push_str(f);
        text.push('\n');
    }
    text.push_str("--- stdout ---\n");
    text.push_str(&String::from_utf8_lossy(&output.stdout));
    text.push_str("\n--- stderr ---\n");
    text.push_str(&String::from_utf8_lossy(&output.stderr));
    text
}

/// The declared scratch check: plant the declared violations in the
/// materialized copy and classify it with the no-follow walk. Exactly
/// the plants must be reported, each as a fresh foreign entry of its kind.
fn scratch_check(check: &ScratchCheck, cwd: &Path, env: &RunEnv<'_>, source: &Path) -> Vec<String> {
    let mut failures = Vec::new();
    // One second of slack: inode timestamps come from the kernel's
    // coarse clock and can trail the realtime clock by a tick, so a
    // fresh entry may carry an mtime just before `now`.
    let planted_at = mtime_floor(
        SystemTime::now()
            .checked_sub(Duration::from_secs(1))
            .unwrap_or(UNIX_EPOCH),
    );
    for plant in &check.plants {
        let path = cwd.join(&plant.path);
        let planted = match &plant.kind {
            PlantKind::Symlink { target } => std::os::unix::fs::symlink(target, &path),
            PlantKind::File => std::fs::write(&path, PLANTED_FILE),
        };
        if let Err(e) = planted {
            failures.push(format!(
                "scratch check: cannot plant {} {}: {e}",
                plant.kind.as_str(),
                plant.path
            ));
        }
    }
    let mut expected = BTreeMap::new();
    if let Err(msg) = collect_expected(source, "", &mut expected) {
        failures.push(format!("scratch check: {msg}"));
        return failures;
    }
    let rel = match cwd
        .strip_prefix(env.scratch)
        .ok()
        .and_then(|r| r.to_str())
        .map(str::to_string)
    {
        Some(rel) if !rel.is_empty() => rel,
        _ => {
            failures.push("scratch check: the scenario directory is not under the run root".into());
            return failures;
        }
    };
    let rel = match RelPath::new(&rel) {
        Ok(rel) => rel,
        Err(msg) => {
            failures.push(format!("scratch check: {msg}"));
            return failures;
        }
    };
    let mut wanted: Vec<String> = check
        .plants
        .iter()
        .map(|p| format!("foreign entry '{}' ({})", p.path, p.kind.as_str()))
        .collect();
    for violation in walk::classify(env.root_fd, &rel, &expected) {
        match wanted.iter().position(|w| *w == violation) {
            Some(hit) => {
                wanted.remove(hit);
            }
            None => failures.push(format!(
                "scratch check: unexpected classification: {violation}"
            )),
        }
    }
    for missed in &wanted {
        failures.push(format!(
            "scratch check: planted violation was not reported: {missed}"
        ));
    }
    match walk::capture_tree(env.root_fd, &rel) {
        Ok(tree) => {
            for plant in &check.plants {
                let entry_rel = format!("{}/{}", rel.as_str(), plant.path);
                let Some(entry) = tree.iter().find(|e| e.rel == entry_rel) else {
                    failures.push(format!(
                        "scratch check: planted {} '{}' is missing from the captured tree",
                        plant.kind.as_str(),
                        plant.path
                    ));
                    continue;
                };
                match &plant.kind {
                    PlantKind::Symlink { target } => {
                        if entry.link_target.as_deref() != Some(target.as_bytes()) {
                            failures.push(format!(
                                "scratch check: planted symlink '{}' target was not captured without following it",
                                plant.path
                            ));
                        }
                    }
                    PlantKind::File => {
                        if entry.bytes.as_deref() != Some(PLANTED_FILE)
                            || entry.size != u64::try_from(PLANTED_FILE.len()).unwrap_or(u64::MAX)
                        {
                            failures.push(format!(
                                "scratch check: planted file '{}' content or size was not captured",
                                plant.path
                            ));
                        }
                    }
                }
                if entry.mtime < planted_at {
                    failures.push(format!(
                        "scratch check: planted entry '{}' predates the run",
                        plant.path
                    ));
                }
            }
        }
        Err(e) => failures.push(format!("scratch check: {}", e.text())),
    }
    failures
}

/// Enumerate the scenario source as the expected scratch baseline:
/// every file and directory the materialized copy legitimately holds.
fn collect_expected(
    dir: &Path,
    prefix: &str,
    out: &mut BTreeMap<String, Expected>,
) -> Result<(), String> {
    let read = std::fs::read_dir(dir).map_err(|e| format!("cannot read {}: {e}", dir.display()))?;
    let mut items: Vec<_> = read
        .collect::<Result<_, _>>()
        .map_err(|e| format!("cannot read {}: {e}", dir.display()))?;
    items.sort_by_key(std::fs::DirEntry::file_name);
    for item in items {
        let name = item.file_name().to_string_lossy().to_string();
        let key = if prefix.is_empty() {
            name.clone()
        } else {
            format!("{prefix}/{name}")
        };
        let file_type = item
            .file_type()
            .map_err(|e| format!("cannot stat {}: {e}", item.path().display()))?;
        if file_type.is_dir() {
            out.insert(
                key.clone(),
                Expected {
                    kind: walk::Kind::Dir,
                    mode: None,
                },
            );
            collect_expected(&item.path(), &key, out)?;
        } else if file_type.is_file() {
            out.insert(
                key,
                Expected {
                    kind: walk::Kind::File,
                    mode: None,
                },
            );
        } else {
            return Err(format!(
                "{} holds a link or special file; the baseline must be plain files and directories",
                item.path().display()
            ));
        }
    }
    Ok(())
}

/// A `SystemTime` as the `(secs, nanos)` pair the walk reports, so a
/// captured mtime can be compared against the moment of planting.
fn mtime_floor(t: SystemTime) -> (i64, u32) {
    match t.duration_since(UNIX_EPOCH) {
        Ok(d) => (
            i64::try_from(d.as_secs()).unwrap_or(i64::MAX),
            d.subsec_nanos(),
        ),
        Err(e) => {
            let secs = i64::try_from(e.duration().as_secs()).unwrap_or(i64::MAX);
            (secs.checked_neg().unwrap_or(i64::MIN), 0)
        }
    }
}

// ---- the `--fx-fs mem` subset ----------------------------------------------

/// Why a scenario is outside the in-memory subset, or `None` when it
/// runs: its streams must then be byte for byte those of a native run.
pub(crate) fn mem_excluded(dir: &Path) -> Option<&'static str> {
    // A manifest that fails to load runs, and fails loudly, as ever.
    let scenario = crate::scenario::load(dir).ok()?;
    if let crate::scenario::Scenario::Oracle(_) = scenario {
        return Some("a codegen oracle drives cargo and the kdlith binary, not a reading");
    }
    if pins_os_error(dir) {
        return Some("a golden pins the host's own error text (os error N)");
    }
    if sets_workspace_dirs(&scenario) {
        return Some("the workspace-dirs layer reads the native disk");
    }
    None
}

/// Whether the scenario's `env` sets `KDLITH_WORKSPACE_DIRS`: the layer
/// reading it is native only, outside every backing.
fn sets_workspace_dirs(scenario: &crate::scenario::Scenario) -> bool {
    match scenario {
        crate::scenario::Scenario::Invoke(invocation) => invocation
            .env
            .iter()
            .any(|(name, _)| name == "KDLITH_WORKSPACE_DIRS"),
        crate::scenario::Scenario::Oracle(_) => false,
    }
}

// ---- the `--fx-fs wasi` subset ---------------------------------------------

/// Why a scenario is outside the WASI subset, or `None` when it runs:
/// `--fx-kdlith` is then a launcher running kdlith's WASI build under
/// Node's WASI, and the scenario's streams, exit and files must be byte
/// for byte those the native goldens pin. The rule: a scenario that
/// reads and writes files under its own directory through the verbs
/// the WASI build has runs; one that needs more is out.
pub(crate) fn wasi_excluded(dir: &Path) -> Option<&'static str> {
    // A manifest that fails to load runs, and fails loudly, as ever.
    let scenario = crate::scenario::load(dir).ok()?;
    match &scenario {
        crate::scenario::Scenario::Oracle(_) => {
            return Some("a codegen oracle drives cargo and the kdlith binary, not a reading");
        }
        crate::scenario::Scenario::Invoke(invocation) => {
            if invocation.args.first().map(String::as_str) == Some("gen") {
                return Some("the WASI build has no gen (it writes and builds a crate)");
            }
        }
    }
    if pins_errno(dir) {
        return Some(
            "a golden pins the host's own error number (os error N), which WASI numbers differently",
        );
    }
    if sets_workspace_dirs(&scenario) {
        return Some("the workspace-dirs layer reads the native disk");
    }
    None
}

/// Whether a file of the scenario pins an errno (`(os error N)`): the
/// number is the host's, and WASI's `ENOENT` is not Linux's.
fn pins_errno(dir: &Path) -> bool {
    let Ok(read) = std::fs::read_dir(dir) else {
        return false;
    };
    read.flatten().any(|entry| {
        std::fs::read_to_string(entry.path()).is_ok_and(|text| text.contains("(os error "))
    })
}

/// Why a run's command does disk access of the CLI's own, which the
/// host backing does not serve (it reads; it does not write or keep a
/// store), so the `--fx-fs mem` run stays in the scenario's copy:
/// `fmt` rewrites the files it formats in place, `gen` writes a crate
/// and reads the workspace it writes into, `--state` is the cache and
/// snapshot store, and `--output` the file an export writes.
pub(crate) fn own_disk_access(args: &[String]) -> Option<&'static str> {
    match args.first().map(String::as_str) {
        Some("fmt") => {
            return Some("fmt reads and rewrites its files on disk, outside the backing");
        }
        Some("gen") => return Some("gen writes a crate on disk, outside the backing"),
        Some("sources") if args.get(1).map(String::as_str) == Some("lock") => {
            return Some("sources lock rewrites its kdlith.lock on disk, outside the backing");
        }
        _ => {}
    }
    let named = |option: &str| {
        args.iter()
            .any(|arg| arg == option || arg.starts_with(&format!("{option}=")))
    };
    if named("--state") {
        return Some("the --state store is read and written on disk, outside the backing");
    }
    if named("--output") {
        return Some("--output writes its file on disk, outside the backing");
    }
    None
}

/// Whether a file of the scenario pins the host's error text for a
/// read the backing makes: the in-memory backing reports a missing
/// file in words of its own. A cache diagnostic (`KDLITH-CAC…`) is the
/// CLI's own disk access, which reads no source, and runs as ever.
fn pins_os_error(dir: &Path) -> bool {
    let Ok(read) = std::fs::read_dir(dir) else {
        return false;
    };
    read.flatten().any(|entry| {
        std::fs::read_to_string(entry.path()).is_ok_and(|text| {
            text.lines()
                .any(|line| line.contains("(os error ") && !line.contains("[KDLITH-CAC"))
        })
    })
}
