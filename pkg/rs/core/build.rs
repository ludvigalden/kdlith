//! Names the sources this build of the core compiles definitions with, so
//! a compiled-schema cache entry is read only by the build that wrote it.
//!
//! From a kdlith checkout (a path or git dependency, this workspace) the
//! identity is a digest of every file of the crates a load runs through
//! and of the canonical meta-schema documents: a change to any of them,
//! with the version unchanged, is another build. A build without them
//! beside it (a registry package) is identified by its version, which a
//! registry never publishes twice.

use std::path::{Path, PathBuf};

/// What a load runs through, relative to this crate: the crates'
/// manifests and sources, and the documents the seed compiles.
const INPUTS: [&str; 17] = [
    "Cargo.toml",
    "src",
    "../diagnostic/Cargo.toml",
    "../diagnostic/src",
    "../model/Cargo.toml",
    "../model/src",
    "../parse/Cargo.toml",
    "../parse/src",
    "../runtime/Cargo.toml",
    "../runtime/src",
    "../typed/Cargo.toml",
    "../typed/src",
    "../engine/Cargo.toml",
    "../engine/src",
    "../schema-kdl/Cargo.toml",
    "../schema-kdl/src",
    "../../kdl/schemas/schema",
];

fn main() {
    let manifest = PathBuf::from(env("CARGO_MANIFEST_DIR"));
    let mut files: Vec<(String, PathBuf)> = Vec::new();
    let mut complete = true;
    for input in INPUTS {
        let path = manifest.join(input);
        if !path.exists() {
            complete = false;
            continue;
        }
        println!("cargo::rerun-if-changed={}", path.display());
        collect(&path, input, &mut files);
    }
    let sources = if complete {
        files.sort();
        let mut hash = Fnv::default();
        for (name, path) in &files {
            let text = std::fs::read(path)
                .unwrap_or_else(|error| panic!("cannot read {}: {error}", path.display()));
            hash.field(name.as_bytes());
            hash.field(&text);
        }
        format!("{:016x}{:016x}", hash.low, hash.high)
    } else {
        String::from("release")
    };
    println!("cargo::rustc-env=KDLITH_CORE_SOURCES={sources}");
    println!("cargo::rustc-env=KDLITH_CORE_TARGET={}", env("TARGET"));
}

/// Every file under `path`, named by its path from this crate with `/`
/// separators; a file is named by `input` itself.
fn collect(path: &Path, input: &str, files: &mut Vec<(String, PathBuf)>) {
    if path.is_file() {
        files.push((input.to_owned(), path.to_path_buf()));
        return;
    }
    let entries = std::fs::read_dir(path)
        .unwrap_or_else(|error| panic!("cannot list {}: {error}", path.display()));
    for entry in entries {
        let entry = entry.unwrap_or_else(|error| panic!("cannot list {}: {error}", path.display()));
        let name = entry.file_name().to_string_lossy().into_owned();
        collect(&entry.path(), &format!("{input}/{name}"), files);
    }
}

/// A variable cargo sets for every build script.
fn env(name: &str) -> String {
    std::env::var(name).unwrap_or_else(|_| panic!("cargo did not set {name}"))
}

/// Two FNV-1a 64 hashes with different bases: an identity, not a
/// defence, so a dependency-free hash serves.
struct Fnv {
    low: u64,
    high: u64,
}

impl Default for Fnv {
    fn default() -> Self {
        Self {
            low: 0xcbf2_9ce4_8422_2325,
            high: 0x6c62_272e_07bb_0142,
        }
    }
}

impl Fnv {
    const PRIME: u64 = 0x0000_0100_0000_01b3;

    fn bytes(&mut self, bytes: &[u8]) {
        for &byte in bytes {
            self.low = (self.low ^ u64::from(byte)).wrapping_mul(Self::PRIME);
            self.high = (self.high ^ u64::from(byte.rotate_left(3))).wrapping_mul(Self::PRIME);
        }
    }

    /// A field, its length first, so two fields never read as one.
    fn field(&mut self, bytes: &[u8]) {
        self.bytes(&(bytes.len() as u64).to_le_bytes());
        self.bytes(bytes);
    }
}
