# Hosts, sources, and foreign schemas

This record states how kdlith serves a host that is not the `kdlith`
binary: a runtime that reads KDL declarations through the engine, may
run as a WASI command, receives documents on stdin, and reuses a schema
written and versioned elsewhere. loam, a WASI-first fetch-and-transform
runtime whose declarations are KDL, is the motivating host. webprobe's
schema is the first foreign schema. The design is kdlith's own: nothing
in it is specific to either.

The work falls in seven items, A to G, each stated below with its
design, diagnostics, and acceptance criteria. Sections 1 and 2 give the
constraints and the starting point; sections 8 to 10 give the settled
decisions, the order of work, and the fixtures that later changes add.

## 1. Purpose and constraints

1. **WASI first.** The reading crates build and run for
   `wasm32-wasip1`, and the work happens in kdlith itself, not in a
   shim beside a host. A native build stays the reference: for the
   scenarios both targets run, output is byte-identical.
2. **kdlith never fetches.** It reads what a host placed. A host (a
   build tool, a package manager, a runtime preloading bytes) fetches;
   `kdlith sources plan` says what to fetch and where it goes, and
   `kdlith sources lock` writes the pin once the host has done it.
3. **A foreign schema is imported without copying.** A schema names
   another schema it was written against, resolves it through a
   source, and pins its digest. The foreign declarations are never
   merged into the importer's declaration space and never duplicated
   into its generated crate.
4. **An embedded foreign document is a raw subtree.** A node of the
   host's schema may hold a document in a foreign syntax. The engine
   records the subtree verbatim as text with its span and hands it on;
   the host passes it to the foreign schema's own reader. Foreign
   generated code is never duplicated into the host's crate.
5. **Stdin documents resolve imports.** A document held in memory may
   declare where it would sit, so its relative, rooted, and named
   imports resolve as they would from a file.
6. **No change to the KDL dialect or to the existing semantics of the
   meta-schema.** Every addition is additive.

Out of scope: the host itself, fetching, a package registry, and
anything specific to another tool's own WASI blockers.

## 2. Current state

### 2.1 The import model

A schema is a root `schema NAME version=V`. Several documents
contribute to one schema by repeating its name and version, and
`import PATH [as=NS]` selects them. A contribution whose root differs
is `KDLITH-DLC004` (`ROOT_MISMATCH`, raised in
`pkg/rs/engine/src/compile/mod.rs`). There is no way for one schema to
import another: `as=NAME` namespaces declarations contributed under one
root (fixture `tests/fixtures/schemas/vet/import-namespace`), not
foreign schemas.

Import paths are locations: `rel/path`, `/path` (the source root), and
`$name/path` (a named source). Named sources come from
`--source NAME=DIR`, from `SourceTree::embedded(...)` in memory, or
from a sources manifest (`pkg/kdl/schemas/sources/sources.kdl`) whose
`origin git=... rev=...` entries are read from a store directory and
optionally pinned by a canonical `sha256:` tree digest (`KDLITH-LOC006`,
`LOC007`, `LOC010`). The engine never fetches (`sources.rs` states it
in its header). The pieces a cross-repository import needs therefore
exist in part: named sources with pins, and a store. What is missing is
a schema-to-schema import with its own type namespace, and a lock
workflow.

### 2.2 Sources and in-memory reading

`Source { shown, text }` (`engine/src/data.rs`) is an in-memory entry,
marked `#[non_exhaustive]`, so a field is additive. A document held in
memory belongs to no source: only its `$name/` locations resolve, and
any other import inside it fails closed (`KDLITH-LOC001`). A host that
receives KDL on stdin works around this by writing a root-anchored
temporary copy so imports resolve.

Embedded named sources (`SourceTree::Embedded`) already resolve
imports with no filesystem and no canonicalization. Three backings
exist: a local directory, a named directory, and an embedded map, plus
a store-backed origin tree. They are enums in `locations.rs` and
`sources.rs` (`Tree` has the variants `Dir`, `Embedded`, `Origin`),
not a trait.

Consumers embed schema text with `include_str!` and compile it at
startup through the generated crate's `load_sources_with`. A generated
crate holds no compiled definition; each process recompiles the schema.

### 2.3 Code generation

`kdlith gen schema` writes a crate from one `Definition`, one module
per contributing document (`42_generated_crate_contract.md`). Nothing
refers to a type in another crate: there is no extern-type concept (item E
adds one, 7.1). The
generated `Cargo.toml` depends on `kdlith-diagnostic`, `kdlith-engine`,
`kdlith-model`, and `kdlith-schema-kdl` only. `gen` writes the crate's
`version` as its own `GENERATOR_VERSION`, and `gen --check` does not
compare that value (`42_generated_crate_contract.md`), so a consumer's
workspace version and the generated crate's version can differ.

### 2.4 Extension points

`pkg/rs/parse` keeps a lossless syntax tree with spans and spellings,
which `fmt` uses; the reading path does not build it, and reads through
the pull parser's events with their spans (`05_workspace_architecture.md`,
`43_formatter_contract.md`). The binder
has pending and deferred payloads and kind-directed payloads
(`62_kind_directed_payloads.md`) and open-world references, so "bind
later, elsewhere" has precedent. `Item`, `Origin`, and provenance carry
a shown path plus a span. Two types are called `Origin`:
`pkg/rs/model/src/origin.rs` holds the provenance enum, and
`pkg/rs/engine/src/typed/origin.rs` holds the typed origin the
generated crates use. This record says "provenance origin" for the
first and "typed origin" for the second. The JSON Schema projection
of G4 is `45_json_schema_projection.md`.

### 2.5 WASI blockers

Static survey, corrected by building and running the lane (decision 9).
On `wasm32-wasip1`, `canonicalize`, `set_permissions`, thread spawning,
and `process::Command` compile and fail only at run time, so a build
alone finds none of them; the lane builds and runs (item F). The state
now:

- The CLI builds for the target as `kdlith-wasi`: 3.18 MB (3,181,789
  bytes) release with the size profile of the `wasi` action
  (`opt-level = "z"`, `lto`, `strip`, one codegen unit, `panic =
  "abort"`); the same build without the profile is 6.3 MB. 2.7 has the
  sizes by change.
- The shared fixture subset runs on it under Node's WASI with `/`
  preopened, and every scenario's stdout, stderr, exit code and files
  equal the native goldens byte for byte. The subset is every scenario
  but those the WASI build has no verb for (`gen`, codegen oracles) and
  those whose goldens pin an errno (`(os error N)`, which WASI numbers
  differently): 1358 of 1484. The scenarios under `wasi/` run through
  `scenarios.mjs` the same way, with `.` and `/` preopens and with none.
  Streams of a scenario with embedded sources are the native helper's
  run, which the WASI directory run must equal but for the sources
  digest, and its files are the WASI run's alone (the scenario copy is
  materialized afresh after the native helper's run). The exceptions to
  byte-for-byte are the three below.
- `--threads` falls back to the single-thread path on the target, and
  `gen` reports itself unavailable through the CLI's usage error.
- B5 and B13 (the working directory and shown paths): the launcher
  hands its directory over as `PWD`; the CLI stands in it where the
  guest can reach it, and the WASI host locates relative paths from it,
  else from the declared root, else from `.`.
