# Generated crate contract

`gen` renders every name a definition declares as a Rust identifier:
types and enum members or union variants in Pascal case, field keys
in snake case (a Rust keyword as a raw identifier, `type` as `ty`),
and each contributing document as a module named after its file stem.
A field's type imports every engine item it spells at any depth. A field a raw binding fills is `::kdlith_engine::RawKdl` (or
`Option<RawKdl>`), imported only by a crate that has one, so no other
crate's bytes move; the crate needs no crate of the used schema. The
meta-schema admits names Rust cannot spell, so generation checks them
before writing anything and fails closed, naming the name and the
reason, when: a member, variant, or field key is no Rust identifier;
two of one declaration's spellings collide; a document's module name
is no identifier; or a declared, reference, or node-local type is
named `Self`.

A field key's snake_case spelling is a translation of its KDL
spelling (`render.rs::field_name`), and the KDL spelling stays the
binding key — only the generated field identifiers change. The
translation splits at each word boundary: lowercase to uppercase
(`qStart` renders `q_start`), the last letter of an uppercase run
before a lowercase one (acronyms split at both edges:
`parseJSONData` renders `parse_json_data`, `httpURL` renders
`http_url`), and the first letter after a digit (`q2start` renders
`q2_start`, `player1Score` renders `player1_score`); a letter run
keeps its trailing digits (`addr2Line` renders `addr2_line`), and an
already-snake or kebab spelling passes through. The keyword test runs
after the translation, so `type` keeps `ty`, a whole translated word
spelling a keyword takes the raw form (`fn` renders `r#fn`), and
`fnX` renders `fn_x` needing none. Post-translation collisions —
`qStart` beside `q_start`, both rendering `q_start` — fail closed by
the same variants guard that compares rendered identifiers; the
generated crate's fields are snake_case-valid by construction, so a
generated crate is clippy-clean on field spellings
(`codegen/gen-schema-snake-fields`).

A schema crate spells every prelude and engine name by path
(`::core::option::Option`, `::std::vec::Vec`,
`::kdlith_engine::Ref`), so a schema may declare types named
`Option`, `Vec`, or `Ref`. The declaration macros spell every derive,
macro, and trait by path (`::core::hash::Hash`, `::core::clone::Clone`)
on both forms, so a declared type a sibling module imports by name —
`Hash`, `Clone`, `Debug`, `Default`, `PartialEq`, `Eq` — never shadows
one. The meta-schema's crate keeps the reference processor's
unqualified spellings, so the meta-schema form fails closed on those
names instead. The meta-schema declares no reference types, so on the
schema form the only reference-type name generation refuses is
`Self`.

Generic declarations are never spelled themselves: each instantiation
(`Pair<String, Mode>`) generates as its own type under a mangled name
(`PairStringMode`), with substituted fields; two instantiations
spelling one mangled name fail closed, under `--dry-run` and
`--check` too, never inventing a suffix. Such a definition still
vets: the limit is the generated crate's.

## The Item enum

Each reading node's items stream as a variant of the crate's `Item`
enum, named after the node's type. When any declared type is named
`Item`, the enum is named `ItemKind` instead; when both are taken,
generation fails closed. A reading node reads as exactly one object
type, so a node whose cases and `otherwise` do not select exactly one
object type fails generation closed, naming the node and its types;
the schema still vets. When differently named nodes bind one type,
each reads as its own variant named after the node, so a consumer
tells them apart by variant while the type-level projection matches
all of them; nodes of one name under different parents share one
variant. When a record and a declaration of different types would
spell one variant on the schema form — a record node `workspace` of
type `Workspace` beside a declaration node `workspace` whose type backs
several nodes — each such item keys its own variant by node, suffixed
with its role: `WorkspaceRecord` and `WorkspaceDeclaration`. The suffix
depends on the item alone, never on declaration order, and each keeps
its own node handler. Generation fails closed when two nodes would spell one
variant for different items (`KDLITH-GEN004`) or a node keys a
variant that is no Rust identifier. Every generation refusal prints
`kdlith: gen <form>: <reason>` and exits 1.

## References, codecs, unions

A declared reference type generates as a newtype over the engine's
symbolic reference to its target, carrying the lookup domain and
qualifier names as associated constants; reading never resolves it. A
pattern codec generates as a newtype over its output type; a field
typed by it holds the decoded value, never the spelling. Both join
the crate's type shapes for the conformance check. A generated union
reads a bare scalar exactly as the binder decodes it; the engine's
`variant_value` takes the variant table, and the `union_type!` macro
builds it from `prefix "…"` annotations.

