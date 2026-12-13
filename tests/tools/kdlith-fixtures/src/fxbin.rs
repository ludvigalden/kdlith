//! The `fx-*` helpers: the harness binary under other names,
//! dispatched on argv[0] and placed first on the processor's PATH.
//! See `populate_bin` for how the run's `bin/` directory is built.

use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

/// The environment variables a run exports to the processor (and so to
/// any helper it starts), in report order.
pub(crate) const ENV_SUITE: &str = "KDLITH_FX_SUITE";
pub(crate) const ENV_KDLITH: &str = "KDLITH_FX_KDLITH";
pub(crate) const ENV_SCRATCH: &str = "KDLITH_FX_SCRATCH";
pub(crate) const ENV_SCENARIO: &str = "KDLITH_FX_SCENARIO";
/// The kdlith version the goldens' `{fx-version}` stands for, exported to
/// every command a scenario runs so a declared `diff` can expand it too.
pub(crate) const ENV_VERSION: &str = "KDLITH_FX_VERSION";
/// The version a golden's `{fx-version}` token expands to: this harness's
/// own, the workspace version every crate shares.
pub(crate) const VERSION: &str = env!("CARGO_PKG_VERSION");
/// The repository root, exported to the subprocesses of a codegen-oracle
/// run so a scenario's declared commands can resolve repository content.
pub(crate) const ENV_REPO: &str = "KDLITH_FX_REPO";

/// The helper that serves one kdlith invocation over embedded sources.
pub(crate) const EMBEDDED_HELPER: &str = "fx-kdlith-embedded";

/// Every helper name, for population.
const HELPERS: &[&str] = &["fx-env", EMBEDDED_HELPER];

/// Run the helper named by argv[0], if it names one.
pub(crate) fn dispatch_helper(argv0: &OsStr, argv: &[OsString]) -> Option<ExitCode> {
    let name = Path::new(argv0).file_name()?.to_str()?;
    match name {
        "fx-env" => Some(fx_env()),
        EMBEDDED_HELPER => Some(fx_kdlith_embedded(argv)),
        _ => None,
    }
}

/// The first argument of the embedded helper that makes it read
/// through the in-memory backing (`--fx-fs mem`).
pub(crate) const MEM_FLAG: &str = "--fx-mem";

/// `fx-kdlith-embedded [--fx-mem] NAME=DIR... -- ARGS...`: run the
/// kdlith command line ARGS through the CLI library with each DIR
/// embedded as the source NAME. With `--fx-mem` the reading's default
/// host backing is a `MemFs` mounting the working directory and every
/// directory an argument names outside it (see [`mem_host`]). A tree
/// that cannot be loaded exits 3, which kdlith never uses.
fn fx_kdlith_embedded(argv: &[OsString]) -> ExitCode {
    let mut args = argv.iter().skip(1).peekable();
    let mem = args.next_if(|arg| *arg == MEM_FLAG).is_some();
    let mut sources = Vec::new();
    for arg in args.by_ref() {
        if arg == "--" {
            break;
        }
        let loaded = arg
            .to_str()
            .and_then(|spec| spec.split_once('='))
            .ok_or_else(|| format!("source takes NAME=DIR, not {arg:?}"))
            .and_then(|(name, dir)| {
                embedded_files(Path::new(dir)).map(|files| (name.to_owned(), files))
            });
        match loaded {
            Ok((name, files)) => sources.push((name, kdlith_cli::SourceTree::embedded(files))),
            Err(message) => {
                eprintln!("{EMBEDDED_HELPER}: {message}");
                return ExitCode::from(3);
            }
        }
    }
    let rest: Vec<OsString> = args.cloned().collect();
    if !mem {
        let command = std::iter::once(OsString::from("kdlith")).chain(rest);
        return kdlith_cli::run_with_sources(command, sources).into();
    }
    match mem_host(&rest) {
        Ok((host, rest)) => {
            // The run's working directory is an empty one, so a relative
            // path read past the backing finds nothing either; a command
            // with disk access of the CLI's own (a write, the state
            // store) stays in the copy, its reads caught on absolute
            // paths alone.
            let words: Vec<String> = rest
                .iter()
                .map(|arg| arg.to_string_lossy().into_owned())
                .collect();
            let empty = if crate::outcome::own_disk_access(&words).is_some() {
                None
            } else {
                match away_from_the_copy() {
                    Ok(empty) => Some(empty),
                    Err(message) => {
                        eprintln!("{EMBEDDED_HELPER}: {message}");
                        return ExitCode::from(3);
                    }
                }
            };
            let command = std::iter::once(OsString::from("kdlith")).chain(rest);
            let status = kdlith_runtime::fs::with_default_host(std::sync::Arc::new(host), || {
                kdlith_cli::run_with_sources(command, sources)
            });
            if let Some(empty) = empty {
                let _ = std::fs::remove_dir_all(&empty);
            }
            status.into()
        }
        Err(message) => {
            eprintln!("{EMBEDDED_HELPER}: {message}");
            ExitCode::from(3)
        }
    }
}