- B7 and B8 are closed. `fmt` failed on `set_permissions` alone
  (`symlink_metadata`, `sync_all`, the write beside the file and
  `rename` all work under Node's WASI): the write path asks the
  platform's host backing for the file a link names
  (`HostFs::follow_link`, resolving the link's directory component by
  component as `locate` does) and skips the permission copy on WASI, so
  the formatted file keeps the mode `File::create` gave it, not the
  replaced file's (the first exception). Cache and snapshot state and
  `export --output` needed nothing but two fixes found by running the
  suite: the CLI stands in the launcher's `PWD`, and the context
  fingerprint hashed slot indices as `usize`, four bytes on `wasm32`,
  so a cache key differed from the native one.
- A link that leaves the tree and comes back into it is refused on WASI
  and followed natively (the second exception; decision 5).
- A trap (a Rust panic) ends the launcher with exit 101 and a message,
  as a native panic does; the launcher's own stderr line, `kdlith-wasi:
  the module trapped: ...`, follows the guest's output and has no native
  counterpart (the third exception). A module that cannot be loaded
  (missing or corrupt) is the launcher's failure, not a trap: its own
  message and exit 2.

The dependencies build for `wasm32-wasip1`: `regex`, `serde`,
`serde_json`, `sha2`, and `clap`. `rustix` is a dependency of
`kdlith-runtime` on Linux and Android only, where `StdFs` opens a
confined path without following a link (item A); the WASI build links
none of it. The fixture harness also uses it, and never targets
WASI. No `Instant`, `SystemTime`, `libc`, memory mapping, file
locking, or `rayon` occurs. `kdlith-schema-kdl` itself
uses no filesystem; only its build script does, on the host.

`canonical_dir` wraps `fs::canonicalize`. Besides the call sites in the
table, it is called in `locations.rs` when a directory source is
admitted and at five places in `sources.rs` (store and origin trees).
`kdlith-diagnostic`'s exit module uses `std::process::ExitCode`, which
is harmless on WASI.

| #   | Where                                                                                            | What it does                                                         | Why it blocks                                                              | Fix                                                                                  |
| --- | ------------------------------------------------------------------------------------------------ | -------------------------------------------------------------------- | -------------------------------------------------------------------------- | ------------------------------------------------------------------------------------ |
| B1  | `engine/src/locations.rs` (`canonicalize`, `canonical_dir`, several sites), `engine/src/sources.rs` | Resolve a location to a canonical path, then check `starts_with(root)` | `fs::canonicalize` is unsupported on `wasm32-wasip1`                       | Lexical normalisation, plus a per-tree backing whose `identity` and reads are confined (A) |
| B2  | `runtime/src/imports.rs` (`canonical`)                                                           | Canonicalises entry and import paths as invocation identity          | Same                                                                       | Identity comes from the backing's `identity` method, not from `canonicalize` at the call site (A) |
| B3  | `engine/src/data.rs` (restored record's asset place)                                             | `canonicalize(document)`                                             | Same                                                                       | Use the document's recorded place (A)                                                |
| B4  | `engine/src/data.rs`, `documents.rs`, `locations.rs`, `digest.rs`, `compile/mod.rs`              | Direct `fs::read`, `read_to_string`, `metadata`, `read_dir`          | Work under a preopen but bypass any in-memory source; `imports_own` probes the disk for an import's target | Route through the trait (A) |
| B5  | `engine/src/definition.rs` (`match_path`)                                                        | `env::current_dir()` to absolutise profile-match paths               | The WASI working directory depends on the preopens; results differ from native | Take the base as an input: the declared root (B)                                 |
| B6  | `engine/src/data.rs` (scoped threads with a channel), `cli/src/fmt.rs`                           | `--threads N` binding and parallel `fmt`                             | Spawning a thread fails on wasip1; `fmt` already falls back to one thread when `available_parallelism` errors, so the blocker is the scoped spawn | Gate on the wasm target family; fall back to the existing single-thread path |
| B7  | `cli/src/fmt.rs` (atomic write)                                                                  | `set_permissions`, `symlink_metadata`, `canonicalize`                | `set_permissions` and `canonicalize` are unsupported                       | Only on the CLI write path; skip the permission copy on WASI                         |
| B8  | `runtime/src/cache.rs`, `runtime/src/export.rs`                                                  | State directory, hidden part file plus `rename`, `read_dir`          | Functional under a preopen with the state directory mounted; no canonicalize | Keep; put behind the same trait so a host without a writable preopen uses a no-op or in-memory store |
| B9  | `codegen/src/{workspace,manifest}.rs`, `emit.rs`                                                 | `gen` writes crates and reads the tree                               | Not needed at runtime                                                      | Keep `std::fs`; build and test on the host only; no WASI product crate depends on `kdlith-codegen` |
| B10 | `pkg/rs/cli/build.rs`, `schema-kdl/build.rs`                                                     | `cli/build.rs` runs relmap and canonicalizes; `schema-kdl/build.rs` only copies the canonical schema into the output directory | Build scripts run on the host, so not a WASI blocker          | Document; consumers keep git or path pins                                            |
| B11 | `cli/src/lib.rs` (`args_os`)                                                                     | Command line                                                         | Works under WASI                                                           | None                                                                                 |
| B12 | `Rc`, `RefCell`, `OnceCell` throughout the engine                                                | Single-threaded design                                               | Fine for WASI; the engine's `Rc` design stays                              | None; the filesystem seam is `Send + Sync` because `--threads` reads on workers (A)  |
| B13 | `runtime/src/fs/preopen.rs` (`PreopenHost::locate`)                                            | Locates a path lexically from the working directory                  | Absolute paths under a `/` preopen lose their root in shown paths      | Locate from the declared root (B)                                                    |

The CLI also reads files in `resolve.rs`, `read.rs`, `vet.rs`,
`schema_hint.rs`, and lists a directory in `fmt.rs`; those join B4 on
the CLI side.

Cost, not blockers: `regex` with default (Unicode) features and `clap`
dominate size, and every process recompiles the schema (2.2). See 2.6
and G5.

### 2.6 Startup cost

A `vet data` of a small document under Node's WASI, release build, takes
about 120 ms wall time. The phases, in brief:

| Phase                                                       | Cost      |
| ----------------------------------------------------------- | --------- |
| Process floor (launcher, module instantiation)              | ~47 ms    |
| Compiling the bundled meta-schema, cold                     | ~33 ms    |
| of which the Complete-scope checks                          | ~10 ms    |
| Reading a domain schema through the typed reader            | ~14 ms    |
| Binding a small document                                    | ~1 ms     |

The remaining 20 to 25 ms is argument parsing, reading and writing,
and process exit.

On WASI the first execution of code dominates: the cost of a phase is
mostly its code running cold, so removing repeated work saves less than
that work's cold time. A repeat of the meta-schema compile cost about
7 ms on WASI and 2.2 ms natively, not 33 ms. A data reading (`vet
data`, `inspect data`) compiles the governing meta-schema once, and
passes it to the schema load and to the raw-use resolution; it was
compiled twice before.

Serialised definitions (`Definition` snapshots) are deferred; they are
not built. The first WASI measurement gave at most about 25 ms saved per
call; this record does not keep how that figure was derived. The `vet
data` time it is set against is 122 ms before the size work of 2.7 and
114 ms after it, each the median of 15 runs by the method 2.7 gives. A
snapshot would need `serde` on about a hundred engine types and a drift
check against the schema text, and would add a second source of truth.
Reconsider when a host measures a startup budget that the current cost
misses; decision 7 and G5 hold the entry.

### 2.7 Size of the WASI module

The module's size is tracked by the byte count the `wasi-fixtures` lane
prints first in its log (`kdlith-wasi.wasm: N bytes`, also `wc -c` of the
file `relmap run kdlith.wasi --with wasi` builds). The `vet data` time
is the median of 15 runs of a small schema and document under the
lane's launcher (`tests/tools/kdlith-wasi/kdlith-wasi.mjs`) on one
machine; the runs differ by a few milliseconds, so only a trend counts.

| Build                                                     | Bytes     | `vet data` |
| --------------------------------------------------------- | --------- | ---------- |
| Before: size profile, `regex` with default features       | 3,443,481 | 122 ms     |
| `regex` without its `perf` features                       | 3,183,038 | 119 ms     |
| and `panic = "abort"` in the size profile                 | 3,181,789 | 114 ms     |

Done:

- `regex` keeps `std` and `unicode` and drops the default `perf`
  features (`perf-dfa`, `perf-onepass`, `perf-backtrack`, `perf-inline`,
  `perf-literal`, `perf-cache`). They change only how fast a match runs,
  never which patterns compile or what they match, and the saving is 8%.
  The engine's patterns are small and run on short strings, and the
  `vet data` time did not rise.
- `panic = "abort"` saves about 1.2 kB. A panic already ends the module
  with a trap on `wasm32-wasip1`, and the launcher reports it as a native
  panic, so no behaviour changes; the size profile stays the build's only
  place for it.
- `opt-level = "z"`, `lto`, `strip` and one codegen unit were already in
  the profile.

Measured and not done:

- Dropping the Unicode features of `regex` (keeping only `unicode-case`
  and `unicode-perl`) would save a further 227 kB (7%), but it changes
  which patterns are accepted: `\p{...}` classes, scripts and ages stop
  compiling. The `regex` string format documents Rust `regex` syntax, so
  a schema may use them; the features stay.
- `clap` without its `color` feature saves 7.5 kB (0.2%) and changes the
  workspace's native binary too (forced colour), so it stays.

Not done:

- A `kdlith-wasi` without `clap` would need a second argument parser
  for nine verbs and their shared inputs, with the same usage text and
  error messages the fixtures pin. That is a rewrite of the CLI's front
  end, not a feature switch; the saving is not measured.
- `wasm-opt` is not a tool relmap's map provides, so no post-link pass
  was tried.

## 3. Item A: the source abstraction

Effort M. This is the foundation of the others.

**Problem.** Reads are scattered `std::fs` calls (B1 to B5, B8) behind
three concrete backings. Confinement relies on `canonicalize` plus
`starts_with`, which cannot exist on WASI, and an in-memory entry has no
home.

**Design.** A trait in `kdlith-runtime`, with the existing backings as
implementations. `05_workspace_architecture.md` gives the crate stack:
`kdlith-runtime` depends on `kdlith-model` and `kdlith-diagnostic`,
`kdlith-engine` depends on those two and on `kdlith-parse` and
`kdlith-runtime`, and `kdlith-schema-kdl` depends on the engine and the
runtime. Runtime sits below the engine, so the trait and `NormPath` live
in `kdlith-runtime` and are reachable from the engine and from
`kdlith-schema-kdl`. `Place` and the engine's `Home` stay
engine-private: they describe where a document sits in the engine's
terms and are built from the engine's existing source name and a
`NormPath`.

A backing is one instance per tree. Its methods take the tree-relative
`NormPath` only; the table from a source name to its tree stays in the
engine, origin and store trees included, which get a backing when they
are located on first use. Resolution is lexical on the normalised
relative path. The one remaining defence against escape through links
belongs to the backing.

```rust
// kdlith-runtime
pub trait SourceFs: Send + Sync {
    /// The bytes of a confined file; the caller bounds the size
    /// (MAX_DOCUMENT_BYTES), asking `size` first.
    fn read(&self, relative: &NormPath) -> Result<Vec<u8>, FsError>;
    fn kind(&self, relative: &NormPath) -> Result<EntryKind, FsError>;
    fn list(&self, relative: &NormPath) -> Result<Vec<DirEntry>, FsError>;
    /// Two paths with one identity are one document (a repeat, a
    /// cycle, a replay).
    fn identity(&self, relative: &NormPath) -> Result<PathBuf, FsError>;
    /// The host path a diagnostic may show; None for memory.
    fn display(&self, relative: &NormPath) -> Option<PathBuf> { None }
    /// The size in bytes, when known without reading.
    fn size(&self, relative: &NormPath) -> Option<u64> { None }
}

pub trait HostFs: Send + Sync {
    /// The real path of a host path, else it normalised lexically.
    fn locate(&self, path: &Path) -> Result<PathBuf, FsError>;
    /// The tree rooted at a directory `locate` gave.
    fn tree(&self, located: &Path) -> Arc<dyn SourceFs>;
    fn read_file(&self, path: &Path) -> Result<Vec<u8>, FsError>;
    fn read_file_prefix(&self, path: &Path, max: u64)
        -> Result<Vec<u8>, FsError>;
    fn file_kind(&self, path: &Path) -> Result<EntryKind, FsError>;
    fn file_size(&self, path: &Path) -> Option<u64>;
    /// The file a link names, else the path (default: the path).
    fn follow_link(&self, path: &Path) -> Result<PathBuf, FsError> { .. }
    /// Where a relative host path is read from (default: None).
    fn working_dir(&self) -> Option<PathBuf> { None }
}

pub struct StdFs;       // SourceFs: StdFs::new(root), canonicalizes
pub struct PreopenFs;   // SourceFs: PreopenFs::new(root), checks links
pub struct StdHost;     // HostFs of the native platform
pub struct PreopenHost; // HostFs of WASI: new(), at(base)
pub struct MemFs;       // both traits, over files held by key
```

**As built, this differs from the original plan.** The plan had one
trait, `SourceFs`, and `StdFs`, `PreopenFs` and `MemFs` as its three
implementations. Two traits shipped. `SourceFs` is one tree, addressed
by `NormPath` under its root, as planned, and `identity` returns a
`PathBuf`, not a separate `Identity` type. `HostFs` is the host side:
it locates the paths an invocation names (the project root, an entry,
a manifest, a directory source) and opens a located directory as a
tree, so a document that is not under any tree is read through it
(`read_file`, `read_file_prefix`, `file_kind`, `file_size`), as are
the link a write replaces (`follow_link`) and the working directory
(`working_dir`). `StdHost` and `PreopenHost` are the hosts for the
two platforms and hand out `StdFs` and `PreopenFs` trees; `MemFs`
implements both traits, holding its files as `Arc<[u8]>` by key, with
`at` for a tree over a held directory and `with_base` for the base a
relative host path is read from.

Both traits are `Send + Sync` and the engine holds each tree as an
`Arc<dyn SourceFs>` and the reading's host as an `Arc<dyn HostFs>`,
because `--threads` binds on workers that read documents
(`40_engine_contract.md`, item 19) and the seam is crossed there. The
engine's own `Rc` design stays; only the filesystem seam changes.

`SourceTree::Dir` and `SourceTree::Embedded` stay as public
constructors, since consumers use `SourceTree::embedded`; internally
each tree gets one backing. `ReadOptions` gains `with_fs`. The default
is `StdHost` on native and, when the target OS is WASI, a `PreopenHost`
that reads relative paths from the declared root when that root is
absolute (`ReadOptions::fs`, through `default_host_at`); a thread's
default host (a test seam) replaces either. `with_fs` takes an
`Arc<dyn HostFs>`.

**Identity.** `identity` replaces the canonical path that names an
invocation (B2). `StdFs` returns the canonical path, so two spellings
through a link stay one invocation, `IMP002` and `IMP003` and replay
are unchanged, and output is byte-identical. `MemFs` and `PreopenFs`
return a lexical key. `Invocation`'s public fields keep compiling where
they can: `path` holds the identity's path form, canonical on `StdFs`
and lexical elsewhere, and `shown` is unchanged (`$name/<path>`).

**Path confinement.** `NormPath::parse` rejects absolute paths,
backslashes, and any `..` that leaves the root, as the existing
`normalize` in `locations.rs` does. For links, `StdFs` canonicalises
and compares as today. `PreopenFs` resolves every link of a path
itself with `symlink_metadata` and `read_link`, both available on
wasip1, and refuses a resolution that leaves the tree with
`KDLITH-LOC002`. It does not rely on the host's sandbox: Node's WASI is
documented as not a security sandbox. Native and WASI output stay
byte-identical for every scenario but one holding a link that leaves
the tree and comes back into it (decision 5).

Each check is followed by an open, and what the open reaches is what
the guarantee covers:

- `StdFs` on Linux and Android opens the real path its check resolved
  without following a link. It walks that path from `/` one component
  at a time, each opened relative to the directory before it with
  `O_NOFOLLOW` (intermediate directories with `O_PATH`, which needs no
  permission beyond a lookup's search); a read or a listing opens the
  last component `O_RDONLY | O_NOFOLLOW`, as `std::fs` opens it, and a
  kind or a size stats it with `AT_SYMLINK_NOFOLLOW`. A real path holds
  no link, so on a tree nobody changes the operation reads and fails
  exactly as `std::fs` by that path does; a link that takes the place
  of any component between the check and the open (a time-of-check to
  time-of-use swap) is not followed, and the operation fails with
  `FsErrorKind::Outside`: `KDLITH-LOC002` where the path is being
  located (`kind`, `identity`), and the unreadable-source error
  `KDLITH-SRC001` carrying that message where a document is being read
  (`read_text`), "changed to a link while it was opened". The guarantee: no file reached through a link the
  check did not see is read, listed or stat'ed. Not guaranteed: that a
  directory renamed into the tree's path between the check and the
  open is the one checked; what is read is whatever is at the real
  path then, by its own name and inside the root. `identity` opens
  nothing and stays the check alone. The calls come from `rustix`
  (`openat`, `fstatat`, `getdents64`), a workspace dependency of
  `kdlith-runtime` on those targets only.
- `StdFs` on every other native target (macOS, the BSDs, Windows)
  opens by the real path after the check, following links: a link
  swapped into the path between the two is followed and can lead out
  of the tree. The race needs a writer inside the tree at the moment of
  the read.
- `PreopenFs` (WASI) hands the host the link-free path its resolution
  produced, and the host follows links on it: stable `std` on
  `wasm32-wasip1` has no `openat` and no `O_NOFOLLOW`, so the open is
  by path after the check and the same swap is followed. A preopen
  bounds what the host can reach, which makes the check redundant only
  for an escape past the preopen; the tree's root is usually below the
  preopen (the lane preopens `/`, and Node's WASI is not a sandbox), so
  inside the preopen the check is the only confinement and the race
  stays open there.
- `MemFs` has no links and no race.

**Diagnostics.** None new: `KDLITH-LOC001`, `LOC002`, and the
unreadable-source error stand.

**As built, this differs from the original plan.** The plan proposed a
note, `KDLITH-LOC011`, saying that confinement is lexical, to tell a
host that a link swapped in after the check is followed. It was never
registered, and no document promises it. On Linux and Android it was
replaced by the no-follow open above (`O_NOFOLLOW`, in
`pkg/rs/runtime/src/fs/std_fs.rs`), which closes the swap there and
reports it as `KDLITH-LOC002` when a path is located and
`KDLITH-SRC001` when a document is read. On every other target the race stays
documented in the list above, with no diagnostic.

**Acceptance.**

1. The whole fixture suite passes unchanged on native with `StdFs`.
2. The scenarios selected below, run with `MemFs` populated from each
   scenario's directory, give byte-identical stdout and stderr. A
   scenario is selected when everything it reads is a regular file
   under its own directory and it writes nothing; the store, cache,
   `fmt` write, directory-entry (`SRC001`), and real-link scenarios are
   excluded.
3. No `fs::canonicalize` remains in `engine` and `runtime` outside
   `StdFs`; a grep gate in the check enforces it.
4. `cargo build --target wasm32-wasip1 -p kdlith-engine -p
   kdlith-schema-kdl` passes. This is necessary, not sufficient: the
   calls that fail on wasip1 compile there, so the WASI lane's runs
   (item F) are the evidence.

## 4. Item B: in-memory documents anchored at a root

Effort S, after A.

**Problem.** `Source { shown, text }` has no home, so `import "frag.kdl"`
in an in-memory document fails (`KDLITH-LOC001`), and a host copies its
stdin beside the caller's tree to make imports work.

**Design.** `Source` gains an optional anchor, and `read_sources`
consults the filesystem backing for the imports of an anchored
document.

```rust
pub struct Source {
    pub shown: String,
    pub text: String,
    pub home: Option<SourceHome>,
}
pub enum SourceHome {
    /// Resolve relative imports as if the document sat at
    /// `dir/<shown name>` in the local source.
    LocalAt { dir: NormPath },
    /// As a file inside a named source.
    Named { source: String, dir: NormPath },
}
impl Source { pub fn at(self, home: SourceHome) -> Self; }
```

`ReadOptions::with_root` already names the local source. With
`SourceHome::LocalAt`, the in-memory text takes the `Place` a file there
would have, so relative, `/`-rooted, and `$name/` imports behave
identically, cycles and repeats use the same identity, and provenance
shows the anchored path. No temporary file is needed. The digest still
derives from the text. Without `home`, today's behaviour stands.

The base for `match_path` (B5) is the declared root, not the process's
working directory. A stdin document's size is bounded by
`MAX_DOCUMENT_BYTES` like a file's.

**Diagnostics.** `KDLITH-LOC012`: `home` names a directory that does not
exist in its source, checked once before reading. Imports reuse
`LOC001` and `LOC002`.

**As built.** `SourceHome` is `#[non_exhaustive]` and the anchor is
`Source::at(home)`; `dir` is a `NormPath` (re-exported by the engine).
The anchored document is placed at `dir/<last segment of shown>`, takes
the identity `SourceFs::identity` gives that path where the source holds a
file there (so an import of it is a cycle or a repeat), else the
directory's identity joined with the name, and selects its profile as a
file at that path in the root would. `LOC012` also covers a `dir` that
names a file, and a `Named` home whose source the reading does not
register is `LOC003` as for `$name/`. Every home is checked once, before
any document is read, each failure reported. An in-memory `Source` over
`MAX_DOCUMENT_BYTES` is `KDLITH-SRC003`. The CLI reads standard input for
an entry `-` on the data verbs: `ReadOptions::with_stdin(Source)` gives
the document the entry names (`STDIN_ENTRY`), `--stdin-name NAME` (default
`-`) names it and anchors it at `NAME`'s directory of the root, and
`--stdin-unanchored` leaves it with no home. B5: profile match paths take
their working directory from the reading's host (`HostFs::working_dir`,
`match_path_in`), not from the process; the native host keeps the real
working directory, because the declared root as the base would move a
relative entry of `--root sub` (`sub/x.kdl`) to `sub/sub/x.kdl`. B13: a
`PreopenHost` reads a relative path from the launcher's own directory
(`PWD`, where the guest can open it), else from the root the reading
declares when it is absolute, else from the emulated one. That is one
rule with two holders: the CLI's `run()` stands in `PWD` as the
process's working directory (`set_current_dir`, for every path the CLI
opens itself), and `PreopenHost` applies the same `PWD` to the paths it
locates, for a host program that does not go through `run()`. A WASI
launcher must therefore set `PWD` to the directory it preopens (or to a
directory below a preopen of `/`); without it, a relative host path
resolves from the declared root when that is absolute, which can differ
from the native run's working directory, and from the emulated `/`
otherwise.