## Reading by position

A generated type reads its fields through `Fields`, by name
(`Fields::take`), whatever stands behind them: in process, the bound
record's fields where the binder wrote them, each found at the next
place with no index table and no allocation; from `kdlith-wire/1`
batches (`TypedReader::decode_wire`, `47_wire_contract.md`), the
record's field block, each declared field read where its index puts
it. The second path is the engine's `typed-wire` feature: with it the
declaration macros give each generated type a `from_wire` that reads
an enum member, an object's field block and a union variant by index;
without it they add nothing, so a consumer that only reads documents
links no wire decoder. The generated source is the same either way: a
crate that wants batches turns the feature on in its own manifest
(`kdlith-engine = { …, features = ["typed-wire"] }`), and Cargo unifies
it into the generated crate's engine (`codegen/gen-schema-wire`).

## The shared backend

`gen schema --backend shared` (the default is `static`) generates a
crate that links no engine: it depends on `kdlith-shared` alone, and
reads through libkdlith, loaded at run time (`48_core_abi.md`). The
decision of 16 December 2026: a host program that reads one schema
should not carry the engine in its own binary, and the generated types
already read by position, so the same types serve both backends.

- **The typed modules are the static form's.** `types`, `bindings`,
  `contexts` and the per-document `processors` modules are emitted as
  for the static backend and spell the typed layer through
  `::kdlith_shared::` instead of `::kdlith_engine::`; the two names are
  as long, so the layout is the same, and `kdlith-shared` re-exports
  every name they spell from `kdlith-typed`.
- **The schema is embedded.** `src/compile.rs` holds the first entry
  document's name and text (`NAME`, `TEXT`), every other document of
  the definition by the name a relative import from the entry spells
  (`IMPORTS`; names are relative to the directory every file lies
  under, and a document read from a named source keeps its
  `$NAME/PATH`), the entry documents after the first by those names
  (`ENTRIES`, in the order `gen schema` was given them), the context
  handlers `--handler` admitted (`HANDLERS`), and
  the digest of the compiled schema's wire tables (`DIGEST`). `open()`
  opens them in the core `kdlith_shared::Core::load` finds, `open_in`
  in a given core, and `source()` is what both pass: the core compiles
  the texts under the canonical meta-schema and refuses them, before a
  reading starts, when they compile to another digest
  (`KDLITH_ERR_DIGEST`), so a crate never types batches written under
  a schema its types were not generated from.
- **The reader.** `processors::reader(&Schema)` gives a
  `kdlith_shared::TypedReader`: `read` and `read_sources` hand each
  item over as `TypedItem::Record`, `Declaration` (a `WireRecord`, its
  value typed by position, `Err(Mismatch)` where it does not type),
  `Diagnostic` (the JSON record) or `Other` (kind and payload);
  `read_with` lets a `Host` answer the reading's requests. It reads
  through the pause/resume form (`kdlith_step`, `kdlith_answer`),
  answering each NEED from the `Host`, or as `default_answer` does when
  there is none, so the typing of one batch overlaps the binding of the
  next; `with_form(Form::Synchronous)` reads through `kdlith_read`
  instead, and a core without pause/resume falls back to it.