/// The in-memory host a `--fx-mem` run reads through, and the
/// arguments as that run passes them. It holds the working directory
/// (the scenario's materialized copy), the committed KDL corpus
/// (`pkg/kdl` beside the suite), and the directory of every path an
/// argument names outside it (a `{fx-suite}` file, a `NAME=DIR`
/// source), each read before kdlith starts and mounted under
/// [`mem_prefix`], a root that does not exist on disk: a read that
/// skips the backing finds nothing there and fails. The working
/// directory is the base relative paths read from, and an absolute
/// path an argument names is moved under the prefix with it.
fn mem_host(args: &[OsString]) -> Result<(kdlith_runtime::MemFs, Vec<OsString>), String> {
    let prefix = mem_prefix()?;
    let cwd = std::env::current_dir()
        .and_then(std::fs::canonicalize)
        .map_err(|e| format!("cannot locate the working directory: {e}"))?;
    let mut mounts = vec![cwd.clone()];
    // The committed KDL corpus beside the suite: a meta-schema
    // definition's own imports reach it from wherever it is named.
    if let Some(corpus) = std::env::var_os(ENV_SUITE)
        .and_then(|suite| std::fs::canonicalize(Path::new(&suite).join("../../pkg/kdl")).ok())
    {
        mounts.push(corpus);
    }
    let mut moved = Vec::with_capacity(args.len());
    for arg in args {
        let Some(text) = arg.to_str() else {
            moved.push(arg.clone());
            continue;
        };
        let (head, value) = match text.split_once('=') {
            Some((head, value)) => (Some(head), value),
            None => (None, text),
        };
        for candidate in [text, value] {
            let Ok(real) = std::fs::canonicalize(cwd.join(candidate)) else {
                continue;
            };
            let dir = if real.is_dir() {
                real
            } else {
                match real.parent() {
                    Some(parent) => parent.to_path_buf(),
                    None => continue,
                }
            };
            if !mounts.iter().any(|mount| dir.starts_with(mount)) {
                mounts.retain(|mount| !mount.starts_with(&dir));
                mounts.push(dir);
            }
        }
        // An absolute path is read under the prefix, as the files are.
        moved.push(match head {
            _ if Path::new(text).is_absolute() => under(&prefix, Path::new(text)).into(),
            Some(head) if Path::new(value).is_absolute() => {
                format!("{head}={}", under(&prefix, Path::new(value)).display()).into()
            }
            _ => arg.clone(),
        });
    }
    let mut host = kdlith_runtime::MemFs::new().with_base(under(&prefix, &cwd));
    for mount in &mounts {
        mount_dir(&mut host, &prefix, mount)?;
    }
    Ok((host, moved))
}