**Acceptance.** A scenario reads a stdin-style `Source` anchored at a
fixture root and produces the same items, spans, and exit code as the
file entry. A negative control escapes the root with `..` (`LOC002`),
and another anchors at a missing directory (`LOC012`). A consumer's
temporary-copy workaround can then be deleted with its own fixtures
green. The same scenarios run under WASI with `PreopenFs` (item F).

## 5. Item C: importing another schema

Effort L.

**Problem.** A host schema must reuse a schema it does not own. Today
that is `KDLITH-DLC004`, and copying the files forks them.

**Design: a new schema-level `use` node,** distinct from `import`.
`import` keeps its meaning, "contribute to this schema"; `use` means
"refer to that schema".

```kdl
schema loam version="0" {
    use "github.com/ludvigalden/webprobe/schema/webprobe.kdl" as=webprobe version="0"
    // or, with a named source: use "$webprobe/webprobe.kdl" as=webprobe
    types {
        object Probe { field doc "webprobe.Document" }
    }
}
```

**Semantics.** The foreign schema compiles as its own `Definition`: its
own root name, version, profiles, and declarations. Its types are
visible to the importer only as `NS.Name` and are never merged into the
importer's declaration space, so a name clash is impossible. A foreign
type may appear in a field's type expression (typed reuse) or be the
target of a raw node (item D, the primary path).

**When a `use` resolves.** A `use` that some type expression references
(typed reuse) resolves when the schema compiles. A `use` referenced
only by raw nodes resolves only when validation is asked for: `vet`, or
a host that validates. `KDLITH-USE001` fires only when resolution is
required. A generated loader needs a foreign schema's text only for
typed reuse. The generated crate does not carry or load it: the
extern crate holds the used schema's types, not its text, so the
consumer supplies the text at run time (a source registration, a lock, or
an embedded tree), and it must be the text the extern crate was generated
from; the host's reader checks that (see the as-built list in 7.1).

**Qualified type names.** The type-expression grammar
(`pkg/rs/engine/src/type_expr.rs`, whose name characters are
`[A-Za-z0-9-]`) gains one form, `NS.Name`, with `.` as the separator.
`.` is not a type-name character, so the form clashes with no existing
name, and `as=` namespaces gate references, not type names, so they do
not clash either. Typed reuse in the first release covers foreign value
types: scalars, enums, and objects bound as values or properties. A
foreign type that carries node bindings, or whose texts hold references
to the foreign schema's declarations, is not usable by typed reuse; the
host uses a raw node. A type expression naming such a type is
`KDLITH-USE006`.