- **What it refuses.** The meta-schema and a schema with a `use` (the
  used schema is not among the texts) are refused before anything is
  written (exit 1); with no `use` there is nothing for `--extern` to
  reuse. The core would open a schema with a `use` from texts already
  (the used schema's documents named `$NAME/PATH`, `48_core_abi.md`);
  what is missing is on this side: embedding the used schemas'
  documents, transitively, and resolving each `--extern` to a crate
  generated with `--backend shared` (a static one links the engine
  back in), with a scenario that types a used schema's values by
  position. The value and contribution resolvers of the static
  `reader_with_*` functions have no shared form yet: a host answers
  VALUE and CONTRIBUTIONS requests through `read_with`.

The library is looked for in order: the file `KDLITH_CORE` names (and
nothing else when it is set); `libkdlith.so`, `libkdlith.dylib` or
`kdlith.dll` beside the running executable, its links resolved; then
the name alone, which the platform loader looks up on its own path. It
must speak `kdlith-abi/1`. `codegen/gen-schema-shared` builds a shared
and a static crate of one schema side by side and requires the same
records, declarations and diagnostic codes from both.

`gen schema --lang go` writes the same reading in Go: a package of the
schema's types, typed by position from the same batches through the Go
runtime `github.com/ludvigalden/kdlith/pkg/go`, with the schema
embedded and its digest checked as here. Its names, types, reader and
refusals are in `51_go_package_contract.md`; every flag that shapes a
crate is a usage error under it. `gen schema --lang ts` writes it in
TypeScript, read through `kdlith-core.wasm` and the runtime
`@kdlith/core` (`52_ts_package_contract.md`), under the same refusals.

## Manifest, packaging, and the embedded seed

A writing run records every owned path in `DIR/kdlith-manifest` and
refuses unowned overwrites (`KDLITH-GEN001`, nothing written);
generation never deletes anything. `--dry-run` prints the plan;
`--check` reports missing, changed, and stale paths, each
`KDLITH-GEN002`, exiting 1 on any finding; the modes exclude each
other. The per-file markers name no version; the manifest records the
provenance on `#@` comment lines (generator version, form, crate,
definition and version, packaging) between its header comments and
the owned paths, and `--check` compares the manifest's generator line,
and a `Cargo.toml` `[package]` version equal to the version that line
records, as the running generator's, so a generator upgrade alone is
no drift. The ownership reader skips every `#` line, which keeps
manifests from earlier versions owned and current manifests readable
by earlier versions. The generated `Cargo.toml` is standalone and carries registry
metadata (name, version, and a `description` naming the definition;
no license is claimed for the consumer — under workspace packaging the
manifest inherits the consuming workspace's license, otherwise it
carries no `license` key):
by default the kdlith dependencies are sibling paths, `--kdlith-path PATH`
re-roots them, and `--kdlith-version VER` writes registry
dependencies — both forms, values verbatim, flags mutually exclusive,
empty or non-UTF-8 values failing closed. The default is guarded at
write time: under sibling packaging every dependency directory the
manifest names must hold a crate beside `--out`, or the write refuses
with one `KDLITH-GEN008` record per unresolvable dependency and
nothing lands — the flag spellings are never existence-checked, so
their bytes stay exactly as spelled. `--kdlith-workspace`
(both forms, exclusive with the other two) writes
`{ workspace = true }` dependencies, `[lints] workspace = true`, and
`license.workspace = true`, so the bytes stay a pure function of the
inputs while the source and the license move to the consumer's root
manifest.

The meta-schema's crate embeds its seed at build time: generation emits a
`build.rs` that copies every contributing document from the sibling
path `../../kdl/schemas/schema` into `OUT_DIR`, and `compile.rs`
includes each through an `OUT_DIR` `include_str!` beside the
`CANONICAL_VERSION` constant naming the version they declare. The
crate commits no copy, so its embed is the canonical text and cannot
drift from it; the cost is that it builds only from a kdlith checkout
(a git or path dependency), and its build script fails the build,
naming the path, when a document is missing. The reference processor
`pkg/rs/schema-kdl` has the same shape (the oracle's byte comparison
of `src/**` and `build.rs` catches a stale crate), and the engine's
compiled definition carries each document's text so generation never
re-reads the working tree.

`gen workspace` is the workspace-level half. It reads one named source
of a sources manifest (an origin at the repository root with a 40-hex
`rev`, else `KDLITH-GEN007`), checks the root
`[workspace.dependencies]` line by line (`KDLITH-GEN006` missing,
different, or local; the root manifest is never written, and kdlith
links no TOML library), and owns `.cargo/kdlith-local.toml` by its
first-line marker (the current one, or the versioned one earlier
versions wrote): a `[patch."<git>"]` over the schema reader's
transitive kdlith closure when the source is overridden, the marker
alone otherwise. Cargo applies that file only through `cargo --config`,
so a consumer's committed lock keeps the git sources; the
`.cargo/config.toml` earlier versions wrote, which cargo applies to
every build, is warned about (`KDLITH-GEN009`) and never touched. The
closure is a codegen constant (`SCHEMA_CLOSURE`); the
`codegen/gen-workspace-oracle` fixture compares it with the
repository's own `cargo metadata` resolve graph, since a partial patch
resolves crates twice and an extra entry is an unused patch.

## Reusing a used schema's types

A schema whose types reuse a used schema's (`ns.Name` in a type
expression) generates only against the used schema's own generated
crate, which `--extern NS=CRATE` names. Without one the schema is
refused before anything is planned or written, `KDLITH-GEN012` naming
the schema, the qualified type and the used schema. With one,
resolution runs once, before emission, and is the only step that reads
the working tree (the extern crate's `Cargo.toml` and `kdlith-manifest`);
emission itself stays a pure function of its inputs.

- The crate is a member of the `--kdlith-workspace` workspace, found
  among the directories beside `--out` whose `Cargo.toml` `[package]`
  names it (kdlith reads no workspace manifest), or the directory
  `--extern-path NS=DIR` names, read relative to `--out`, lexically
  (the output directory need not exist yet), and written verbatim.
  Found nowhere, it is `KDLITH-GEN011`.
- Its manifest must record the used schema as it resolves now:
  `#@ definition` with the used schema's name and version, and
  `#@ digest` with the digest of its compiled definition (the
  canonical summary's FNV-1a digest, the one `inspect` prints). The
  digest line is written only by a run given `--record-digest`: it is
  opt-in so that no existing manifest moves. A different name, version
  or digest, a missing manifest, or a missing digest is
  `KDLITH-GEN010`.
- The generated `Cargo.toml` depends on the crate after the kdlith
  dependencies (`{ workspace = true }` for a member, `{ path = "DIR" }`
  verbatim for an `--extern-path`, ordered by package name), and
  `src/types/mod.rs` re-exports each type the schema reuses after its
  own modules' glob re-exports, `pub use <crate>::types::Name as
  NsName`, ordered by alias. A field's type renders as the alias, so
  the field is the extern crate's own type and nothing of the used
  schema is declared again. The alias joins the crate's type names:
  one a declared type already takes fails closed.
- The conformance check compares a declared field's type with the
  shape the crate reads, which names the type by its own name
  (`Viewport`), so a used schema's type compares unqualified there
  (`TypeExpr::render_unqualified`).
- The manifest records each reused schema after the packaging line,
  `#@ use NS version="V" digest="sha256:…"`: the version the use
  states and the digest of the used schema's source tree (`summary:`
  and the definition digest when the tree has none, a link or a special
  file in it). `--check` therefore reports the manifest changed
  (`KDLITH-GEN002`) once a used schema changed, until the crate is
  regenerated, and the extern crate regenerated first (else
  `KDLITH-GEN010`).
- The other refusals are coded too, as rejected-definition records
  printed like every diagnostic: a reused type among an inline union's
  members is `KDLITH-GEN013` (`model::inline_unions`), a reused type
  whose own name is a declared type's or another extern crate's reused
  type's is `KDLITH-GEN014`, and extern crates that disagree are
  `KDLITH-GEN015` (`foreign::resolve`; its two-locations arm is a
  library backstop, since the CLI refuses those flags as
  `KDLITH-CLI001` before anything is read).

### Transitive uses

A used schema P may reuse types of a schema Q it uses itself. P's
crate was generated with `--extern q=…`, so its types already hold Q's
crate's types (`pub use q_kdl::types::Viewport as QViewport` in P's
types module, P's fields typed by the alias) and its `Cargo.toml`
depends on Q's crate. Decision (December 2026): a host H reusing P's
types names Q's types only through P's crate. H's generated code never
spells a Q type unless H declares its own use of Q (then that use is
H's own typed use and needs its own `--extern`), so H depends on P's
crate alone and emits nothing for Q. What H must add is the check that
P's crate was generated against Q as Q resolves now, because a used
schema's summary digest records its own uses by path and version only:
the digest H pins for P does not move when Q changes.

- `foreign::typed_uses` walks the used definition's typed uses,
  transitively (bounded at 32 like the engine's use chain), each as its
  path of namespaces below the used schema (`q`, `q.r`).
- Every `#@ use` line carries the digest of the definition the use
  resolves to beside its tree digest: `#@ use NS version="V"
  digest="sha256:…" definition="…"` (the canonical summary's FNV-1a
  digest, as `#@ digest` records a crate's own).
- Every generated crate's manifest records each extern use's own typed
  uses after it, `#@ use p.q version="V" digest="…" definition="…"`:
  the path, then the same fields as for a direct use. A crate's
  manifest therefore lists its whole typed-use closure, and the check is
  inductive: H requires P's crate's manifest to carry a `#@ use q …`
  line (the path relative to P) whose version and definition digest are
  Q's as Q resolves in H's run, else `KDLITH-GEN010` with the namespace
  written as the full path (`p.q`), the reason that the crate was
  generated against another definition (or records no such use, or no
  definition digest for it), and the bottom-up order in its help line.
  The tree digest is not compared there: an unrelated file in Q's tree,
  or Q read through a link in one run (the `summary:` fallback) and
  without in the other, changes no type, and each use below Q is
  compared on its own line. H's own lines keep the tree digest, so
  `gen --check` on H stays as sensitive to Q's tree as to P's.
- After a change below a used schema, the host's `gen --check` reports
  `KDLITH-GEN010` (P's crate records the old Q) until the crates between
  are regenerated bottom up, Q's first, then P's; only then does it
  report `KDLITH-GEN002`, the host's manifest and processors module
  changed, until the host is regenerated. This closes the gap the
  `#@ use` digest left before.
- A use lattice is recorded per path, not per schema: a diamond (P uses
  Q and R, both use S) gives `q.s` and `r.s` lines of their own. There
  is no cap and no dedupe: each path resolves on its own and can resolve
  to another definition, so collapsing paths by schema would lose a
  check, and the paths are already unique. The line count is the number
  of typed-use paths, which can grow exponentially in a pathological
  lattice; the engine's depth bound of 32 is the only limit.
- The runtime check covers the closure the same way: the host's
  `Declarations::uses` lists `("p", digest)` then `("p.q", digest)`, the
  definition digest each path resolved to at generation, and
  `typed::conform::uses` walks the path (`used_at`) through the resolved
  uses of the definition the reader is built over. Namespaces are
  kebab-case, so `.` never occurs in one and the path is unambiguous. A
  changed Q is refused up front as `KDLITH-GEN003` (`use p.q: …`) even
  though P's own digest is unchanged.
- An `--extern` may name the crate of a transitive typed use, by its
  full path (`--extern p.q=CRATE`, `--extern-path p.q=DIR`) or by its
  own namespace (`--extern q=CRATE`). The bare name stands for every
  path ending in that namespace and must fit each; a path's own
  `--extern` wins over it, which is how `p.r` and `p.q.r`, two schemas
  that are both `r`, are named apart. The CLI checks each segment of the
  namespace as kebab-case (`parse_extern`, `KDLITH-CLI001`, exit 2); a
  well-formed one that names no use warns, as before. The crate is
  located (`KDLITH-GEN011`) and must record the use's schema as it
  resolves now (`KDLITH-GEN010`), and when the crate of the use above it
  is known (H's extern crate for P, or one an `--extern` named for a use
  between), that crate's `Cargo.toml` must list it among its
  dependencies, else `KDLITH-GEN015`. It adds nothing to the generated
  crate. When H declares a use of a bare namespace itself, the bare
  `--extern` is that use's and no transitive check applies to it.
- `foreign::dependency_names` reads a `Cargo.toml` without a TOML
  library: the plain `name = …` keys of `[dependencies]` and the
  `[dependencies.NAME]` tables, as generated crates spell them. A
  quoted key, a `package =` rename and a `[target.….dependencies]`
  table are missed, so a hand-written crate above that spells its
  dependency so can be refused with a false `KDLITH-GEN015`.

Rejected alternatives: requiring `--extern` for every transitive use
(H would carry a dependency and aliases it never names, and the flag
could disagree with what P's crate actually links); re-exporting Q's
types from H under a second alias (P's crate already re-exports them,
and a second alias adds names that can collide with nothing gained);
folding a used schema's own uses into its summary digest (the digest of
every schema with a use would move, and every crate pinned to it would
report drift with no type changed); and checking only one level (a
change two levels down would still pass both generation and the
reader).

A schema whose uses no type names (uses only validation reads, or raw
bindings) generates byte for byte the crate the same schema without its
`use` nodes generates, with `--extern` given or not: the uses reach
neither the emission model, the dependencies nor the manifest, and the
used schema's text is never read.

## The crate version

`gen` writes `version = "<generator version>"` into `[package]` by
default, which a consumer's workspace version can differ from, and
`--check` blinds that one value to a generator upgrade. `--crate-version
VER` writes `VER` verbatim (a version starting with a digit); `workspace`
writes `version.workspace = true`, which Cargo resolves from the
consuming workspace's `[workspace.package].version`, so the crate never
carries a hand-set version. kdlith reads no TOML, so it cannot take the
workspace's number itself, and with no flag the bytes are unchanged
(`workspace` needs `--kdlith-workspace`, else the run is refused).
