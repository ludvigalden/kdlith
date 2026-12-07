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
refers to a type in another crate: there is no extern-type concept. The
generated `Cargo.toml` depends on `kdlith-diagnostic`, `kdlith-engine`,
`kdlith-model`, and `kdlith-schema-kdl` only. The generator version is
recorded in `kdlith-manifest`, but the crate version is set by hand, so
a generated crate can carry a version that differs from its workspace.

### 2.4 Extension points

`pkg/rs/parse` keeps a lossless syntax tree with spans and spellings,
which `fmt` uses, so slicing an original subtree is cheap. The binder
has pending and deferred payloads and kind-directed payloads
(`62_kind_directed_payloads.md`) and open-world references, so "bind
later, elsewhere" has precedent. `Item`, `Origin`, and provenance carry
a shown path plus a span. Two types are called `Origin`:
`pkg/rs/model/src/origin.rs` holds the provenance enum, and
`pkg/rs/engine/src/typed/origin.rs` holds the typed origin the
generated crates use. This record says "provenance origin" for the
first and "typed origin" for the second. There is no JSON Schema export
in the repository.

### 2.5 WASI blockers

Static survey; corrected from the first wasm32-wasip1 build. Until that
build runs, every `std` claim in the table is from the documented
behaviour of the target, and the table follows the lane's output
(decision 9).

The dependencies build for `wasm32-wasip1`: `regex`, `serde`,
`serde_json`, `sha2`, and `clap`. `rustix` is not a dependency of the
engine or the CLI; only the fixture harness uses it, and the harness
never targets WASI. No `Instant`, `SystemTime`, `libc`, memory
mapping, file locking, or `rayon` occurs. `kdlith-schema-kdl` itself
uses no filesystem; only its build script does, on the host.

`canonical_dir` wraps `fs::canonicalize`. Besides the call sites in the
table, it is called in `locations.rs` when a directory source is
admitted and at five places in `sources.rs` (store and origin trees).
`kdlith-diagnostic`'s exit module uses `std::process::ExitCode`, which
is harmless on WASI.

