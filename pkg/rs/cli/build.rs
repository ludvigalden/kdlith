//! Embed relmap's changelog export targets and presented version when
//! relmap is found; without it the build still succeeds on the Cargo
//! version. A relmap that is found but fails fails the build. The
//! presented version names the git commit built from, as SemVer build
//! metadata, when the source tree is a git work tree.

use std::env;
use std::ffi::OsStr;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

const COMPONENT: &str = "tools/kdlith";

fn main() {
    println!("cargo::rustc-check-cfg=cfg(kdlith_changelog)");
    println!("cargo::rerun-if-env-changed=RELMAP_BIN");
    println!("cargo::rerun-if-env-changed=PATH");
    let out_dir = PathBuf::from(env::var_os("OUT_DIR").expect("cargo sets it"));
    let export = out_dir.join("relmap");
    let state = out_dir.join("relmap-state.json");
    if export.exists() {
        fs::remove_dir_all(&export).unwrap_or_else(|e| panic!("cannot clear {export:?}: {e}"));
    }
    if state.exists() {
        fs::remove_file(&state).unwrap_or_else(|e| panic!("cannot clear {state:?}: {e}"));
    }
    let manifest = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").expect("cargo sets it"));
    let root = manifest.join("../../..");
    let root = fs::canonicalize(&root).unwrap_or(root);
    watch_head(&root);
    let Some(relmap) = locate() else {
        fallback(
            "relmap was not found (set RELMAP_BIN or put relmap on PATH)",
            &root,
        );
        return;
    };
    if !root.join("map").is_dir() || !root.join("changelog").is_dir() {
        fallback(
            "the source tree has no map/ and changelog/ for relmap to read",
            &root,
        );
        return;
    }
    watch(&root, &relmap);

    fs::create_dir_all(&export).unwrap_or_else(|e| panic!("cannot create {export:?}: {e}"));

    let presented = relmap_run(&relmap, &root, &["version", COMPONENT]);
    let presented = String::from_utf8(presented).expect("relmap prints UTF-8");
    let presented = presented.trim();
    assert!(
        !presented.is_empty() && !presented.contains(char::is_whitespace),
        "relmap version {COMPONENT} printed no single version: {presented:?}"
    );
    let json = relmap_run(&relmap, &root, &["version", COMPONENT, "--json"]);
    fs::write(&state, json).unwrap_or_else(|e| panic!("cannot write {state:?}: {e}"));
    // A bare export writes every target, matching relmap's own default.
    relmap_run(
        &relmap,
        &root,
        &[
            OsStr::new("export"),
            OsStr::new("--out"),
            export.as_os_str(),
            OsStr::new("--state"),
            state.as_os_str(),
        ],
    );
    for name in [
        "CHANGELOG.md",
        "changelog.ndjson",
        "changelog.index.json",
        "changelog.metadata.json",
    ] {
        let path = export.join(name);
        assert!(path.is_file(), "relmap export wrote no {path:?}");
    }

    println!("cargo::rustc-cfg=kdlith_changelog");
    println!(
        "cargo::rustc-env=KDLITH_PRESENTED_VERSION={}",
        with_commit(presented, &root)
    );
}

/// `RELMAP_BIN` when set and non-empty, nothing when set empty, else
/// the first executable `relmap` on `PATH`. A `RELMAP_BIN` that names
/// no executable file fails the build.
fn locate() -> Option<PathBuf> {
    if let Some(named) = env::var_os("RELMAP_BIN") {
        if named.is_empty() {
            return None;
        }
        let path = PathBuf::from(named);
        assert!(
            executable(&path),
            "RELMAP_BIN names no executable file: {path:?}"
        );
        return Some(path);
    }
    env::split_paths(&env::var_os("PATH")?)
        .map(|dir| dir.join("relmap"))
        .find(|candidate| executable(candidate))
}

fn executable(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    fs::metadata(path).is_ok_and(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0)
}