/// Make a fresh empty directory the working directory, and return it:
/// the scenario's copy is read through the backing alone.
fn away_from_the_copy() -> Result<PathBuf, String> {
    let empty = std::env::temp_dir().join(format!("kdlith-fx-mem-cwd-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&empty);
    std::fs::create_dir(&empty)
        .and_then(|()| std::env::set_current_dir(&empty))
        .map_err(|e| {
            format!(
                "cannot leave the scenario copy for {}: {e}",
                empty.display()
            )
        })?;
    Ok(empty)
}

/// The root a `--fx-mem` run's files are held under: a directory that
/// does not exist on disk, so no read through `std::fs` reaches a file
/// the backing holds.
fn mem_prefix() -> Result<PathBuf, String> {
    let prefix = PathBuf::from(format!("/kdlith-fx-mem-{}", std::process::id()));
    if prefix.symlink_metadata().is_ok() {
        return Err(format!(
            "{} exists on disk; the in-memory run needs a root that does not",
            prefix.display()
        ));
    }
    Ok(prefix)
}

/// The absolute host path `path` held under `prefix`.
fn under(prefix: &Path, path: &Path) -> PathBuf {
    let mut held = prefix.to_path_buf();
    held.extend(path.components().skip_while(|component| {
        matches!(
            component,
            std::path::Component::RootDir | std::path::Component::Prefix(_)
        )
    }));
    held
}

/// Hold every file and directory under `root` at its real path moved
/// under `prefix`. A link or a special file is left out: the in-memory
/// backing has none.
fn mount_dir(host: &mut kdlith_runtime::MemFs, prefix: &Path, root: &Path) -> Result<(), String> {
    let mut pending = vec![root.to_path_buf()];
    while let Some(dir) = pending.pop() {
        let held = under(prefix, &dir);
        let key = held
            .to_str()
            .ok_or_else(|| format!("{} has no UTF-8 key", dir.display()))?;
        host.insert_dir(key);
        let read =
            std::fs::read_dir(&dir).map_err(|e| format!("cannot read {}: {e}", dir.display()))?;
        for item in read {
            let item = item.map_err(|e| format!("cannot read {}: {e}", dir.display()))?;
            let path = item.path();
            let kind = item
                .file_type()
                .map_err(|e| format!("cannot stat {}: {e}", path.display()))?;
            if kind.is_dir() {
                pending.push(path);
            } else if kind.is_file() {
                let held = under(prefix, &path);
                let Some(key) = held.to_str() else {
                    continue;
                };
                let bytes = std::fs::read(&path)
                    .map_err(|e| format!("cannot read {}: {e}", path.display()))?;
                host.insert(key, &bytes);
            }
        }
    }
    Ok(())
}

/// Every regular file under `root`, keyed by its `/`-separated path
/// relative to `root`. A link, a special file, or text that is not UTF-8
/// is refused, as the scenario copy refuses them.
fn embedded_files(root: &Path) -> Result<Vec<(String, String)>, String> {
    let mut files = Vec::new();
    let mut pending = vec![root.to_path_buf()];
    while let Some(dir) = pending.pop() {
        let read =
            std::fs::read_dir(&dir).map_err(|e| format!("cannot read {}: {e}", dir.display()))?;
        for item in read {
            let item = item.map_err(|e| format!("cannot read {}: {e}", dir.display()))?;
            let path = item.path();
            let kind = item
                .file_type()
                .map_err(|e| format!("cannot stat {}: {e}", path.display()))?;
            if kind.is_dir() {
                pending.push(path);
            } else if kind.is_file() {
                let key = path
                    .strip_prefix(root)
                    .ok()
                    .and_then(Path::to_str)
                    .ok_or_else(|| format!("{} has no UTF-8 key", path.display()))?
                    .to_owned();
                let text = std::fs::read_to_string(&path)
                    .map_err(|e| format!("cannot read {}: {e}", path.display()))?;
                files.push((key, text));
            } else {
                return Err(format!("{} is a link or special file", path.display()));
            }
        }
    }
    Ok(files)
}

/// `fx-env`: print the resolved suite, kdlith, scratch, and scenario
/// configuration as `key=value` lines. Fails when invoked outside a
/// harness run (any variable missing) instead of printing blanks.
fn fx_env() -> ExitCode {
    let mut missing = Vec::new();
    let mut lines = Vec::new();
    for (key, var) in [
        ("suite", ENV_SUITE),
        ("kdlith", ENV_KDLITH),
        ("scratch", ENV_SCRATCH),
        ("scenario", ENV_SCENARIO),
    ] {
        match std::env::var_os(var) {
            Some(v) if !v.is_empty() => lines.push(format!("{key}={}", v.to_string_lossy())),
            _ => missing.push(var),
        }
    }
    if !missing.is_empty() {
        eprintln!(
            "fx-env: not running under kdlith-fixtures (unset: {})",
            missing.join(", ")
        );
        return ExitCode::from(1);
    }
    for line in lines {
        println!("{line}");
    }
    ExitCode::SUCCESS
}

/// Populate a run's `bin/` with the harness under every helper name,
/// hard-linking, or copying across filesystems. Helpers never invoke
/// the processor under test.
pub(crate) fn populate_bin(bin_dir: &Path, harness: &Path) -> Result<(), String> {
    std::fs::create_dir_all(bin_dir)
        .map_err(|e| format!("cannot create {}: {e}", bin_dir.display()))?;
    for name in HELPERS {
        let target = bin_dir.join(name);
        if std::fs::hard_link(harness, &target).is_err() {
            std::fs::copy(harness, &target).map_err(|e| {
                format!(
                    "cannot link or copy {} to {}: {e}",
                    harness.display(),
                    target.display()
                )
            })?;
        }
    }
    Ok(())
}