| #   | Where                                                                                            | What it does                                                         | Why it blocks                                                              | Fix                                                                                  |
| --- | ------------------------------------------------------------------------------------------------ | -------------------------------------------------------------------- | -------------------------------------------------------------------------- | ------------------------------------------------------------------------------------ |
| B1  | `engine/src/locations.rs` (`canonicalize`, `canonical_dir`, several sites), `engine/src/sources.rs` | Resolve a location to a canonical path, then check `starts_with(root)` | `fs::canonicalize` is unsupported on `wasm32-wasip1`                       | Lexical normalisation plus a filesystem method that returns a confined path (A)      |
| B2  | `runtime/src/imports.rs` (`canonical`)                                                           | Canonicalises entry and import paths as invocation identity          | Same                                                                       | Identity is a normalised `(source, relative)` key, not a host path (A)               |
| B3  | `engine/src/data.rs` (restored record's asset place)                                             | `canonicalize(document)`                                             | Same                                                                       | Use the document's recorded place (A)                                                |
| B4  | `engine/src/data.rs`, `documents.rs`, `locations.rs`, `digest.rs`, `compile/mod.rs`              | Direct `fs::read`, `read_to_string`, `metadata`, `read_dir`          | Work under a preopen but bypass any in-memory source; `imports_own` probes the disk for an import's target | Route through the trait (A) |
| B5  | `engine/src/definition.rs` (`match_path`)                                                        | `env::current_dir()` to absolutise profile-match paths               | The WASI working directory depends on the preopens; results differ from native | Take the base as an input: the declared root (B)                                 |
| B6  | `engine/src/data.rs` (scoped threads with a channel), `cli/src/fmt.rs`                           | `--threads N` binding and parallel `fmt`                             | Spawning a thread fails on wasip1; `available_parallelism` errors          | Gate on the wasm target family; fall back to the existing single-thread path         |
| B7  | `cli/src/fmt.rs` (atomic write)                                                                  | `set_permissions`, `symlink_metadata`, `canonicalize`                | `set_permissions` and `canonicalize` are unsupported                       | Only on the CLI write path; skip the permission copy on WASI                         |
| B8  | `runtime/src/cache.rs`, `runtime/src/export.rs`                                                  | State directory, hidden part file plus `rename`, `read_dir`          | Functional under a preopen with the state directory mounted; no canonicalize | Keep; put behind the same trait so a host without a writable preopen uses a no-op or in-memory store |
| B9  | `codegen/src/{workspace,manifest}.rs`, `emit.rs`                                                 | `gen` writes crates and reads the tree                               | Not needed at runtime                                                      | Keep `std::fs`; build and test on the host only; no WASI product crate depends on `kdlith-codegen` |
| B10 | `pkg/rs/cli/build.rs`, `schema-kdl/build.rs`                                                     | Run relmap, canonicalize, copy the canonical schema into the output directory | Build scripts run on the host, so not a WASI blocker          | Document; consumers keep git or path pins                                            |
| B11 | `cli/src/lib.rs` (`args_os`)                                                                     | Command line                                                         | Works under WASI                                                           | None                                                                                 |
| B12 | `Rc`, `RefCell`, `OnceCell` throughout the engine                                                | Single-threaded design                                               | Fine for WASI; blocks a future multi-threaded host                         | None now; the trait takes no `Send` bound (A)                                        |

The CLI also reads files in `resolve.rs`, `read.rs`, `vet.rs`,
`schema_hint.rs`, and lists a directory in `fmt.rs`; those join B4 on
the CLI side.

Cost, not blockers: `regex` with default (Unicode) features and `clap`
dominate size, and every process recompiles the schema (2.2). See G5.

## 3. Item A: the source abstraction

Effort M. This is the foundation of the others.

**Problem.** Reads are scattered `std::fs` calls (B1 to B5, B8) behind
three concrete backings. Confinement relies on `canonicalize` plus
`starts_with`, which cannot exist on WASI, and an in-memory entry has no
home.

**Design.** A trait in `kdlith-runtime`, with the existing backings as
implementations. The dependency graph is
`diagnostic <- model <- parse <- format`, `runtime <- {diagnostic,
model}`, `engine <- {diagnostic, model, parse, runtime}`,
`schema-kdl <- {diagnostic, engine, runtime}`. Runtime sits below the
engine, so the trait, `SourceId`, and `NormPath` live in
`kdlith-runtime` and are reachable from the engine and from
`kdlith-schema-kdl`. `Place` and the engine's `Home` stay
engine-private: they describe where a document sits in the engine's
terms and are built from a `SourceId` and a `NormPath`.

Resolution is lexical on a normalised `(source, relative)` pair. The one
remaining defence against escape through links belongs to the
implementation: `StdFs` checks real paths where the host can, and
`MemFs` has no links.

```rust
// kdlith-runtime
pub trait SourceFs {
    /// Read a confined path; the caller bounds the size
    /// (MAX_DOCUMENT_BYTES).
    fn read(&self, source: &SourceId, relative: &NormPath)
        -> Result<Vec<u8>, FsError>;
    fn kind(&self, source: &SourceId, relative: &NormPath)
        -> Result<EntryKind, FsError>;
    fn list(&self, source: &SourceId, relative: &NormPath)
        -> Result<Vec<DirEntry>, FsError>;
    /// The host path a diagnostic may show; None for memory.
    fn display(&self, source: &SourceId, relative: &NormPath)
        -> Option<PathBuf> { None }
}

pub struct StdFs;      // native: std::fs, confinement by canonicalize
pub struct PreopenFs;  // WASI: std::fs, lexical confinement
pub struct MemFs(BTreeMap<(SourceId, NormPath), Rc<str>>);
```

`SourceTree::Dir` and `SourceTree::Embedded` stay as public
constructors, since consumers use `SourceTree::embedded`; internally the
tree becomes `Rc<dyn SourceFs>`. `ReadOptions` gains `with_fs`. The
default is `StdFs` on native and `PreopenFs` when the target OS is
WASI. Invocation identity (B2) becomes `(SourceId, NormPath)`. The shown
spelling is unchanged (`$name/<path>`), so output stays byte-identical.

**Path confinement.** `NormPath::parse` rejects absolute paths,
backslashes, and any `..` that leaves the root, as the existing
`normalize` in `locations.rs` does. For links, `StdFs` canonicalises
and compares as today. `PreopenFs` confines lexically, relies on the
WASI preopen sandbox (the host refuses to leave a preopen), and fails
closed on any link whose target is absolute or contains `..` (decision
5).

**Diagnostics.** None new for resolution: `KDLITH-LOC001`, `LOC002`,
and the unreadable-source error stand. One note joins: `KDLITH-LOC011`,
"the filesystem backing cannot verify links; confinement is lexical",
emitted once per reading on `PreopenFs`. Its severity is note; it never
fails a run.

**Acceptance.**

1. The whole fixture suite passes unchanged on native with `StdFs`.
2. The same suite, run with `MemFs` populated from each scenario's
   directory, gives byte-identical stdout and stderr.
3. No `fs::canonicalize` remains in `engine` and `runtime` outside
   `StdFs`; a grep gate in the check enforces it.
4. `cargo build --target wasm32-wasip1 -p kdlith-engine -p
   kdlith-schema-kdl` passes.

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
visible to the importer only as `NS.Type` and are never merged into the
importer's declaration space, so a name clash is impossible. A foreign
type may appear in a field's type expression (typed reuse) or be the
target of a raw node (item D, the primary path).

**Resolution order.** The first hit wins; when none hits, the
diagnostic names every layer tried.

1. A host-provided source: `ReadOptions::with_source("webprobe", tree)`
   or `--source webprobe=DIR`, the `$webprobe/` form. This is the only
   layer a WASI host needs, since the host supplies the bytes.
2. A list of workspace checkouts, `KDLITH_WORKSPACE_DIRS`
   (colon-separated), searched as `<dir>/<repo>/<path>` for a module
   path `github.com/<owner>/<repo>/<path>`. Native only.
3. The store, through the lock file. kdlith never fetches; `kdlith
   sources plan` prints what to fetch and where.

**Lock file.** `kdlith.lock` is a `kdlith-sources` document, the
existing format, beside the schema's root document:

```kdl
sources {
    source webprobe {
        origin git="https://github.com/ludvigalden/webprobe" rev="<40 hex>" path="schema"
        pinned "sha256:..."
    }
}
```

This reuses the manifest, the store, and `LOC006`, `LOC007`, `LOC010`.
The new parts are `use` resolving through it and `kdlith sources lock`,
which writes the pin after the host has fetched. The module-path
spelling is sugar for a manifest name (decision 4). A host such as
relmap reads the same file to provision the store.

**Versioning.** A `use` states the foreign schema version it was
written against; a mismatch is an error. Within a version, a foreign
addition is compatible and a removal is a version bump. The lock's
digest is the reproducibility contract. `kdlith vet schema --check-use`
re-reads each foreign schema and reports a changed digest as a warning
carrying the digest to pin.

**Foreign spans.** A foreign diagnostic keeps its own source name: the
shown path is `$webprobe/flow.kdl:12:5`. For a host-document error
inside an embedded subtree (item D), the primary label points at the
host document and a secondary note reads "in webprobe schema,
flow.kdl:12:5". The provenance origin gains `schema: Option<Rc<str>>`
naming the namespace.

**Diagnostics.**

| Code            | Rejected construct                                                       |
| --------------- | ------------------------------------------------------------------------ |
| `KDLITH-USE001` | The foreign source resolved to nothing (lists the layers tried)          |
| `KDLITH-USE002` | The foreign root's name or version differs from the `use`                |
| `KDLITH-USE003` | A foreign type named without its namespace                               |
| `KDLITH-USE004` | A `use` cycle: schemas that use each other                               |
| `KDLITH-USE005` | The pin does not match the tree read (text shared with `LOC007`)         |

The `USE` area is new in `pkg/rs/diagnostic/src/registry.rs`; the
current ceilings are `LOC010`, `IMP008`, and `GEN009`.

**Meta-schema change.** A node `use` with role `schema-use` in
`pkg/kdl/schemas/schema/documents.kdl`, beside `import`. It regenerates
`kdlith-schema-kdl` (oracle scenario `codegen/gen-meta-schema-oracle`)
and follows `90_changing_the_meta_schema.md`. The change is additive and
the meta-schema stays `version="0"` (decision 1).

**Acceptance.** A schema using a foreign schema vets with the foreign
schema resolved by (a) a `$name` source, (b) a workspace directory, and
(c) lock plus store. Unresolved, mismatched-version, unqualified,
cyclic, and mismatched-pin negatives each fire their code. A type
reference `webprobe.Document` compiles. The same vet runs under WASI
through (a).

## 6. Item D: raw subtrees

Effort M to L.

**Problem.** A host must embed a foreign document, in the foreign
syntax, and hand it on unmodified, with spans for diagnostics.

**Design.** A binding role `raw` on a node declaration. The binder does
not bind the node's children; it records the subtree.

```kdl
node probe role=raw type=RawKdl parent=op {
    schema "webprobe"   // optional: a `use` namespace, validated at vet
    document "webprobe" // the foreign root node
}
```

```rust
// kdlith-engine, re-exported by generated crates
pub struct RawKdl {
    pub text: Rc<str>,   // verbatim KDL of the node's children
    pub span: ByteSpan,  // in the host document
    pub origin: Origin,  // provenance origin: host document, invocation
    pub schema: Option<RawSchema>, // namespace, root, digest, when validated
}
```

The text is sliced from the retained document text by the syntax tree's
span, preserving comments and spellings. The roundtrip is exact: the
text equals the source slice byte for byte.

**Validation is optional.** With `schema` set and the foreign
`Definition` loaded (item C), `vet` runs a nested reader over the slice
as an in-memory `Source` with an offset base. Foreign diagnostics are
rebased onto host coordinates and tagged with the namespace. Imports
inside the slice resolve under the foreign schema's own locations rule,
relative to the host document's directory (item B). A raw node without
`schema` is unvalidated and costs nothing beyond the slice.

`export` emits `{kind:"raw", text, span}` for the item in NDJSON.
`kdlith fmt` leaves a raw subtree verbatim, always (decision 6).

**Raw subtree compared with regenerating the foreign types.**

| | Raw node plus imported schema (primary) | Regenerate the foreign types in the host's crate |
| - | -- | -- |
| Duplication | None; the host stores text and the foreign reader reads it | A second copy of the foreign generated crate, drifting from the real one |
| Drift | Pinned by the lock digest; one reader is authoritative | Two generators, two versions, silent skew |
| Typed access in the host | None, deliberately; the host forwards | Full, though rarely needed |
| Vet quality | The same schema validates; diagnostics rebased | The same |
| WASI size | The foreign `Definition` compiles at vet only | Larger always |
| Cost to build | A binder role, a nested reader, span rebasing | Nothing new, but it needs C's namespaces anyway |

Typed reuse, a field of foreign type, stays allowed by item C for the few
places a host must read foreign values. It generates as a reference to
the foreign crate (item E), never as a regenerated copy.

**Diagnostics.**

| Code            | Rejected construct                                                              |
| --------------- | ------------------------------------------------------------------------------- |
| `KDLITH-RAW001` | A raw node that has a binding in addition to `role=raw`                         |
| `KDLITH-RAW002` | `schema` names no `use` namespace                                               |
| `KDLITH-RAW003` | The foreign document rule rejects the slice; carries the rebased foreign code   |
| `KDLITH-RAW004` | The foreign schema is unavailable at vet; a note under `--allow-unvalidated-raw` |

**Acceptance.** The roundtrip is byte-identical. A deliberate error in
the embedded document is reported at its host line and column, with the
foreign schema named. Each `RAW` code has a negative. `fmt` of a host
document containing a raw subtree leaves the slice unchanged.

## 7. Items E, F, and G

### 7.1 Item E: code generation with imported schemas

Effort M.

**Problem.** `gen schema` for a host must not duplicate a foreign
schema's generated types, and generated crate versions must stay
coherent.

**Design.**

- **Raw nodes need no foreign Rust types.** The field is `RawKdl`. This
  covers the primary need and makes the generated crate independent of
  the foreign crate.
- **Typed foreign reuse** (item C) generates an extern reference.
  `gen schema --extern webprobe=webprobe-kdl` maps the namespace to an
  existing generated crate. The host crate emits a `pub use` of the
  foreign type and depends on the foreign crate. `gen` checks that the
  extern crate's `kdlith-manifest` records the same definition and
  version, and otherwise refuses (`KDLITH-GEN010`). Inline
  regeneration of a foreign schema is a documented non-goal.
- **Version coherence.** `--crate-version` sets the generated crate's
  version; its default is the `[workspace.package].version` of the
  workspace under `--kdlith-workspace`, so a generated crate never
  carries a hand-set version. The manifest records each used schema as a
  provenance line, `#@ use webprobe version="0" digest="sha256:..."`, so
  `gen --check` fails when a used schema's digest changed.
- **One kdlith revision.** The engine types inside a generated crate
  come from `kdlith-engine`. A consumer that links several generated
  crates into one binary pins one kdlith revision for all of them, since
  the engine types must be the same crate (decision 8).

**Diagnostics.** `KDLITH-GEN010`: extern crate records a different
definition or version. `KDLITH-GEN011`: extern crate not found in the
workspace. `KDLITH-GEN012`: a typed `use` with no `--extern`.

**Acceptance.** `gen --check` is clean on each generated crate. A
changed foreign schema makes the host's check fail until the host is
regenerated and re-pinned. The generated host crate builds with and
without the foreign crate present when only raw nodes are used.

### 7.2 Item F: the WASI build lane

Effort S to M. It starts as soon as A lands, as a compile-only lane;
B and the gate items follow.

**Design.** The repository's `map/run.kdl` gains a build action for the
target, in the shape of ctxmod's WASI lane:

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
    }
}
action wasi-fixtures kind=test tool=node.node { needs kdlith.bins kdlith.wasi }
```

- A new crate `tools/kdlith-wasi` is a WASI command: `vet schema|data`,
  `read`, and `export` over `PreopenFs` with a stdin entry (item B). It
  has no `gen`, no threaded `fmt`, no `kdlith-codegen`, and no `clap`.
  It is what the fixture lane drives and a reference for a host's own
  WASI entry.
- The fixture lane reuses the harness through a launcher script under
  `tests/tools/`, as ctxmod's WASI lane does. It runs a subset of
  `tests/fixtures/processing` and the scenarios under
  `tests/fixtures/wasi/`. Native and WASI output are byte-identical for
  the shared scenarios.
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

**G2. Semantic scalar types** (M). The string type has patterns,
`format` (`kebab-case`, `camel-case`, `lower-snake`, `upper-snake`,
`uuid`, `zero-padded`), and length bounds; numbers have bounds. A host
wants named semantic types: `duration`, `byte-size`, `url`,
`http-method`, `glob`, `regex`, `timestamp`, `selector`. Each joins
`StringFormat` as a format name with a precise grammar, written in the
meta-schema's `types.kdl`, for example `string Url { format url }`.
Integers with bounds (`integer Port { min 1 max 65535 }`) need no new
mechanism. Each new format ships its grammar, a positive, and negative
fixtures; a value failing its format raises the code the existing
formats raise, and no new code is added.

**G3. Unions and references between nodes** (no new work). Unions
(`variant`) and symbolic references with namespaces, qualification
policies, and link-time resolution exist. A host-shaped fixture, a
pipeline referring to ops and fetchers, confirms that
`explicit-or-context` suits the scoping.

**G4. JSON projection of a type** (M). A verb `kdlith export schema
--type NAME [--format json-schema]` and an engine API
`Definition::json_schema(type_name) -> serde_json::Value`. The target is
JSON Schema draft 2020-12, as a tool `input_schema` wants.

| KDL construct                 | JSON Schema                                         |
| ----------------------------- | --------------------------------------------------- |
| object                        | `properties` and `required`                         |
| `optional<T>`                 | dropped from `required`                             |
| `nullable<T>`                 | `type: ["T", "null"]`                               |
| list                          | `array`                                             |
| map                           | `additionalProperties`                              |
| enum                          | `enum`                                              |
| string pattern, length, format | `pattern`, `minLength`, `maxLength`, `format`      |
| union                         | `oneOf`                                             |
| reference                     | `string`                                            |
| secret field                  | `writeOnly`                                         |
| raw node                      | `string` with `contentMediaType: "application/kdl"` |
| codec, asset                  | the wire type, with a `description`                 |

The JSON form of a value is the projection of its KDL value, and
`read data --as json` applying it closes the loop.

**G5. Startup and size on WASI** (M). (i) Every process recompiles the
schema. A serialised `Definition` (`kdlith export definition --binary`
and `Definition::from_snapshot`) built by `gen`, with a digest guard so
a stale snapshot is detected, removes that cost. It is built only if the
first WASI startup measurement justifies it (decision 7). (ii) Size:
build `regex` without default features where the pattern grammar
allows, keep `clap` out of the WASI product, build with size
optimisation and `wasm-opt` in the lane, and track the `.wasm` size as a
number the lane reports. (iii) The `Rc`-based engine is fine on wasip1.

## 8. Decisions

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
   schema's root document. relmap and other hosts read it to provision
   the store. It is the one lock, not a second one in `map/`, so a
   pin has one source of truth.
4. **Named sources (`$name/...`) are the contract.** The module-path
   spelling `github.com/<owner>/<repo>/<path>` is sugar resolving to a
   manifest name, and `KDLITH_WORKSPACE_DIRS` lookup is native only. A
   WASI host supplies bytes under a name; a second naming scheme would
   have no meaning there.
5. **WASI link confinement.** `PreopenFs` confines lexically, relies on
   the WASI preopen sandbox, and fails closed on any link whose target
   is absolute or contains `..`. It notes `KDLITH-LOC011` once per
   reading. Documents may be authored by an untrusted agent, and
   refusing the two link shapes that can leave a tree closes the case the
   sandbox does not.
6. **`kdlith fmt` leaves a raw subtree verbatim, always.** That keeps
   the slice safe for hashing and pass-through, and formatting would
   need the foreign schema's layout loaded.
7. **Serialised definitions (G5) are built only if the first WASI
   startup measurement justifies them.** They add a second source of
   truth beside the schema text, which the digest guard only mitigates.
8. **Typed foreign reuse ships through `gen --extern` (E), but raw
   subtrees are the primary path.** Consumers that link several
   generated crates pin one kdlith revision, since the engine types must
   be one crate.
9. **The WASI `std` behaviours are verified by the build lane,** and
   the blocker table in 2.5 follows its output rather than the
   documentation it was surveyed from.

## 9. Sequencing and milestones

1. **A**, with a compile-only WASI lane wired beside it. The lane fails
   until B1 to B5 land, which is how the real blocker list is found
   early.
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
`tests/fixtures/COVERAGE.md`. Names are proposals under
`tests/fixtures/`; a scenario follows the layout of its neighbours.

### A. Source abstraction

- `processing/fs/memfs-suite`: the suite's scenarios run with `MemFs`
  populated from each scenario's directory give byte-identical stdout
  and stderr to `StdFs`.
- `processing/fs/identity-named`: a cycle and a repeat across a named
  source are diagnosed by `(source, relative)` identity, with the same
  shown spelling as before.
- `processing/fs/preopen-link-note`: a reading on `PreopenFs` emits
  `KDLITH-LOC011` once (runs in the WASI lane only).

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
- `processing/import/stdin-home-missing` (negative): a home directory
  absent from its source is `KDLITH-LOC012`.
- `processing/import/stdin-unanchored`: without a home, an import
  inside the document still fails closed with `KDLITH-LOC001`.

### F. WASI lane

- `wasi/shared-processing`: the shared subset of the processing
  scenarios, with native and WASI output compared byte for byte.
- `wasi/stdin-anchored-imports`: stdin plus relative, rooted, and named
  imports.
- `wasi/embedded-sources`: embedded named sources, no preopen needed.
- `wasi/cycle`: an import cycle is diagnosed identically on both
  targets.
- `wasi/escape`: an escape attempt by `..` and by a link with an
  absolute target is refused (`LOC002`, and the closed link case).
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
- `schemas/vet/use-lock-store`: a `use` resolved through `kdlith.lock`
  and a store tree.
- `schemas/vet/use-qualified-type`: a `webprobe.Document`-style
  qualified type compiles and binds.
- `schemas/vet/use-unresolved` (negative): `KDLITH-USE001`, naming each
  layer tried.
- `schemas/vet/use-root-mismatch` (negative): `KDLITH-USE002`.
- `schemas/vet/use-unqualified` (negative): `KDLITH-USE003`.
- `schemas/vet/use-cycle` (negative): `KDLITH-USE004`.
- `schemas/vet/use-pin-mismatch` (negative): `KDLITH-USE005`.
- `processing/sources/lock-write`: `kdlith sources lock` writes the pin
  after the tree is placed, and a second run changes nothing.
- `processing/sources/check-use-drift`: `vet schema --check-use`
  reports a changed digest as a warning with the digest to pin.

### D. Raw subtrees

- `processing/raw/roundtrip`: the item's text is byte-identical to the
  source slice, comments and spellings kept.
- `processing/raw/validated-ok`: a slice valid under the foreign schema
  vets clean.
- `processing/raw/nested-error-rebased` (negative): an error inside the
  slice is reported at the host's line and column with the foreign
  schema named (`KDLITH-RAW003`).
- `processing/raw/binding-and-role` (negative): `KDLITH-RAW001`.
- `processing/raw/unknown-namespace` (negative): `KDLITH-RAW002`.
- `processing/raw/foreign-unavailable` (negative): `KDLITH-RAW004`, and
  its note form under `--allow-unvalidated-raw`.
- `processing/raw/export`: `export` emits `{kind:"raw", text, span}`.
- `format/raw-verbatim`: `fmt` of a host document leaves the raw slice
  untouched and `--check` reports no change for it.

### E. Code generation

- `codegen/gen-schema-extern`: `gen --extern` emits the `pub use` and
  the dependency, and the crate builds.
- `codegen/gen-schema-raw-only`: a host with only raw nodes generates a
  crate that builds without the foreign crate.
- `codegen/gen-schema-extern-mismatch` (negative): `KDLITH-GEN010`.
- `codegen/gen-schema-extern-missing` (negative): `KDLITH-GEN011`.
- `codegen/gen-schema-use-without-extern` (negative): `KDLITH-GEN012`.
- `codegen/gen-schema-crate-version`: `--crate-version` sets the
  version, and the default follows the workspace.
- `codegen/gen-schema-check-foreign-drift` (negative): `gen --check`
  fails, `KDLITH-GEN002`, when a used schema's digest changed.

### G. Types and projection

- `schemas/vet/format-duration`, `format-byte-size`, `format-url`,
  `format-http-method`, `format-glob`, `format-regex`,
  `format-timestamp`, `format-selector`: one positive each, with a
  negative per format, raising the existing formats' code, beside it
  in the same directory.
- `schemas/vet/reference-pipeline-scope`: a host-shaped fixture, a
  pipeline referring to ops and fetchers under `explicit-or-context`.
- `processing/export/json-schema-object`, `-optional`, `-nullable`,
  `-list`, `-map`, `-enum`, `-string-constraints`, `-union`,
  `-reference`, `-secret`, `-raw`, `-codec-asset`: one scenario per
  construct in the G4 table, each checked against the expected schema
  text.
- `processing/export/json-schema-unknown-type` (negative): an unknown
  `--type` fails closed.
- `processing/export/definition-snapshot` (only if G5 is built): a
  snapshot reads as the compiled schema does, and a stale digest is
  detected.