/// Rebuild when the declarations or relmap itself change.
fn watch(root: &Path, relmap: &Path) {
    for path in [
        root.join("map"),
        root.join("changelog"),
        relmap.to_path_buf(),
    ] {
        println!("cargo::rerun-if-changed={}", path.display());
    }
}

/// Rebuild when the commit checked out changes: HEAD, its reflog (a
/// pull that creates a ref packed away before moves no file else), the
/// ref HEAD names, its directory and the packed refs, wherever git
/// keeps them (in a linked work tree `.git` is a file).
fn watch_head(root: &Path) {
    let mut paths = vec![
        git(root, &["rev-parse", "--git-path", "HEAD"]),
        git(root, &["rev-parse", "--git-path", "logs/HEAD"]),
        git(root, &["rev-parse", "--git-path", "packed-refs"]),
    ];
    if let Some(name) = git(root, &["symbolic-ref", "-q", "HEAD"]) {
        let file = git(root, &["rev-parse", "--git-path", &name]);
        paths.push(file.as_ref().and_then(|file| {
            root.join(file)
                .parent()
                .map(|dir| dir.display().to_string())
        }));
        paths.push(file);
    }
    for path in paths.into_iter().flatten() {
        let path = root.join(path);
        if path.exists() {
            println!("cargo::rerun-if-changed={}", path.display());
        }
    }
}

/// `git <args>` in `root`: its first output line on success, nothing
/// when git is missing, `root` is no work tree, or the command fails.
fn git(root: &Path, args: &[&str]) -> Option<String> {
    let output = Command::new("git")
        .arg("-C")
        .arg(root)
        .args(args)
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8(output.stdout).ok()?;
    let line = text.lines().next()?.trim();
    (!line.is_empty()).then(|| line.to_owned())
}

/// The commit `root` is at, as twelve hex digits: HEAD of the
/// repository whose top level is `root` itself, never an enclosing
/// one (a crate unpacked under `~/.cargo/registry` inside a dotfiles
/// repository). It names HEAD and does not reflect uncommitted changes.
fn commit(root: &Path) -> Option<String> {
    let top = fs::canonicalize(git(root, &["rev-parse", "--show-toplevel"])?).ok()?;
    if top != fs::canonicalize(root).ok()? {
        return None;
    }
    let head = git(root, &["rev-parse", "HEAD"])?;
    let sha = head.get(..12)?;
    sha.bytes()
        .all(|b| b.is_ascii_hexdigit())
        .then(|| sha.to_owned())
}

/// `version` with the commit appended as SemVer build metadata:
/// `+g<sha>`, or `.g<sha>` after metadata the version already has.
/// Unchanged when there is no commit to name.
fn with_commit(version: &str, root: &Path) -> String {
    match commit(root) {
        Some(sha) if version.contains('+') => format!("{version}.g{sha}"),
        Some(sha) => format!("{version}+g{sha}"),
        None => version.to_owned(),
    }
}

/// Run one relmap verb at the repository root; its stdout on success.
fn relmap_run<S: AsRef<OsStr>>(relmap: &Path, root: &Path, args: &[S]) -> Vec<u8> {
    let output = Command::new(relmap)
        .args(args)
        .arg("--root")
        .arg(root)
        .output()
        .unwrap_or_else(|e| panic!("cannot run {relmap:?}: {e}"));
    let shown: Vec<_> = args
        .iter()
        .map(|arg| arg.as_ref().to_string_lossy())
        .collect();
    assert!(
        output.status.success(),
        "relmap {} failed ({}):\n{}",
        shown.join(" "),
        output.status,
        String::from_utf8_lossy(&output.stderr)
    );
    output.stdout
}

fn fallback(reason: &str, root: &Path) {
    let cargo = env::var("CARGO_PKG_VERSION").unwrap_or_default();
    println!(
        "cargo::warning={reason}: building without changelog data; kdlith presents the Cargo version {cargo}"
    );
    if let Some(sha) = commit(root) {
        println!("cargo::rustc-env=KDLITH_PRESENTED_VERSION={cargo}+g{sha}");
    }
}