**Source path.** A module path `HOST/OWNER/REPO/PATH` is first
normalised lexically; a `PATH` whose `..` climbs above the repository
is `KDLITH-LOC002`. Its source is the repository's tree at a *source
path*: the `path=` of the `kdlith.lock` entry that matches it, when one
does; otherwise the directory `PATH` names before its final file
(`schema/webprobe.kdl` is `schema`, `a/b/c.kdl` is `a/b`, `x.kdl` is
the repository root). The root document is the rest of `PATH` under the
source path. On every layer the source path is the root of the used
schema's source, under the use's source name: `/` imports resolve
there, `..` and links may not leave it, and the digest covers exactly
that tree. That tree is `DIR/<source path>` for `--source REPO=DIR`
(DIR is the repository's checkout), `<dir>/REPO/<source path>` for a
`KDLITH_WORKSPACE_DIRS` directory, and the store tree for the lock,
which holds the origin at `path=`. A lock's `path=` must prefix `PATH`
by whole segments and cannot reach the file itself, so the lockless
default is the longest `path=` that could match; a lock entry with a
shorter `path=` (an ancestor directory) declares a wider source on all
three layers: its pin covers that wider tree and `/` imports resolve
from it. A used schema's own module-path uses follow the same rule
against the root's sources, workspace directories and lock.

**Resolution order.** The first hit wins; when none hits, the
diagnostic names every layer tried. An explicit `$name/...` use names a
source and has no layers: an unregistered source is `KDLITH-LOC003`, and
a store missing the tree is `LOC006`, as today. The layers apply to the
module-path form.

1. A host-provided source: `ReadOptions::with_source("webprobe", tree)`
   or `--source webprobe=DIR`, the `$webprobe/` form. On the
   module-path spelling DIR is the repository's checkout and the use's
   source path is joined under it; on `$name/` DIR is the source as
   written. This is the only
   layer a WASI host needs, since the host supplies the bytes. When the
   lock also pins the source's name, the host tree's digest at the
   entry's `path` is checked against the pin, on this spelling and on
   `$name/` alike (one registered tree serves both), and a difference is `KDLITH-LOC007`: the lock's
   digest is the reproducibility contract, so an embedded or WASI host
   gets integrity without a store, and a development checkout is
   substituted through an override (`LOC009`) or a workspace directory
   instead.
2. A list of workspace checkouts, `KDLITH_WORKSPACE_DIRS`
   (colon-separated), searched as `<dir>/<repo>/<source path>/<file>`
   for a module path `github.com/<owner>/<repo>/<path>`. Native only.
3. The store, through the lock file. kdlith never fetches; `kdlith
   sources plan` prints what to fetch and where.

**Lock file.** `kdlith.lock` is a `kdlith-sources` document, the
existing format, beside the schema's root document. It is read together
with a `--sources` manifest; a name declared in both is `KDLITH-LOC005`,
the duplicate-source code.

```kdl
sources {
    source webprobe {
        origin git="https://github.com/ludvigalden/webprobe" rev="<40 hex>" path="schema"
        pinned "sha256:..."
    }
}
```

A source name stays kebab-case, as `SourceName` in `sources.kdl`
requires. The module-path spelling
`github.com/<owner>/<repo>/<path>` resolves to the lock entry whose
origin `git` is that repository and whose `path` prefixes `<path>`; the
remainder is the path inside the source. In the example above,
`github.com/ludvigalden/webprobe/schema/webprobe.kdl` resolves to
`webprobe` and the file `webprobe.kdl`. Without a lock entry the same
use resolves to the same source, its source path defaulting to
`schema`, so the pin is the digest the workspace and `--source` layers
compute; a shorter `path=` declares a wider source on every layer. A
path that is normalised first (`..` staying inside the repository is
lexical) and still leaves its tree, by climbing out of the repository
or through a link, is `KDLITH-LOC002` on this spelling as on
`$name/`, never `USE001`: one code for one rejected construct. Any
`HOST/OWNER/REPO/PATH`
module path is accepted, not only GitHub's.

There is one lock, the root's. A used schema's own uses resolve against
the same sources, workspace directories and lock as the root's, and a
`kdlith.lock` inside a used tree is ignored, so the root's lock must
declare every module-path use in the closure.

This reuses the manifest, the store, and `LOC006`, `LOC007`, `LOC010`;
a pin that does not match the tree read is `LOC007` as today. The new
parts are `use` resolving through the lock and `kdlith sources lock`.
`sources lock` writes only the pin: the digest of the tree as read from
`origin/<key>` in the store. It never writes into the store. After
locking, `kdlith sources plan` names the pinned destination
`sha256/<digest>`, and the host places the tree there. Placing trees
is the host's part: a host provisions the store from the same lock by
the contract in 5.1, which states the layout, the digest, and the
placement protocol exactly enough to implement without kdlith's code.
relmap is to gain such a provisioning step, written to that contract;
until a host has one, whoever runs kdlith places the trees.

**Versioning.** A `use` states the foreign schema version it was
written against; `version=` is compared with the foreign root's
`version` and a mismatch is an error. `as=` is a free alias and is not
compared with the root name. Within a version, a foreign addition is
compatible and a removal is a version bump. The lock's digest is the
reproducibility contract. `kdlith vet schema --check-use` re-reads each
foreign schema and reports a changed digest as a warning carrying the
digest to pin.

**Foreign spans.** A foreign diagnostic keeps its own source name: the
shown path is `$webprobe/flow.kdl:12:5`. For a host-document error
inside an embedded subtree (item D), the primary label points at the
host document and a secondary note reads "in webprobe schema,
flow.kdl:12:5". The foreign namespace goes on the typed origin and on
that note; the provenance origin enum is not changed.

**Diagnostics.**

| Code            | Condition                                                                                        |
| --------------- | ------------------------------------------------------------------------------------------------ |
| `KDLITH-USE001` | A module-path `use` that resolution requires, where no layer yields a candidate (lists the layers) |
| `KDLITH-USE002` | The foreign root's `version` differs from the `use`'s `version=`                                 |
| `KDLITH-USE003` | A foreign type named without its namespace                                                       |
| `KDLITH-USE004` | A `use` cycle: schemas that use each other                                                       |
| `KDLITH-USE005` | `vet schema --check-use`: a foreign schema's digest differs from the pin (warning, `use-digest-drift`) |
| `KDLITH-USE006` | A type expression names a foreign type typed reuse cannot carry: one a foreign node binds (directly or through its fields), one whose texts hold the foreign schema's references, a generic one, or a `ref<>` to one |

No schema sets this code's severity (`registry.rs`), so the drift
warning has a code of its own. The `USE` area is new in
`pkg/rs/diagnostic/src/registry.rs` and needs an `AreaDefinition` there
(name, owner, scope); the current ceilings are `LOC010`, `IMP008`, and
`GEN009`.

**Meta-schema change.** A node `use` (`role=record`, type `SchemaUse`)
in `pkg/kdl/schemas/schema/documents.kdl`, beside `import`: a `use`
makes the reader do nothing, so like `document`, `locations` and
`layout` it is a record the compiler reads, and `Role` gains no member.
The other change is the `NS.Name` form in the `type-expression`
validator. Both regenerate
`kdlith-schema-kdl` (oracle scenario `codegen/gen-meta-schema-oracle`)
and follow `90_changing_the_meta_schema.md`. The change is additive and
the meta-schema stays `version="0"` (decision 1).

**Acceptance.** A schema using a foreign schema vets with the foreign
schema resolved by (a) a `$name` source, (b) a workspace directory, and
(c) lock plus store. Unresolved, mismatched-version, unqualified, and
cyclic negatives each fire their code, and a digest-drift check fires
`USE005` as a warning. A type reference `webprobe.Document` compiles.
The same vet runs under WASI through (a).

### 5.1 Store layout

This subsection is normative. It is the contract between kdlith, which
reads the store, and a provisioner (a host such as relmap) that fills
it from a `kdlith.lock`. A provisioner implements it from this text
alone; a difference between this text and kdlith is a bug, fixed in
kdlith and here together. The fixtures `schemas/vet/use-store-layout`,
`schemas/vet/use-store-layout-unpinned` and
`processing/sources/plan-store-layout` hold stores laid out by it.

**The store root.** The store is one directory, named to kdlith by
`--store DIR` on every verb that takes the source arguments
(`--sources`, `--lock`, `--source`), the `sources` verbs among them,
and by `ReadOptions::with_store` in the library. There is no environment
variable and no default: without a store every origin source is
`KDLITH-LOC006` ("no store is given") when a reading uses it. A
relative `DIR` is read from the working directory. The WASI build takes
the same flag; `DIR` must lie under a directory the launcher preopens.
A relative one is read from the launcher's `PWD` where the guest can
reach it (the launcher preopens `/` or a parent of `PWD`), else from
`--root` when that is absolute, else from wasi-libc's emulated `/`; a
provisioner driving the WASI build passes an absolute `DIR`. kdlith
only reads the store: it never creates, writes, renames, or deletes
anything in it, so the store may be read-only to kdlith.

**Two paths.** Each origin source of the lock (and of a `--sources`
manifest) has one path under the store, its *target*, `/`-separated:

- Pinned (`pinned "sha256:<hex>"`, `<hex>` 64 lowercase hex digits):
  `sha256/<hex>`, the pin without its `sha256:` prefix.
- Unpinned: `origin/<key>`, where `<key>` is the lowercase hex SHA-256
  of the UTF-8 text made of these lines, in this order, each ending in
  one `\n` (byte 0x0A), with no other bytes: `git=<git>`; then
  `path=<path>` only when `<path>` is not empty; then `rev=<rev>` only
  when the origin has `rev=`.

  - `<git>` is the `git=` value exactly as the lock writes it (the KDL
    string's decoded value): not normalised, so `https://host/o/r`,
    `https://host/o/r.git` and `https://host/o/r/` are three keys.
    Only module-path matching normalises `git`: it strips one leading
    `https://`, `http://` or `ssh://git@` (no other scheme), turns
    `git@HOST:` into `HOST/`, drops trailing `/` and then one `.git`,
    and lowercases the host; the key never does.
  - `<path>` is the `path=` value normalised: `.` and empty segments
    dropped, each `..` taking back the segment before it, segments
    joined by `/`. So `schema/`, `./schema` and `schema//` all hash as
    `schema`; an absent `path=`, `""` and `.` all name the repository
    root, and the `path=` line is left out. A `path=` that is absolute,
    holds a `\`, or climbs past the root is refused when the lock is
    read (`KDLITH-LOC005`), so it has no key. `git=` must be non-empty.
  - `<rev>` is the `rev=` value exactly as written: a branch or tag
    name is hashed as that name, never resolved to a commit first. A
    `rev=""` is present and writes `rev=\n`; an origin with no `rev=`
    writes no `rev=` line.

  A pinned entry's tree is read only at `sha256/<hex>` by a reading;
  `origin/<key>` still matters for it in two places: `kdlith sources
  lock` reads every entry at its `origin/<key>`, pinned ones included,
  and `kdlith vet schema --check-use` reads a pinned use's
  `origin/<key>` past the pin to report drift (`KDLITH-USE005`).

Worked example, the webprobe schema at a commit of its `main`:

```kdl
source webprobe {
    origin git="https://github.com/ludvigalden/webprobe" rev="cfb099c2c9da6f2a3c49dd619ef6f7fffd4aeef1" path="schema"
    pinned "sha256:744360ae5db0cc7f446f0dd0cea072ee86d93b0055eac69f4b244d05ac6ef9c3"
}
```

```sh
printf 'git=https://github.com/ludvigalden/webprobe\npath=schema\nrev=cfb099c2c9da6f2a3c49dd619ef6f7fffd4aeef1\n' | sha256sum
# a79d50211bcbc421070e380f042d14dd43b21e0eeb6b9017eb0c88d253d497c7
```

Unpinned, the tree goes at
`origin/a79d50211bcbc421070e380f042d14dd43b21e0eeb6b9017eb0c88d253d497c7`;
pinned as above, at
`sha256/744360ae5db0cc7f446f0dd0cea072ee86d93b0055eac69f4b244d05ac6ef9c3`.
Written `git="https://github.com/ludvigalden/webprobe.git"`, the same
origin keys to another directory. `kdlith sources plan` and `kdlith
sources lock` print these values for this entry, and the pin is the
digest below of the 15 blobs at `cfb099c2:schema`, taken raw.

**What a target holds.** The target is a directory holding the subtree
at the origin's `path` in the repository at `rev`, not the repository
root: the file `<path>/webprobe.kdl` of the repository is
`<target>/webprobe.kdl`. A used schema's root-relative import
(`import "/header.kdl"`) resolves from the target, so it reaches
`<path>/header.kdl` of the repository. Its content is the git tree
object at `<rev>:<path>`, written out:

- Each blob is a regular file whose bytes are the raw blob's bytes,
  as `git cat-file blob <oid>` prints them: no end-of-line
  conversion, no `ident` expansion, no smudge, LFS or other filter, no
  `export-subst`, and no file left out by `export-ignore`. A checkout
  and `git archive` both apply the tree's own `.gitattributes`
  whatever `core.autocrlf` says, so their bytes differ from the raw
  blobs whenever those attributes set `text`, `eol`, `ident`, `filter`
  or an `export-*` attribute; a provisioner writes the raw blobs. One
  way, for a non-empty `path` (paths with a tab, a newline or a `\`
  have no digest anyway; the loop's exit status is the pipeline's, so
  check it):

  ```sh
  git -c core.quotePath=false ls-tree -r "$rev" -- "$path/" |
    while IFS="$(printf '\t')" read -r meta p; do
      set -- $meta   # mode, type, oid
      case "$1 $2" in
        "160000 commit") continue ;;                  # a gitlink: left out
        "120000 blob") echo "link $p: no digest" >&2; exit 1 ;;
      esac
      mkdir -p "$target/$(dirname "${p#"$path"/}")"
      git cat-file blob "$3" >"$target/${p#"$path"/}"
    done
  ```

- Every blob is written, names beginning with `.` included (a
  `.gitattributes` under `path` counts). Nothing else is written: no
  `.git` directory, no marker, lock, or metadata file of the
  provisioner's. Any extra file changes the digest.
- File modes do not count: the executable bit is neither hashed nor
  needed. Directories count only through the files under them, so an
  empty directory is harmless and a submodule (a gitlink) contributes
  nothing; a provisioner leaves gitlinks out.
- A symbolic link or special file anywhere under the target leaves the
  tree with no digest: a pinned tree holding one is `KDLITH-LOC007`
  ("digests to no digest"), and `sources lock` refuses it
  (`KDLITH-LOC006`, "its tree has no digest"). A provisioner does not
  dereference a link blob into a file; it reports the origin as one
  kdlith cannot read. Likewise a path under the target that is not
  valid UTF-8, or that holds a newline or a `\`, leaves the tree with
  no digest, as a link does.
- The target itself is a real directory. (kdlith natively follows a
  link at the target itself; a provisioner does not rely on that.)

**The tree digest.** A pin is the canonical tree digest of the target:

1. List every regular file under the target, recursively, each by its
   path relative to the target, `/`-separated, with no leading `./`.
2. For each, one line: the lowercase hex SHA-256 of the file's bytes,
   two spaces, the path, `\n`.
3. Sort the lines by the bytes of their paths, ascending.
4. The digest is the SHA-256 of the concatenated lines, written
   `sha256:` and 64 lowercase hex digits. A tree with no files digests
   the empty input.

With coreutils, run in the target. The first command fails where
kdlith gives no digest (a link or special file, a name with a `\` or a
newline, a name that is not UTF-8); the pipeline after it skips such
entries silently, so it must not run alone:

```sh
bad=$(find . \( ! -type f ! -type d \) -o -name '*\\*' -o -name "$(printf '*\n*')" | head -n 1)
[ -z "$bad" ] && find . -print0 | iconv -f UTF-8 -t UTF-8 >/dev/null 2>&1 ||
  { echo 'the tree has no digest' >&2; exit 1; }
find . -type f -printf '%P\n' | LC_ALL=C sort |
  while IFS= read -r p; do printf '%s  %s\n' "$(sha256sum < "$p" | cut -d' ' -f1)" "$p"; done |
  sha256sum
```

kdlith is authoritative where an implementation disagrees: `kdlith
sources verify` re-hashes every target and prints the digest it finds,
and `kdlith sources lock` prints the digest of each tree at
`origin/<key>`.

**Placement protocol.**

1. A provisioner places a tree by writing it into a temporary sibling
   in the same parent directory (`sha256/` or `origin/`, so the rename
   stays on one filesystem), named so it can never be a target: a name
   beginning with `.`, such as `sha256/.tmp-<random>`. kdlith reads
   only the exact names `sha256/<hex>` and `origin/<key>` and never
   lists `sha256/` or `origin/`, so it never sees the sibling.
2. For a pinned entry it computes the digest of the temporary tree and
   renames it into place only when the digest equals the pin;
   otherwise it removes it and reports that the origin does not hold
   what the lock pins (what kdlith would report as `KDLITH-LOC007`).
3. It renames the temporary directory to the target in one `rename`.
   When the target exists already, a `sha256/<hex>` target is left as
   it is (its name is its content) and the temporary tree removed; an
   `origin/<key>` target whose `rev` is a commit is left too. Only an
   origin whose `rev` names something that moves (a branch, a tag,
   no `rev`) can need replacing: the provisioner renames the old
   target away to a temporary sibling, renames the new one in, then
   removes the old; a reading between the two renames sees no tree
   (`KDLITH-LOC006`) and is run again.
4. A tree is never modified in place. A reading digests a pinned tree
   on its first use of the source and then reads documents from it in
   separate reads, and kdlith takes no lock on the store, so a tree
   changing under a reading can pass the check and read other bytes.
   Removing a tree no lock names is the provisioner's call, and is
   done only when no kdlith run can be reading it.

**What kdlith does with a target.** A reading checks an origin source
the first time it uses it, once per run; sources it does not use are
not checked.

- No directory at the target, or no `--store`: `KDLITH-LOC006`, an
  error, its help naming the git, rev, path, and target to fetch into.
  `sources plan` shows `"materialised":false`; `sources verify` shows
  `"status":"absent"` and exits 1.
- A pinned target whose digest differs from the pin (or has none):
  `KDLITH-LOC007`, an error naming the pin, the target, and the digest
  found. kdlith neither repairs nor removes the tree; the remedy is to
  place it again. `sources verify` shows `"status":"mismatch"` with
  the digest found, or `"digest":null` when the tree has none, and
  exits 1.
- An unpinned target is read unchecked, and each one a reading uses is
  a `KDLITH-LOC010` note carrying its digest, the value to pin it by;
  a note never fails a run.

**The provisioning sequence.** What a provisioner such as relmap runs
for a schema whose root has a `kdlith.lock` beside it. The schema verbs
read the lock beside the schema's root document, but the `sources`
verbs look for `kdlith.lock` in `--root` (default the working
directory), so a provisioner always passes `--lock <lock>`:

1. Read the targets: `kdlith sources plan --lock <lock> --store <store>`
   prints one JSON object per line on stdout, one per origin, in source
   name order, with exactly these keys in this order:
   `{"source": NAME, "origin": {"git": GIT, "path": PATH, "rev": REV},
   "pinned": "sha256:<hex>" | false, "target": "sha256/<hex>" |
   "origin/<key>", "materialised": BOOL}`. In `origin`, `git` and
   `rev` are as written and `path` is normalised; `path` and `rev` are
   absent when the origin has none (an empty `path` stays `""`). The
   `target` is relative to the store. Diagnostics go to stderr; the
   exit is 0, 1 when the lock or manifest does not read, and 2
   (`KDLITH-CLI001`) with neither a lock nor `--sources`;
   `--warnings-as-errors` also fails it on an override's `KDLITH-LOC009`
   warning. A provisioner may compute
   the targets by the rules above instead; the two must agree.
2. For each line with `"materialised": false`: fetch `git` at `rev`,
   take the subtree at `path`, and place it at `<store>/<target>` by
   the placement protocol.
3. To pin unpinned entries: place each entry's tree at its
   `origin/<key>` (pinned entries included, since `sources lock` reads
   all of them), run `kdlith sources lock --lock <lock> --store
   <store>`, which replaces or inserts each entry's `pinned` (inserted
   after `origin`, on the same line for a one-line source); nothing
   else in the lock changes. It prints one line per origin
   (`{"source", "target", "pinned", "previous", "status"}`: `pinned`
   always the digest string, `previous` the old pin or `false`,
   `status` `"pinned"`, `"repinned"` or `"unchanged"`), then place each
   newly pinned tree at its `sha256/<hex>` as well: `sources lock`
   copies nothing into `sha256/`. Any entry missing at `origin/<key>`
   fails the whole lock with `KDLITH-LOC006`, and nothing is written.
4. Cross-check: `kdlith sources plan` again, every line
   `"materialised": true`; then `kdlith sources verify --lock <lock>
   --store <store>`, one line per origin (`{"source", "target",
   "pinned", "status": "verified" | "unpinned" | "mismatch" |
   "absent", "digest"}`), which exits 0 only when no target is absent
   or mismatched. `materialised` says only that a directory is at the
   target; `verify` is the digest check. An unpinned target kdlith
   cannot digest (a link, a special file, or a path that is not UTF-8
   or holds a `\` or a newline) shows `"status": "unpinned"` with
   `"digest": null` and does not fail `verify`; a provisioner treats
   a null digest as a failure.

## 6. Item D: raw subtrees

Effort M to L.

**Problem.** A host must embed a foreign document, in the foreign
syntax, and hand it on unmodified, with spans for diagnostics.

**Design, as built.** Raw is a node binding, not a processing role:
`Role` (`bindings.kdl`) names processing, and structure and role are
separate. The shape is the built-in field type `raw-kdl` and a `raw`
member of a node declaration that fills a field of that type from the
declaring node's own children block. The binder does not bind those
children; it records the text between the block's braces. A host field
filled from a named child is composed from a node declaration with a raw
member: the child node declares `raw`, and the parent binds that child
as usual (ruling A).

```kdl
node probe role=record parent=op {
    field name String arg=0
    raw flow {            // fills field `flow`: raw-kdl, or optional<raw-kdl>
        schema webprobe   // optional: a `use` namespace, validated by vet data
        profile strict    // optional: a profile the used schema declares
    }
}
```

`raw FIELD [TYPE]` names the field and optionally its inline type; on a
typed node the field's type comes from the node's object type. The type
is `raw-kdl`, or `optional<raw-kdl>` when the node may be written without
a block, and nothing else takes either (`KDLITH-SCH020`). The child that
selects how the used schema reads the text is `profile`, not `document`
(ruling B): a used schema's profile is the unit it already selects
document rules by. One declaration carries at most one raw member; its
arguments and properties bind as usual, and every construct that binds
or constrains its children is `KDLITH-RAW001`.

The value is `Value::Raw(Box<RawSubtree>)` in `kdlith-model` (boxed so
every other value stays small): `text: Arc<str>`, `source`, `span` (a
`Span`, offsets with lines and columns), the binding's `schema` and
`profile`, and `validated` (schema, version, digest), set only by a
validating reading. It holds no `Rc`, so it travels in `Item` across
threads. The text is sliced from the retained document text between the
pull parser's `Children` and `End` events, which the binder already
receives; the nodes inside are numbered (`Disposition::Pass`) but never
bound, and the reading path builds no lossless tree. The engine's typed
API exposes `RawKdl`, re-exported from the engine root:

```rust
pub struct RawKdl {
    pub text: Arc<str>,             // verbatim KDL between the braces
    pub span: Span,                 // in the host document
    pub origin: Origin,             // path: host document; namespace: the use namespace
    pub schema: Option<RawSchema>,  // namespace, schema, version, profile, digest, when validated
}
impl RawKdl {
    pub fn source(&self, home: Option<SourceHome>) -> Source;
    pub fn rebase(&self, record: DiagnosticRecord) -> DiagnosticRecord;
}
```

`span` is a `Span`, not a `ByteSpan`, because rebasing needs the start's
line and column; `origin.namespace` holds the binding's use namespace,
while the host document's own import namespace stays on the enclosing
item's origin (ruling D). A raw value read back from serialized form, a
cache line, has an empty host path: the limitation is accepted, since no
typed reading consumes deserialized items.

**Validation is asked for, never implied.** `ReadOptions::with_raw_validation(RawPolicy)`
(`Off` by default, `Require`, `AllowUnvalidated`) turns it on; `vet data`
sets `Require` under complete scope, `AllowUnvalidated` under
`--allow-unvalidated-raw`, and `Off` under `--scope local`. Every other
verb, typed readers and generated loaders keep the text unread. A `use`
only raw bindings name is untyped, so a schema load leaves it unresolved;
the host resolves it for the reading (`kdlith_schema_kdl::with_raw_uses`,
the same resolver a load runs) and passes the outcome as
`ReadOptions::with_raw_schema` or `with_raw_unavailable`. A use the
definition itself resolved (typed, or under `vet schema`) wins. At the
point bound items reach the caller's sink in document order (after any
worker threads merge), each raw value naming a namespace is read as an
unbased in-memory `Source` (item B) shown as the host document and
anchored at the place the reader gave the host document (a local
directory or a named source's; an unanchored host, `--stdin-unanchored`,
gives an unanchored slice, and so does an entry outside the project
root, whose ad hoc source of its own directory no in-memory document can
be anchored in), with the host's sources, root, lock and
store, under the binding's profile, and linked under complete scope. The
used schema compiles once per namespace; each subtree's profile is
checked against it on its own, an undeclared one being
`KDLITH-SCH006` at the text's span on every path. Each kept
record is then rebased: its offsets shift by the text's start, a position
on the text's first line continues the host line after the `{`, a later
line keeps its column (ruling E: a post-pass over records, not a based
`Source`, whose spans the link stage would re-locate against the slice).
Every kept record gains the note "in used schema NS, read as schema N
version V" with the used schema's root document. With no error kept, the
value records `validated` before it is delivered. A used schema that
cannot be had is `KDLITH-RAW003` at the text's span (`KDLITH-RAW004`, a
note, under `AllowUnvalidated`), carrying the first failure's message and
codes. A raw subtree inside a validated one stays text: the nested
reading does not validate recursively.

`export` writes the value as every value kind is written,
`{"kind":"raw","value":{"text":…,"source":…,"span":…}}`, with `schema`,
`profile` and `validated` where present (ruling C).
`kdlith fmt` with a schema lays out a raw-bound node's header canonically
and copies each of its children blocks, real or slashdashed, from `{` to
`}` byte for byte (decision 6, ruling F; `43_formatter_contract.md`).

**Raw subtree compared with regenerating the foreign types.**

| | Raw node plus imported schema (primary) | Regenerate the foreign types in the host's crate |
| - | -- | -- |
| Duplication | None; the host stores text and the foreign reader reads it | A second copy of the foreign generated crate, drifting from the real one |
| Drift | Pinned by the lock digest; one reader is authoritative | Two generators, two versions, silent skew |
| Typed access in the host | None, deliberately; the host forwards | Full, though rarely needed |
| Vet quality | The same schema validates; diagnostics rebased | The same |
| WASI size | The foreign `Definition` compiles at vet only | Larger always |
| Cost to build | A node binding, a nested reader, span rebasing | Nothing new, but it needs C's namespaces anyway |

Typed reuse, a field of foreign value type, stays allowed by item C for
the few places a host must read foreign values. It generates as a
reference to the foreign crate (item E), never as a regenerated copy.

**Diagnostics.**

| Code            | Condition                                                                         |
| --------------- | --------------------------------------------------------------------------------- |
| `KDLITH-RAW001` | A raw-bound node that also binds or constrains its children                       |
| `KDLITH-RAW002` | `schema` names no `use` namespace                                                 |
| `KDLITH-RAW003` | The used schema is unavailable when `vet data` validates (error)                  |
| `KDLITH-RAW004` | The used schema is unavailable under `--allow-unvalidated-raw` (note)             |

No schema sets their severity, so the error and its note are two
codes, each with its own fixture. The `RAW` area is new in
`registry.rs` and needs an `AreaDefinition` (name, owner, scope).

**Meta-schema change.** `Role` is untouched. The `raw` node-binding
member, the built-in type name `raw-kdl`, and the `schema` and
`profile` children move the canonical digest and the oracle; they
regenerate `kdlith-schema-kdl` and follow `90_changing_the_meta_schema.md`.
The change is additive (decision 1).

**Acceptance.** The roundtrip is byte-identical. A deliberate error in
the embedded document is reported at its host line and column with its
own code and the foreign schema named. Each `RAW` code has a negative.
`fmt` of a host document containing a raw subtree leaves the slice
unchanged, including when its parent's indentation changes.

## 7. Items E, F, and G

### 7.1 Item E: code generation with imported schemas

Effort M. Built as specified below; the rulings made while building it
follow the design.

**Problem.** `gen schema` for a host must not duplicate a foreign
schema's generated types, and generated crate versions must stay
coherent.

**Design.**

- **Raw nodes need no foreign Rust types.** The field is `RawKdl`. This
  covers the primary need and makes the generated crate independent of
  the foreign crate.
- **Typed foreign reuse** (item C) generates an extern reference.
  `gen schema --extern webprobe=webprobe-kdl` maps the namespace to an
  existing generated crate. The host crate emits a `pub use` of each
  reused foreign type and depends on the foreign crate. `gen` checks
  that the extern crate's `kdlith-manifest` records the same definition,
  version and digest, and otherwise refuses (`KDLITH-GEN010`). Inline
  regeneration of a foreign schema is a documented non-goal.
- **Version coherence.** `--crate-version` sets the generated crate's
  version: a literal, or `workspace` for `version.workspace = true`.
  With no flag the bytes are unchanged, so no existing generated crate
  drifts, and kdlith reads no TOML (it links no TOML library,
  `42_generated_crate_contract.md`). `gen --check` stays blind to the
  generator version alone. The manifest records each reused schema as a
  provenance line, `#@ use webprobe version="0" digest="sha256:..."`,
  so `gen --check` fails when a used schema's digest changed.
- **One kdlith revision.** The engine types inside a generated crate
  come from `kdlith-engine`. A consumer that links several generated
  crates into one binary pins one kdlith revision for all of them, since
  the engine types must be the same crate (decision 8).

**Diagnostics.** `KDLITH-GEN010`: extern crate records a different
definition (name, version or digest, or no digest). `KDLITH-GEN011`:
extern crate not found; `--extern NS=CRATE` names a crate among the
`--kdlith-workspace` members or, with `--extern-path NS=DIR`, a crate
directory, and neither finding it is `GEN011`. `KDLITH-GEN012`: a typed
`use` with no `--extern`.

**Acceptance.** `gen --check` is clean on each generated crate. A
changed foreign schema makes the host's check fail until the host is
regenerated and re-pinned. The generated host crate builds with and
without the foreign crate present when only raw nodes are used.

**As built.**

- The flags are `--extern NS=CRATE` and `--extern-path NS=DIR`
  (repeatable, the second only beside the first for its namespace),
  `--crate-version VER` and `--record-digest`, on `gen schema` (the last
  two on both forms). The refusals are `KDLITH-GEN010`/`GEN011` through
  the codegen library's rejected-definition error, so they print as
  every diagnostic does.
- The extern crate's definition is compared by the compiled
  definition's own digest, not the used schema's tree digest: the tree
  digest of a schema generated from a file has no tree to name, while
  the definition digest is what a used schema and the crate generated
  from it both compute. The crate carries it only when generated with
  `--record-digest` (`#@ digest "…"` after the definition line), so that
  no existing manifest moves. The `#@ use` line records the tree
  digest, as the design says, because that is what a lock pins.
- The workspace members are the directories beside `--out`, matched by
  the package name in their `Cargo.toml`: kdlith reads no workspace
  manifest, so it cannot expand a `members` list.
- A default of the workspace's own version needs a reader of the
  workspace manifest, which kdlith has none of and which would also
  change every `--kdlith-workspace` crate already generated. The
  spelling `--crate-version workspace` writes `version.workspace = true`
  instead, so no crate carries a hand-set version and nothing moves
  until a consumer asks.
- Only a typed use reaches the extern machinery: a schema whose uses are
  raw-only or untyped generates as if they were absent, whatever
  `--extern` says, and a typed use is `KDLITH-GEN012` without one.
- The generated reader's conformance check names a reused type by its
  own name; the declared side renders it unqualified for that
  comparison, and the host's definition keeps `probe.Viewport`.
- The host crate pins each typed use's namespace and the definition
  digest it was generated against (the `uses` of its `DECLARATIONS`,
  emitted only when there are extern crates), and `reader()` compares it
  with the digest of the used schema resolved at run time: a mismatch is
  `KDLITH-GEN003` up front, naming the use and both digests. The
  conformance comparison itself is by own name, so generation refuses a
  reused type whose own name is also a declared type's or the own name of
  a type from another extern crate (`KDLITH-GEN014`: the reader
  could not tell the two apart, though the aliases keep the Rust names
  apart). The same type of the same extern crate reached through two
  namespaces is one Rust type and is not refused.
- Two namespaces for one used schema (`as=one`, `as=two`) name one
  crate: the manifest has one dependency line per package, and one crate
  located two ways by the flags (one `--extern-path` and none, or two
  different paths) is a usage error decided in `settings_of` before
  anything is read (exit 2, `KDLITH-CLI001`). The `--extern-path` and
  `--kdlith-path` strings are TOML-escaped in the manifest, and the
  crate of an `--extern` is checked as a package name like `--crate`. An
  `--extern` whose namespace no `use` declares warns on standard error;
  one for a raw-only use is silent.
- `--crate-version workspace` without `--kdlith-workspace` is a usage
  error (exit 2, `KDLITH-CLI001`).
- The `#@ use` digest covers the used source tree as a whole, so an
  unrelated file added to it moves the digest and `gen --check` reports
  the manifest changed, though no type did. A used schema's own `use`
  lines are summarized by path and version, not by content, so its
  definition digest does not move when a schema it uses changes; the
  manifest and the reader therefore also record each used schema's own
  typed uses, transitively, by their path (`#@ use p.q …`, `("p.q",
  digest)`), and the extern crate's manifest must record their version
  and definition digest as they resolve now (`KDLITH-GEN010`; every
  `#@ use` line carries `definition="…"` beside the tree digest for
  this). The host names a transitively used
  schema's types only through the used schema's crate, so it needs no
  `--extern` for them (`42_generated_crate_contract.md`, "Transitive
  uses").
- A reused type inside an inline union is not supported: the union's
  members must be disjoint by value shape, which a foreign type's is
  not known as here, so generation fails closed (`KDLITH-GEN013`).
- One crate located two ways is `KDLITH-CLI001` at the CLI and
  `KDLITH-GEN015` from the library; an `--extern` for a transitive use
  whose crate the use above does not depend on is `KDLITH-GEN015` too.

### 7.2 Item F: the WASI build lane

Effort S to M. It starts as soon as A lands. The lane builds and runs a
smoke scenario under Node's WASI from the start, because on
`wasm32-wasip1` `canonicalize`, `set_permissions`, thread spawning, and
`Command` compile and fail at run time, so a compile-only lane finds
nothing. B and the gate items follow.

**Design.** The repository's `map/run.kdl` gains a build action for the
target, in the shape of ctxmod's WASI lane, and a test action that runs
the result:

```kdl
action wasi kind=build tool=rust.cargo {
    about "Builds the kdlith reading crates for wasm32-wasip1"
    on repo
    exclusive "cargo-build-dir"
    label "wasi"
    option target about="The target the build is for" fixed="wasm32-wasip1"
    run "cargo" "build" "--locked" "--release" "--message-format=json" \
        "--target" "{option.target}" "-p" "kdlith-wasi" {
        ok 0
        findings 101
        parse rust.diagnostics
        capture key="target.name" value="executable" {
            where "reason" equals="compiler-artifact"
            where "executable" exists=#true
        }
    }
}
action wasi-fixtures kind=test tool=node.node {
    about "Runs the WASI scenarios under Node's WASI"
    on repo
    run "tests/tools/kdlith-wasi/run.sh" "{capture.wasi.kdlith-wasi}" \
            "{capture.bins.kdlith-fixtures}" "tests/fixtures/wasi" "-Z" \
            "unstable-options" "--format" "json" {
        ok 0
        findings 1 101
        parse rust.libtest-json path="tests/fixtures/{name}"
    }
    needs kdlith.bins kdlith.wasi
}
```

- `kdlith-cli` builds for `wasm32-wasip1` with code generation (and the
  threaded `fmt` path) behind a default cargo feature. There is no
  second front end: `tools/kdlith-wasi` is the CLI with that feature
  off, a WASI command with `vet schema|data`, `read`, and `export` over
  `PreopenFs` and a stdin entry (item B). It has no `gen`, no threaded
  `fmt`, and no `kdlith-codegen`. `clap` stays, since it builds for
  WASI; its size is a G5 concern. One front end is what makes
  byte-identical output achievable. The crate is what the fixture lane
  drives and a reference for a host's own WASI entry.
- The launcher script under `tests/tools/kdlith-wasi/` is given the
  captured `.wasm`, the harness binary, and the scenario directory, and
  runs the harness against the module under Node's WASI, as ctxmod's
  WASI lane does. It runs a subset of `tests/fixtures/processing` and
  the scenarios under `tests/fixtures/wasi/`. Native and WASI output
  are byte-identical for the shared scenarios.
- The `wasm32-wasip1` target and the WASI runtime come from the map's
  tool provisioning; nothing installs in a session.

**Gate.** A grep gate forbids new `canonicalize`, thread spawning
(`thread::spawn`, `thread::scope`), and `process::Command` in the WASI
crates' dependency closure. It does not forbid `std::process`
wholesale: `ExitCode` is harmless on WASI and the diagnostic crate
uses it.

**Acceptance.** The `wasi` build and `wasi-fixtures` actions pass on a
clean checkout.

### 7.3 Item G: further needs

**G1. Large documents** (S). The engine already streams (`--lazy`, a
reading keeps nothing it was not asked to keep) and bounds documents at
`MAX_DOCUMENT_BYTES`, 16 MiB. Nothing to build. The WASI lane checks
that the bound holds for stdin too and that a 16 MiB fixture stays within
typical WASI memory limits.

**G1 measured** (2026-12-09, commit `62769222`, the `git rev-parse --short
HEAD` of the tree measured). Peak memory and wall time of `vet data`
(file and stdin) on the three large-input fixtures' inputs and on a
realistic 16 MiB document: 729,443 `part`/`stamp` pairs (1,458,886
records), padded to the limit with one comment line, under the
`large-input` schema. Each cell is the median of 3 runs.

| Case | Input | Native, dev build: wall / peak RSS | Native, release build: wall / peak RSS | WASI: wall / node peak RSS / wasm memory | Exit |
| --- | --- | --- | --- | --- | --- |
| at-limit, stdin | 16,777,216 B | 0.73 s / 66.7 MiB | 0.10 s / 58.8 MiB | 0.43 s / 147.0 MiB / 82.1 MiB | 0 |
| at-limit, file | 16,777,216 B | 0.67 s / 34.8 MiB | 0.07 s / 26.8 MiB | 0.38 s / 109.7 MiB / 19.1 MiB | 0 |
| realistic, stdin | 16,777,216 B | 41.0 s / 72.3 MiB | 3.12 s / 64.4 MiB | 7.09 s / 152.9 MiB / 82.1 MiB | 0 |
| realistic, file | 16,777,216 B | 34.3 s / 40.4 MiB | 3.38 s / 32.5 MiB | 7.14 s / 114.2 MiB / 34.1 MiB | 0 |
| over-limit, file (`KDLITH-SRC003`) | 16,777,217 B | 0.03 s / 18.9 MiB | 0.03 s / 12.3 MiB | 0.26 s / 86.5 MiB / 3.2 MiB | 1 |
| over-limit, stdin (`KDLITH-SRC003`) | 16,777,217 B | 0.04 s / 34.7 MiB | 0.06 s / 26.8 MiB | 0.33 s / 141.8 MiB / 66.1 MiB | 1 |
| 256 MiB, stdin (`KDLITH-SRC003`), 2 runs | 268,435,456 B | not run | 0.03 s / 26.7 MiB | 0.63 s / 131–143 MiB / 66.1 MiB | 1 |
| `--version` (Node and process baseline) | - | 0.004 s / 12.3 MiB | 0.003 s / 12.3 MiB | 0.10 s / 63.6 MiB / 2.0 MiB | 0 |

The three large-input cases match their committed goldens, natively
and under WASI; exit codes and output were identical across the runs.
The native dev build is cargo's default (`opt-level` 0, the workspace
sets no profile). The WASI module is the `kdlith.wasi` build
(`opt-level = "z"`, LTO, one codegen unit, `panic = "abort"`, stripped,
3,221,551 bytes), a size build, so the WASI-to-release time ratio
(about 2x on the realistic document) is indicative only.

*Method.* Inputs follow the fixtures' generators: standard input or a
file of `//` followed by 1021 `a` and a newline, repeated (1024 bytes
a line), 16,777,216 bytes for at-limit and 16,777,217 for the
over-limit cases; the realistic document is generated the same way for
its padding. Native commands: `kdlith vet data --schema schema.kdl -`
(stdin, redirected from the input) and `kdlith vet data --schema
schema.kdl <file>`, run in a directory holding the schema and the
input. WASI commands: the same arguments after `node --no-warnings
kdlith-wasi.mjs kdlith-wasi.wasm`, Node being relmap's pinned 26.13.1.
Each run is a fresh process started by a small Python 3 script that
times the child with `time.perf_counter()` and reads its peak resident
set with `resource.getrusage(resource.RUSAGE_CHILDREN).ru_maxrss` (KiB
on Linux), one child per process so the figure is that run's alone; it
records the exit code and the output hashes too. WASI linear memory is
the wasm memory's `byteLength` after the run, read from a copy of the
launcher that writes it to a side file; memory only grows, so it is the
high-water mark. The machine had 4 cores (`nproc`) on x86_64 Linux. The
256 MiB row is the bound test: comment lines on standard input, refused
at the same memory as the 16 MiB-plus-one case, so the reader stops at
the bound rather than reading the whole input.

*Verdict.* The promise holds, with no code change. The bound refuses a
document on standard input as it does a file, and it stops reading there.
A 16 MiB document peaks at 82.1 MiB of WASI linear memory on standard
input (34.1 MiB as a file), about 2% of the 4 GiB wasm32 address space,
which is the figure compared against; a WASI host with a lower memory
cap must allow at least 82 MiB for a 16 MiB document on standard input,
plus Node's own baseline when it runs under Node (about 64 MiB). The
standard-input path holds more linear memory than the file path; why
is not profiled.

*Gap.* No native fixture runs the byte-size refusal: the size arm is a
declared elision in `tests/fixtures/COVERAGE.md`, and the WASI lane's
`wasi/large-input` cases (`at-limit`, `file-over-limit`,
`stdin-over-limit`) are the only fixtures that exercise it. The native
binary matches their goldens when run by hand, as above.

**G2. Semantic scalar types** (M). The string type has patterns,
`format` (`kebab-case`, `camel-case`, `lower-snake`, `upper-snake`,
`uuid`, `zero-padded`), and length bounds; numbers have bounds. A host
wants named semantic types: `duration`, `byte-size`, `url`,
`http-method`, `glob`, `regex`, `timestamp`, `selector`. Each joins
`StringFormat` as a format name with a precise grammar, for example
`string Url { format url }`. A new `StringFormat` member is a
meta-schema change (`types.kdl`) and follows
`90_changing_the_meta_schema.md`; the grammars themselves are
implemented in Rust.
Integers with bounds (`integer Port { min 1 max 65535 }`) need no new
mechanism. Each new format ships its grammar, a positive, and negative
fixtures; a value failing its format raises the code the existing
formats raise, and no new code is added. Built: the eight formats are
in `20_mechanisms_types.md` and their grammars in the authoring
package's `types.md`; a value that breaks one is `KDLITH-BND003`, with
the broken rule as a note.

**G3. Unions and references between nodes** (no new work). Unions
(`variant`) and symbolic references with namespaces, qualification
policies, and link-time resolution exist. A host-shaped fixture, a
pipeline referring to ops and fetchers, confirms that
`explicit-or-context` suits the scoping.

Finding. With every loam declaration under a namespace,
`explicit-or-context` is deterministic: a bare name takes the namespace
in force where it is written, a `namespace/name` spelling pins it, and
nothing falls back across namespaces. `KDLITH-REF003` arises only from a
holder written with no namespace in force. A context-bound field cannot
be optional: a declaration written before any namespace is
`KDLITH-CTX001`, and with the field typed `optional<String>` it is still
`KDLITH-BND004`. The fixture therefore keeps `run` global, which makes
`run` names one global domain: two namespaces cannot both declare
`run "nightly"` (`KDLITH-REF002`). Kinds are separated by lookup
domains, so a reference to a name of another kind (an op named where a
run is expected) is a plain `KDLITH-REF001`. The fixtures are
`processing/loam/`.

**G4. JSON projection of a type** (M). Built as `kdlith export schema
--schema FILE --type NAME [--format json-schema]`, backed by the engine's
`Definition::json_schema(type_name)`; the mapping, the verb's grammar,
and the decisions are `45_json_schema_projection.md`. `read data --as
json` was left out of the item.

**G5. Startup and size on WASI** (M). (i) Every process recompiles the
schema. A serialised `Definition` (a verb proposed as `kdlith schema
snapshot`, and `Definition::from_snapshot`) built by `gen`, with a digest guard so
a stale snapshot is detected, would remove that cost. It is deferred
and not built. The first WASI measurement (2.6, phases; 2.7, `vet data`
at 114 ms, median of 15 runs) gives at most about 25 ms saved per call,
a figure whose derivation this record does not keep. That is little
beside the `serde` on about a hundred engine types, the drift check and
the second source of truth beside the schema text that a snapshot costs
(decision 7). It is reopened when a host measures a startup budget the
current cost misses, with that measurement and its method recorded
here. The duplicate meta-schema compile within one invocation is
already removed. (ii) Size:
build `regex` without default features where the pattern grammar
allows, keep `clap` out of the WASI product, build with size
optimisation and `wasm-opt` in the lane, and track the `.wasm` size as a
number the lane reports. (iii) The `Rc`-based engine is fine on wasip1.

## 8. Decisions

These settle the questions the design left open. Each follows the
recommendation made when the work was planned, where one was made, and
stays open to revision through review of this record.

1. **`use` is a new schema-level node, distinct from `import`.** It is
   an additive meta-schema change, and the meta-schema stays
   `version="0"`: layout rules and prose and verbatim text were added in
   version 0 the same way. The two nodes mean different things
   (contribute versus refer), and a flag on `import` would blur that.
2. **kdlith never fetches.** It reads what a host placed; `kdlith
   sources plan` says what to fetch and `kdlith sources lock` writes the
   pin. Fetching needs a network and credentials, which a WASI reader
   must not assume.
3. **The lock is `kdlith.lock`,** a `kdlith-sources` document beside the
   schema's root document. A host provisions the store from it by the
   contract in 5.1 (relmap is to do so). It is the one lock, not a
   second one in `map/`, so a pin has one source of truth.
4. **Named sources (`$name/...`) are the contract.** The module-path
   spelling `github.com/<owner>/<repo>/<path>` is sugar resolving to
   the lock entry whose origin is that repository and whose `path`
   prefixes `<path>`, and `KDLITH_WORKSPACE_DIRS` lookup is native only.
   A WASI host supplies bytes under a name; a second naming scheme
   would have no meaning there.
5. **WASI link confinement.** `PreopenFs` resolves every link itself,
   component by component with `symlink_metadata` and `read_link`, and
   hands the host a path that holds no link; a path whose resolution
   leaves the tree (an absolute target, a `..` past the root) is refused
   with `KDLITH-LOC002`, unless the host would find nothing there or
   loop, which it reports as a native reading does. It does not rely on
   the host's sandbox, which Node's WASI documents as not a security
   sandbox, since documents may be authored by an untrusted agent. One
   shape reads differently: a link that leaves the tree and comes back
   into it (`x -> ../tree/file.kdl`) is refused on WASI, where a native
   reading, comparing real paths, follows it. The resolution and the
   open are two steps, and the host follows a link on the open: a link
   swapped in between them is followed, inside the preopen (item A,
   path confinement).
6. **`kdlith fmt` with a schema lays out a raw-bound node's header
   canonically and copies its children block from `{` to `}` byte for
   byte.** The header (name, entries, their order and line breaks) is
   laid out as any node's; the block's lines are never reindented, even
   when the node's indentation changes, and a `//` comment after the
   last entry stays in the header rather than moving onto the `{` line.
   That keeps the text safe for hashing and pass-through, and
   reformatting it would need the used schema's layout loaded.
   Schema-less `fmt` cannot know a node is raw and is not covered.
7. **Serialised definitions (G5) are deferred, and built only when a
   host's measured startup budget justifies them; the first WASI
   measurement (2.6 for the phases; 2.7 for 114 ms, median of 15 runs:
   at most about 25 ms saved per call) did not.** They add a second source of truth
   beside the schema text, which the digest guard only mitigates.
8. **Typed foreign reuse ships through `gen --extern` (E), but raw
   subtrees are the primary path.** Consumers that link several
   generated crates pin one kdlith revision, since the engine types must
   be one crate.
9. **The WASI `std` behaviours are verified by the build lane's runs,**
   and the blocker table in 2.5 follows its output rather than the
   documentation it was surveyed from.

## 9. Sequencing and milestones

1. **A**, with a WASI lane that builds and runs a smoke scenario wired
   beside it. The lane fails until B1 to B5 land, which is how the real
   blocker list is found early.
2. **B and the blockers.** B needs A's `Place`. It lets a host drop its
   stdin temporary copy and lets another tool's WASI path for
   canonicalising paths rest on kdlith once it takes the new revision.
3. **The WASI fixture lane**, after B, since it needs the stdin entry.
4. **C**, then **D**, then **E**. C blocks D's validation; D without
   validation can ship earlier as a pure binder feature. E depends on C.
5. **G.** G2 and G4 are independent and can run beside C to E. G5 waits
   for the first WASI measurement.

kdlith releases one version per milestone, so consumers adopt one
revision together. Every consumer pins kdlith by revision, and consumers
that link crates generated from different schemas into one binary must
pin the same one.

## 10. Fixture specification

Each change lands the scenarios below with its code, following the
coverage rule in `90_changing_the_meta_schema.md`: one positive per
mechanism, one negative per new code, recorded in
`tests/fixtures/COVERAGE.md`. Every new code's negative lands under
`tests/fixtures/invalid/` (`10_meta_schema_files.md`), except codegen
and CLI codes, which follow their existing directories. A scenario that
only the WASI lane runs lives under `tests/fixtures/wasi/`, never under
`processing/`. Names are proposals; a scenario follows the layout of its
neighbours.

### A. Source abstraction

- `processing/fs/memfs-suite`: the selected scenarios (acceptance 2:
  regular files only, nothing written, no store, cache, `fmt` write,
  directory-entry, or real-link scenario) run with `MemFs` populated
  from each scenario's directory give byte-identical stdout and stderr
  to `StdFs`.
- `processing/fs/identity-named`: a cycle and a repeat across a named
  source are diagnosed by the backing's identity, with the same shown
  spelling as before.
- Unit tests of `StdFs` and `PreopenFs` in `kdlith-runtime` (a committed
  fixture cannot plant a link, per `COVERAGE.md` "Source imports"): a
  link whose target is absolute, and one containing `..`, are refused
  with `KDLITH-LOC002`; two spellings through an in-tree link are one
  identity on `StdFs`.

### B. Anchored in-memory documents

- `processing/import/stdin-anchored`: a stdin source anchored at the
  root yields the items, spans, and exit code of the file entry.
- `processing/import/stdin-anchored-relative`: a relative import of an
  anchored document resolves beside its home directory.
- `processing/import/stdin-anchored-rooted`: a `/`-rooted import
  resolves against the source root.
- `processing/import/stdin-anchored-named`: a `$name/` import resolves
  from an anchored document.
- `processing/import/stdin-anchored-cycle`: a cycle back to the
  anchored document is `IMP002`, with provenance naming the anchored
  path.
- `processing/import/stdin-escape` (negative): `..` leaving the root is
  `KDLITH-LOC002`.
- `invalid/data/stdin-home-missing` (negative): a home directory
  absent from its source is `KDLITH-LOC012`.
- `processing/import/stdin-unanchored`: without a home, an import
  inside the document still fails closed with `KDLITH-LOC001`.

### F. WASI lane

- `wasi/smoke`: a vet and a read of a small document under Node's WASI,
  the lane's first scenario.
- `wasi/shared-processing`: the shared subset of the processing
  scenarios, with native and WASI output compared byte for byte.
- `wasi/stdin-anchored-imports`: stdin plus relative, rooted, and named
  imports.
- `wasi/embedded-sources`: embedded named sources, no preopen needed.
- `wasi/cycle`: an import cycle is diagnosed identically on both
  targets.
- `wasi/escape`: an escape attempt by `..` is refused (`LOC002`); the
  link cases are the unit tests of A.
- `wasi/pinned-store-tree`: a store tree with a matching pin reads, and
  a mismatched pin is `LOC007`.
- `wasi/large-stdin`: a document over `MAX_DOCUMENT_BYTES` on stdin is
  rejected like a file.
- `wasi/threads-fallback`: `--threads` falls back to the single-thread
  path and the output is unchanged.

### C. Foreign schemas

- `schemas/vet/use-source`: a `use` resolved by a `$name` source.
- `schemas/vet/use-workspace-dir`: a `use` resolved through
  `KDLITH_WORKSPACE_DIRS` (native only).
- `schemas/vet/use-lock-store`: a module-path `use` resolved through
  `kdlith.lock` and a store tree, by the lock entry whose origin and
  `path` prefix match.
- `schemas/vet/use-store-layout`, `schemas/vet/use-store-layout-unpinned`,
  `processing/sources/plan-store-layout`: a store laid out by 5.1, a
  pinned `sha256/<hex>` tree and an unpinned `origin/<key>` one (its
  key over a `git=` with `.git` and a `path=` with a trailing `/`),
  each the origin's `path` subtree, its root importing `/header.kdl`;
  and the plan a provisioner cross-checks against.
- `schemas/vet/use-subdir-workspace`, `use-subdir-source`,
  `use-subdir-lock-store`, `use-subdir-source-pinned`: a reduced copy of
  webprobe's `schema/` layout (root-relative imports, a decoy
  `header.kdl` at the checkout root never read) resolves through a
  workspace checkout, a registered checkout, and the lock with the store
  to one digest; the pinned case checks it against the lock's pin
  mechanically; `use-subdir-real` is a byte-for-byte copy of webprobe's
  own `schema/`.
- `invalid/schemas/use-subdir-missing` (negative): no `schema/` in the
  checkout is `KDLITH-USE001`, with no fallback to the checkout root;
  `use-subdir-import-escape`, `use-subdir-root-import-escape` and
  `use-subdir-path-escape` (also with a lock entry naming the source
  `wp`, which the refusal names) are `KDLITH-LOC002`.
- `schemas/vet/use-qualified-type`: a `webprobe.Document`-style
  qualified type, a foreign value type, compiles and binds.
- `schemas/vet/use-raw-only`: a `use` referenced only by a raw node
  compiles without its source, and resolves when `vet` validates.
- `schemas/vet/use-alias-free`: `as=` differing from the foreign root's
  name is accepted; only `version=` is compared.
- `invalid/schemas/use-typed-reuse-node-binding` (negative): a type
  expression naming a foreign type that carries node bindings is
  `KDLITH-USE006`; the host uses a raw node.
- `invalid/schemas/use-unresolved` (negative): `KDLITH-USE001` for a
  module-path `use` no layer resolves, naming each layer tried.
- `invalid/schemas/use-source-unregistered` (negative): an explicit
  `$name/...` use with no registered source is `KDLITH-LOC003`.
- `invalid/schemas/use-root-mismatch` (negative): `KDLITH-USE002`, a
  `version=` that differs from the foreign root's.
- `invalid/schemas/use-unqualified` (negative): `KDLITH-USE003`.
- `invalid/schemas/use-cycle` (negative): `KDLITH-USE004`.
- `invalid/schemas/use-digest-drift` (negative): `vet schema
  --check-use` reports `KDLITH-USE005` as a warning carrying the digest
  to pin.
- `invalid/schemas/use-duplicate-source` (negative): a name declared in
  both `kdlith.lock` and a `--sources` manifest is `KDLITH-LOC005`.
- `processing/sources/lock-write`: `kdlith sources lock` writes the pin
  and nothing into the store; `sources plan` then names
  `sha256/<digest>`; the tree is placed there and the source reads; a
  second `lock` changes nothing.

### D. Raw subtrees

- `processing/raw/roundtrip`: the item's text is byte-identical to the
  source slice, comments and spellings kept.
- `processing/raw/validated-ok`: a slice valid under the foreign schema
  vets clean.
- `invalid/data/raw-nested-error-rebased` (negative): an error inside
  the slice keeps its foreign code (`KDLITH-BND001`) and is reported at
  the host's line and column with a note naming the foreign schema.
- `invalid/schemas/raw-binding-and-children` (negative): a raw-bound
  node that also declares child bindings or fields is `KDLITH-RAW001`.
- `invalid/schemas/raw-unknown-namespace` (negative): `schema` names no
  `use`, `KDLITH-RAW002`.
- `invalid/data/raw-foreign-unavailable` (negative): `KDLITH-RAW003`
  when `vet` validates and the foreign schema is unavailable.
- `invalid/data/raw-foreign-unavailable-allowed` (negative):
  `KDLITH-RAW004` as a note under `--allow-unvalidated-raw`.
- `processing/raw/export`: `export` writes the `raw` value kind.
- `processing/raw/scope-local`: `vet data --scope local` validates nothing.
- `invalid/schemas/raw-field-type-mismatch`,
  `invalid/schemas/raw-kdl-outside-raw-binding` (negatives):
  `KDLITH-SCH020` for a raw field of another type and for `raw-kdl`
  anywhere a raw binding does not fill.
- `invalid/schemas/raw-unknown-profile` (negative): a profile the
  resolved used schema lacks, `KDLITH-SCH006`.
- `format/raw-verbatim`, `format/raw-verbatim-check`: `fmt` with a
  schema lays out the header and leaves each raw block untouched, and
  `--check` reports no change for it.
- `format/raw-verbatim-reindented`: the raw node's parent changes
  indentation under `fmt`, and the block's lines are emitted byte for
  byte, not reindented.

### E. Code generation

- `codegen/gen-schema-extern`: `gen --extern` emits the `pub use` and
  the dependency, and the crate builds.
- `codegen/gen-schema-raw-only`: a host with only raw nodes generates a
  crate that builds without the foreign crate.
- `codegen/gen-schema-extern-mismatch` (negative): `KDLITH-GEN010`.
- `codegen/gen-schema-extern-missing` (negative): `KDLITH-GEN011`, for
  a crate neither among the workspace members nor at `--extern-path`.
- `invalid/codegen/gen-typed-use` (negative): `KDLITH-GEN012`.
- `codegen/gen-schema-crate-version`: `--crate-version` sets the
  version, and with no flag the bytes are unchanged.
- `codegen/gen-schema-check-foreign-drift` (negative): `gen --check`
  fails, `KDLITH-GEN002`, when a used schema's digest changed.
- `codegen/gen-schema-extern-refusals` (negative): `KDLITH-GEN013` and
  `KDLITH-GEN014` among the other refusals. `KDLITH-GEN015` and the
  transitive arms of `KDLITH-GEN010` have no scenario: the two-locations
  arm is refused by the CLI first, and the transitive behavior was
  verified by hand when it landed (see the code census).

### G. Types and projection

- `schemas/vet/format-duration`, `format-byte-size`, `format-url`,
  `format-http-method`, `format-glob`, `format-regex`,
  `format-timestamp`, `format-selector`: one positive each, with a
  negative per format, raising the existing formats' code, beside it
  in the same directory.
- `processing/loam/*`: a host-shaped fixture, a loam-shaped schema whose
  pipelines refer to ops and fetchers and whose runs refer to pipelines
  under `explicit-or-context`, with a used foreign schema and a raw
  subtree; scenarios that bind, resolve and refuse.
- `processing/export/json-schema-object`, `-string-constraints`,
  `-secret`, `-reference`, `-codec-asset`, `-recursive`, `-generic`,
  `-foreign`, `-foreign-root`, `-union-scalar`, `-constraints`,
  `-nullable-optional`, `-map-keys`, `-union-nested`, `-constraints-fallback`, `-bound-nullable-list`, `-reference-type`, `-generic-root`, and
  `-prose`, and `processing/export/schema-named-document`: the projection of an object with
  every member shape, of string constraints, a secret, references, a
  codec and an asset, a self-referential type, an instantiation, and
  qualified foreign types, each pinned by its golden;
  `invalid/export/json-schema-unknown-type` (`KDLITH-SCH001`),
  `invalid/export/json-schema-generic-type` (`KDLITH-EXP004`), and
  `processing/cli/cli003-export-schema-format`.
- `processing/export/definition-snapshot` (only if G5 is built): a
  snapshot reads as the compiled schema does, and a stale digest is
  detected.
