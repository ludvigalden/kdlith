# kdlith fixture suite

This directory is the committed fixture suite for kdlith. The
`kdlith-fixtures` harness (`tests/tools/kdlith-fixtures`) runs every scenario
in it against a built `kdlith` binary. The harness, not kdlith, judges each
run: kdlith's output is evidence and never interprets an expectation.
[COVERAGE.md](COVERAGE.md) is the census of record for the suite: which
meta-schema constructs, diagnostic codes, and verb contracts the scenarios
exercise, and which gaps are declared elisions.

## Running the suite

Build the binary under test and the harness:

```sh
cargo build -p kdlith-bin -p kdlith-fixtures
```

Then run the suite from the repository root:

```sh
target/debug/kdlith-fixtures --fx-suite tests/fixtures --fx-kdlith target/debug/kdlith
```

Harness options:

| Option                    | Meaning                                                                      |
| ------------------------- | ---------------------------------------------------------------------------- |
| `--fx-suite <dir>`        | Suite root to discover scenarios under (required)                            |
| `--fx-kdlith <path>`      | The `kdlith` binary under test (required)                                    |
| `--fx-scratch-root <dir>` | Where runs are materialized (default `target/scratch`, relative to the cwd)  |
| `--fx-filter <substring>` | Run only scenarios whose name contains the substring                         |
| `--fx-list`               | Print the selected scenario names and their count, then exit without running |
| `--fx-keep-failed`        | Keep the scratch copy of each failed scenario and print where it is          |
| `--fx-fs <std\|mem\|wasi>` | `mem`: run every kdlith invocation over an in-memory filesystem backing; `wasi`: `--fx-kdlith` is a launcher running the WASI build |

Value options accept `--fx-x value` or `--fx-x=value`. An unknown `--fx-*`
option, a missing or empty value, or a repeated option is a usage error. Every
other argument goes to the underlying libtest-style trial runner unchanged, so
its positional filter, `--skip`, and `--list` also work.

Exit codes: `0` when every selected scenario passes, `1` on any failure, and
`2` on a usage error. The run fails closed: it exits `1` when the suite root is
missing or unreadable, when the suite has zero scenarios, when `--fx-filter`
selects none, or when zero scenarios end up running. An empty run never passes.

### A build without relmap

`kdlith changelog` prints the release notes relmap rendered into the build. A
binary built without relmap (none on `PATH` and `RELMAP_BIN` unset, or
`RELMAP_BIN` set empty) embeds none and fails closed with `KDLITH-CHG001`. The
`processing/changelog/notes` scenario does not guess which build it was handed,
since a guess would pass a build whose embed broke; the run declares it through
`KDLITH_FX_CHANGELOG`:

| `KDLITH_FX_CHANGELOG`  | The scenario requires                                       |
| ---------------------- | ----------------------------------------------------------- |
| `absent`               | `KDLITH-CHG001` on every target, exit 1, stdout empty       |
| unset, empty, or other | the embedded notes on every target, exit 0, stderr empty    |

A run over a build without relmap therefore sets it:

```sh
RELMAP_BIN= cargo build -p kdlith-bin -p kdlith-fixtures
KDLITH_FX_CHANGELOG=absent target/debug/kdlith-fixtures --fx-suite tests/fixtures --fx-kdlith target/debug/kdlith
```

Left unset over such a build, the scenario fails and says that kdlith reports
`KDLITH-CHG001` and that `KDLITH_FX_CHANGELOG=absent` declares it.

## Layout

A scenario is a directory that contains a `scenario.json` manifest. Discovery
walks the suite root recursively:

- A directory with `scenario.json` is a scenario. The harness does not look
  inside it for further scenarios.
- A directory without `scenario.json` that has subdirectories is a category.
  The harness descends into it.
- A directory with neither a manifest nor subdirectories is reported as "not a
  scenario" on stderr and not run. An empty category holding only a
  `.gitkeep` is reported this way.

A scenario's name is its path relative to the suite root, joined with `/`
(for example `processing/smoke-help`). Names are the trial names, the
`--fx-filter` match target, and the scratch subpath. Scenarios run in sorted
name order. Symlinked directories are not followed.

Categories:

| Directory      | Intended use                                                                   |
| -------------- | ------------------------------------------------------------------------------ |
| `parse/`       | KDL v2 syntax: documents `kdlith read` must accept                             |
| `meta-schema/` | The meta-schema: loading, validating, and linking its constructs               |
| `schemas/`     | Schema definitions: types, bindings, context effects, and processing rules     |
| `processing/`  | Processing data documents end to end, plus CLI smoke scenarios                 |
| `codegen/`     | Processor generation: generated output, ownership, and drift checks            |
| `format/`      | `kdlith fmt`: the canonical layout, its limits, and the schema's layout rules  |
| `invalid/`     | Negative controls: inputs that must be rejected with declared diagnostic codes |
| `harness/`     | Harness self-checks: the scratch protections must fail closed                  |

`processing/smoke-help` asserts that `kdlith --help` exits `0` and prints its
usage text. It keeps the suite non-empty and exercises the harness end to end.

`meta-schema/canonical-read/` holds one scenario per canonical meta-schema
file under `pkg/kdl/schemas/schema/`. Each runs `kdlith read` on the
committed file through `{fx-suite}` and must exit `0`. Adding a canonical
meta-schema file means adding its scenario here.

`meta-schema/entry-read/` holds one scenario per meta-schema entrypoint,
the committed one being `pkg/kdl/schemas/schema/schema.kdl`. An entrypoint
selects the canonical meta-schema files through `import` nodes and
declares nothing of its own. Each scenario runs `kdlith read` on the
committed entrypoint through `{fx-suite}` and must exit `0`; it proves the
entrypoint parses, not that its imports resolve.

`meta-schema/canonical-vet/` and `meta-schema/entry-vet/` run `kdlith vet
schema` on the same committed files. Each canonical file must pass
`--scope local` alone. The four files together, and the entrypoint
through its imports, must pass complete checking and print the same
digest. `schemas/vet/` holds schema definitions that must pass
`kdlith vet schema` under the canonical meta-schema. `invalid/meta-schema/` and
`invalid/schemas/` hold broken definitions, each rejected with its
declared code; `invalid/schemas/reserved-schema-name/` pins the refusal
of a schema taking the meta-schema's reserved name.

`meta-schema/canonical-bind/` and `meta-schema/entry-bind/` run `kdlith vet
data` with the canonical meta-schema as the schema, binding each committed
file as a data document of the meta-schema. `processing/bind/` holds small
schemas and scenarios that bind data documents against them, each asserting
the ordered JSON-line item stream on stdout; most scenarios share one
`schema.kdl`, the import-mechanics scenarios share `imports.kdl` (whose
`use` node carries the repeated policy, the namespace, and the projected
slots), the slot-duplicate-policy scenarios (`slot-*`, `merge-*`) share
`policies.kdl` (one slot per policy arm, a layered slot with its declared
layer order, and children scopes and a projecting import over it), the
profile-model scenarios (`profile-*` other than `profile-bind`) share
`profiles.kdl` (an `extends` chain, a default, and one match rule of each
kind, so each run's selected profile shows in which root binds), and so
do the `--profiles` set scenarios (`profiles-*`), while
`processing/bind/nullable/` and
`processing/bind/value-expr/` carry their own schemas for the `nullable<T>`
type constructor and the `ValueExpr` scalar, and the focused directories
`generic-types/`, `codecs/`, `union-dispatch/`, `sensitivity/`,
`expansion/`, `dependent-binding/`, and `case-dispatch/` (the seven
types/bindings mechanisms) plus `descendants/`, `sequence/`,
`contributions/`, `computed-default/`, `source-context/`,
`source-context-per-file/`, `accumulate/`, `import-namespace/`, and
`identity-reference/` (the documents and context mechanisms) each carry a
schema proving one mechanism end to end. `invalid/data/` holds data
documents bound against the shared schema, each rejected with its declared
code; the mechanism-negative scenarios there carry the matching focused
schema from their positive counterpart. The source-area scenarios there
(`source-*`) instead name one document to `kdlith read file` and pin how
reading it fails: past a limit, missing, a directory, or not UTF-8. The
`location-source-invalid-*` scenarios (and
`invalid/export/location-source-invalid/`) pass a `--source` whose
directory does not resolve, over a document that imports nothing, so the
rejection comes from the source alone; one scenario per data verb pins the
shared rejection. The other `location-*` scenarios pin each refusal of the
locations model: leaving a named source, an unknown or malformed `$name`,
and a source name that is malformed or registered twice.

`processing/locations/` holds the locations scenarios: an unprefixed
location reaching anywhere under the project root (`root-reach`), a
leading `/` from the source's root (`root-absolute`), `--root`
(`root-flag`), `$name/` locations in a directory-backed source with chained
relative and root locations inside it (`named-*`), and pattern expansion in
the local source and in a named one (`pattern-*`), `pattern-threads`
pinning that `--threads` streams what `pattern-local` streams. Most share
`processing/locations/schema.kdl`, whose locations rule admits the star
pattern.

`processing/import/stdin-*` holds the scenarios that read a data document from
standard input (a `-` entry, fed by the manifest's `stdin` file) and anchor it
at the project root under `--stdin-name`: the document takes the place a file
of that name has there, so `stdin-anchored` gives the items, spans, and exit
code of its file twin `stdin-anchored-file` byte for byte, a relative
(`stdin-anchored-relative`), `/`-rooted (`stdin-anchored-rooted`), or `$name/`
(`stdin-anchored-named`) import resolves as from the file, and a cycle back to
the document is `KDLITH-IMP002` (`stdin-anchored-cycle`).
`stdin-unanchored` reads it with `--stdin-unanchored`, as a document of no
source, whose imports fail closed. `invalid/data/stdin-escape` and
`invalid/data/stdin-home-missing` pin `KDLITH-LOC002` and `KDLITH-LOC012`.

`processing/wire/` holds the `kdlith-wire/1` scenarios: each pins the batch
`vet data --format wire` writes byte for byte as a golden (`batches.wire`),
and its `-json` twin feeds that golden to `kdlith inspect wire` on standard
input and expects the JSON lines `vet data` prints for the same input
(`stream-sites-json`, `stream-texts-json` and `links-json` decode the
opt-ins). `skip-unknown`
splices an item of a kind the decoder does not know into a golden and expects
it passed over. `invalid/wire/` pins `KDLITH-WIR001` (a truncated batch),
`KDLITH-WIR002` (a batch of another schema digest), and `--include` without
`--format wire`. A change to the wire's encoding regenerates every golden in
the same commit, and `context.internal/reference/47_wire_contract.md` records
why.

`processing/raw/` holds the raw subtree scenarios: a raw-bound node's
children block binds as its verbatim text with its span (`roundtrip`), export
writes it as the `raw` value kind (`export`), `vet data` validates it with the
used schema its binding names (`validated-ok`, an embedded-equivalence pair)
and validates nothing under `--scope local` (`scope-local`); each subtree's own
profile selects its reading (`profile-per-subtree-*`), the reading is anchored
at the host document's place (`slice-import-*`), and a raw subtree inside one
stays text (`raw-inside-raw`). The
negatives are `invalid/data/raw-*` (the used schema's own codes at host
positions, `KDLITH-RAW003`, and the note `KDLITH-RAW004` under
`--allow-unvalidated-raw`) and `invalid/schemas/raw-*`; `format/raw-verbatim*`
pins that `fmt` copies each raw block byte for byte, and
`codegen/gen-schema-raw-only` that a generated crate types the field `RawKdl`.

`codegen/gen-schema-extern*` hold typed reuse of a used schema through
`gen schema --extern`. Their foreign crate is never committed: each
generates it with the binary under test (`--record-digest`) beside the
host, since resolution reads only its `Cargo.toml` and `kdlith-manifest`,
and a committed generated crate would be Rust the repository's own gates
judge. `gen-schema-extern` is a heavy oracle (the host crate compiles
beside the foreign one and its fields are the foreign crate's types),
`-files` pins the written bytes in both dependency spellings against
`expected/*.golden` with `diff`, and `-mismatch` and `-missing` run the
`KDLITH-GEN010` and `KDLITH-GEN011` refusals through `run.sh`, which
rewrites the foreign manifest one line at a time. `gen-schema-crate-version`
pins `--crate-version`, and `gen-schema-check-foreign-drift` that `gen
--check` reports the host's manifest and processors module changed once
the used schema did. `gen-schema-extern-refusals` runs, through `run.sh`,
what the extern settings may not do: two namespaces for one crate (one
dependency line), one crate located two ways by the flags (a usage error), a reused type named like a
declared or another reused type (`KDLITH-GEN014`), a reused type in an inline union (`KDLITH-GEN013`), an
`--extern` no use declares (a warning), a malformed crate name, an
escaped `--extern-path`, raw-only output unchanged by `--extern`, and
`--crate-version workspace` without `--kdlith-workspace`. The `#@ use`
digest covers the whole used source tree, so an unrelated file added to
it moves `gen --check`. The digests they pin are kdlith's own (the compiled definition's, 16 hex
digits, and the used tree's, `sha256:`): they move only when the foreign
schema's text does.

`processing/loam/` holds the host-shaped scenarios: one loam-shaped
`schema.kdl` (`op`, `fetcher`, `pipeline` and `run` declarations, a
`namespace` context control, three `explicit-or-context` reference types
over the ops, fetchers and pipelines lookup domains, a `use` of a foreign
`probe` schema, and a `raw-kdl` field a fetcher's `probe` node carries)
that every scenario there shares. The probe schema lives under
`vet-schema/probe`, and the other scenarios read it from there through
`--source probe={fx-suite}/processing/loam/vet-schema/probe`, so moving
that directory breaks them. `vet-schema` vets the schema with its use
resolved; `bind` binds a document whose references all resolve, bare and
qualified, with the raw probe subtree validated by the used schema;
`resolve` pins the references view: a bare name takes the namespace in
force where it is written, a `namespace/name` spelling pins another, and
a bare name written with no namespace in force resolves when one
namespace declares it. The `refuse-*` scenarios pin the diagnostics:
`refuse-unresolved-op` (a missing op), the `refuse-wrong-kind-*` three
(a run, or an op, where another kind is named, each `KDLITH-REF001` since
kinds are separate lookup domains), `refuse-qualifier-other-namespace` (a
qualifier naming a namespace that does not declare the name, though the
context's does), `refuse-bare-other-namespace` (no fallback from the
context's namespace to another), `refuse-ambiguous` (`KDLITH-REF003`,
from a run written before any namespace), and `refuse-raw-probe` (the
probe schema's own codes at host line and column). `run` is a global
declaration, since a context-bound field cannot be optional.

`processing/fs/` holds the filesystem-backing scenarios:
`identity-named` pins that a document's identity is its tree's, so a
cycle and a repeat inside a named source are diagnosed through any
spelling that reaches the document, shown as `$name/`.

`--fx-fs mem` runs the whole suite with every kdlith invocation going
through the `fx-kdlith-embedded` helper over a `MemFs`: the scenario's
materialized copy, the committed `pkg/kdl` corpus, and every directory
an argument names outside the copy are read into memory before kdlith
starts, held under a root that does not exist on disk
(`/kdlith-fx-mem-PID`), with the working directory and every absolute
path an argument names moved under it, and the run itself moves to an
empty directory of its own. A read that skips the backing, by an
absolute or a relative path, therefore finds nothing and fails the
scenario. One limit remains: a command with disk access of the CLI's
own, which the backing does not serve (`fmt`, which rewrites its files
in place; `gen`, which writes a crate; the `--state` store; an export's
`--output` file), runs in the scenario's copy, so a read it makes past
the backing is caught on an absolute path only (`own_disk_access` in
`src/outcome.rs`). Each scenario must
pass unchanged, so its streams are byte for byte the native ones. Two
classes are left out by rule (`mem_excluded` in `src/outcome.rs`) and
reported as ignored: codegen oracles, which drive cargo and the binary
rather than a reading, and scenarios whose committed files pin the
host's own error text (`(os error N)`) on a line that is not a cache
diagnostic (`KDLITH-CAC…`, the CLI's own disk access, which runs as
ever), since the in-memory backing words a failed read differently.

`--fx-fs wasi` runs the suite against kdlith's WASI build: `--fx-kdlith` is
a launcher that runs the module under Node's WASI with the host's root
preopened (`tests/tools/kdlith-wasi/fixtures.sh` writes it), and every
scenario's streams, exit and files must be what the native goldens pin,
byte for byte. The shared subset is every scenario except the two classes
`wasi_excluded` in `src/outcome.rs` names, reported as ignored: those the
WASI build has no verb for (codegen oracles and `gen` runs: it writes and
builds a crate) and those whose committed files pin an errno (`(os error
N)`), which WASI numbers differently. Scenarios with embedded sources
compare the WASI directory run with the native embedded run. The scenarios
under `wasi/` are not run by this harness (they hold no `scenario.json`):
`tests/tools/kdlith-wasi/scenarios.mjs` runs them, for the reasons its
header gives (stdin of any size generated at run time, no preopen, links
planted at run time), with goldens made by the native binary. The lane is
`relmap run kdlith.wasi-fixtures --with wasi`.

The scenarios under `abi/` are not run by this harness either (each holds
an `abi.json`, not a `scenario.json`): `tests/tools/kdlith-abi` runs them
against libkdlith, the reading core built as a shared library, loaded the
way a host loads it and driven through its C ABI (`kdlith-abi/1`,
`tools/libkdlith/include/kdlith.h`). A `golden` case reads its entries in
each form it names, the synchronous callback table and the pause/resume
steps, from disk (`sync`, `step`), through the host's files
(`sync-host-fs`, `step-host-fs`: every LOCATE, READ, STAT and LIST answered
by the tool from the real filesystem) or as entries held in memory
(`sync-sources`, `step-sources`; `sync-placed`, `step-placed` and
`sync-placed-host-fs` place each as a file of its own directory, through
`kdlith_reader_add_source_in`), and every form's batches must be the
golden `vet data --format wire` wrote for the same documents, byte for
byte, and where a batch carries texts (`texts`), each document item the
Rust shared backend's decoder reads back must hold its file's text;
`processing/wire/handler` and `processing/wire/stdin` hold the
goldens of a reading with a context handler and of an unanchored entry
for it. The other cases pin the refusals and the edges: another ABI or
callbacks version (`abi-version`), another digest (`digest`), a host
answering an error (`host-error`, `handler-error`), an import through a
link out of the tree (`link-escape`: the tree copied to a scratch
directory and the scenario's `links` planted in it, since the corpus
holds no links; every form refuses it with `KDLITH-LOC002` and writes
the same batches), a reading freed or
stopped midway (`free`), a schema opened from its texts (`schema-texts`),
and one of two entry documents and a named source, opened from its texts
and by its paths (`schema-entries`).
Each scenario runs in its own process, in the directory its entries are
named from. The lane is `relmap run kdlith.abi`; `tests/tools/kdlith-abi/abi.sh`
finds the library with `kdlith core path`. The same scenarios drive the
core built as a WebAssembly reactor (`kdlith-core.wasm`) under Node, as a
JavaScript host loads it: `tests/tools/kdlith-abi/wasm.mjs` reads each
`golden` scenario that names no context handler in the synchronous form,
from disk through WASI and held in memory, every batch handed over
through the `kdlith_host.batch` import, and checks the pause/resume form
refuses (`relmap run kdlith.core-wasm-abi --with wasi`).

The scenarios under `go/` are not run by this harness either (each holds
a `go.json`): `tests/tools/kdlith-go` runs them, a Go program built with
`CGO_ENABLED=0` against the Go runtime (`pkg/go`) and the packages
`kdlith gen schema --lang go` wrote under `tests/tools/kdlith-go/gen`
(`codegen/gen-go-lane-current` requires each to be current). It loads the
libkdlith `kdlith core path` names for the kdlith under test, the way a Go
host loads it, and each scenario runs in its own process, in the
directory it names. A `typed` case reads its entries through a generated
package in each form it names (`disk`: the core's own files; `host-os` and
`host-fs`: every file through the Go host, from the operating system and
from an `fs.FS`; `memory`: entries held in memory, each placed as a file
of its own directory) and writes one line
per record (role, node, type and the value's JSON), mismatch and
diagnostic code, which must equal its `typed.golden` in every form; with
`sites`, the sites of every record and of each of its values must equal
what `kdlith inspect wire` decodes from the batches `vet data --format
wire` writes for the same documents. `links` resolves each reference
through `Reading.Resolve` and holds the links to `inspect wire`'s;
`values` answers computed defaults from a Go function and pins its calls;
a typed scenario with `texts` (`texts`) reads with `ReadOptions.Texts`
and requires every document item's text to be its file's, as the
TypeScript lane's `texts` does with `texts`;
the other cases pin the refusals: another digest (`digest`), the core's
lookup (`core-path`, `core-missing`, `core-absent`) and another ABI
version (`core-abi`, a stub library the lane compiles with `zig cc`), a
host's file error (`host-error`) and a handler's (`handler-error`), and
an import through a link out of the tree (`link-escape`, planted in a
scratch copy as the ABI lane's is), refused with `KDLITH-LOC002` alike
from the core's own files, the operating system's through the host and
an `fs.FS`, and an extern package generated from another version of the
used schema (`stale-use`). `extern` reads a schema reusing a used
schema's types (`processing/bind/extern`) through the used schema's own
package.
A `gc` case reads a typed scenario's entries a few hundred times, each
round from a fresh goroutine driven deeper into its stack, while the
collector runs without pause and each host request is served after a
collection and from deeper still, so the stack moves around and between
the calls into the core; every reading must equal the scenario's golden
(`gc-handler`, `gc-entries`, `gc-asset`).
`KDLITH_GO_BLESS=1` rewrites the goldens from the first form. The lane is
`relmap run kdlith.go`; `codegen/gen-go-oracle` (heavy) reads the same
documents through each schema's static Rust crate and requires the same
`typed.golden`, so the Go and Rust readings agree.

The scenarios under `ts/` (each holds a `ts.json`) are run by
`tests/tools/kdlith-ts`, a TypeScript program Node runs as it is, against
the runtime package `@kdlith/core` (`pkg/es/core`), the modules `kdlith
gen schema --lang ts` wrote under `tests/tools/kdlith-ts/gen`
(`codegen/gen-ts-lane-current` requires each to be current) and the
`kdlith-core.wasm` the `core-wasm` build makes. The cases are the Go
lane's, with its goldens: a `typed` case reads in each form it names
(`node`: the operating system's files through `node:fs`; `memory`: the
scenario's directory held in memory; `documents`: the entries held in
memory, each placed as a file of its own directory; `promise-jspi` and `promise-replay`: the directory held in
memory, every answer of the host a promise, read in the asynchronous form
named), and `stop` stops a reading after its first record. The core
cases load it from `KDLITH_CORE_WASM` (`env`), from a streamed
`application/wasm` response (`streaming`), and refuse none (`missing`),
an absent file (`absent`) and a module of another ABI version (`abi`, a
stub the lane holds as bytes); `link-escape` reads an import through a
planted link out of the tree through `node:fs`, at once and as promises,
refused with `KDLITH-LOC002` in every form; `extern` and `stale-use` are
the Go lane's, through generated modules. `KDLITH_TS_BLESS=1` rewrites the goldens.
The lane is `relmap run kdlith.ts --with wasi`.

`processing/sources/` holds the sources-manifest scenarios over the shared
`processing/sources/schema.kdl`: each scenario's `map/entry.kdl` imports
`$acme/part.kdl`, and its `sources.kdl` (with `overrides.kdl` and a
committed `store/` where it needs them) decides which tree backs `acme`.
Every pin, store path, and digest in them is computed outside kdlith by
the documented recipe — `sha256sum` over each file, one `<hex>  <path>`
line per file in path-byte order, `sha256sum` over the lines — and the
`sources` verb goldens are written from those values.
`invalid/data/sources-*` hold the manifest and override refusals.

`schemas/vet/use-*` hold the schema-level `use` scenarios: a used schema
reached through a host source (`use-source`, an embedded-equivalence
pair), a `KDLITH_WORKSPACE_DIRS` checkout (`use-workspace-dir`), and a
`kdlith.lock` pin served from a committed `store/` (`use-lock-store`), a
qualified `ns.Name` type (`use-qualified-type`), and uses that reuse no
type (`use-raw-only`, `use-alias-free`). `use-subdir-*` carry a reduced
copy of webprobe's `schema/` layout through a workspace checkout, a
registered checkout, the lock with the store, and the lock's pin over a
registered checkout, all to one digest; a decoy `header.kdl` at each
checkout root is never read; `use-subdir-real` holds webprobe's real
`schema/` byte for byte. The probe tree's digest and the
origin key in their locks are computed by the sources recipe above.
`invalid/schemas/use-*` pin each refusal: `KDLITH-USE001` to
`KDLITH-USE006`, the `KDLITH-SCH001` names a use cannot supply, and the
`KDLITH-LOC003`, `KDLITH-LOC005` and `KDLITH-LOC007` lock and pin
refusals, and `use-subdir-*` a missing schema directory and the escapes
from a subdirectory source; `invalid/data/use-foreign-value-member` a
foreign enum member in data, and `invalid/codegen/gen-typed-use` `KDLITH-GEN012`. Further
`schemas/vet/use-*` pin an explicit `--lock`, transitive uses through
the lock and through workspace checkouts (a lock inside a used tree
ignored), `--scope local` resolving nothing, an unpinned lock entry's
`KDLITH-LOC010`, a malformed lock beside a schema with no use left
unread, and a used schema's strings and enums in string-only positions;
`invalid/schemas/use-depth-cap` is a generated chain of 34 schemas, each
using the next. `processing/sources/lock-*` drive `kdlith sources lock`
(a lock written, left unchanged, repinned, a source on one line, CRLF
line endings) and the plan form reading a lock instead of `--sources`.
`schemas/vet/use-store-layout`, `schemas/vet/use-store-layout-unpinned`
and `processing/sources/plan-store-layout` hold a store laid out exactly
as the store layout of `context.internal/reference/44_hosts_sources_and_foreign_schemas.md`
(section 5.1, "Store layout") specifies, the layout a provisioner
writes (relmap is to be one): a pinned tree at `store/sha256/<hex>`
and an unpinned one at `store/origin/<key>`, each the origin's `path=`
subtree, whose root imports a sibling root-relative (`/header.kdl`);
the pinned tree also holds `.gitattributes`, `a-b` and `a/x`, so its
pin covers hidden files, recursion and path-byte order; the pin and the key are
computed by the recipes that section gives, and the plan scenario is the
cross-check a provisioner runs after placing.

`schemas/vet/import-source-pattern/` holds a schema whose own import is a
pattern in a named source (`$parts/*.kdl`) and the two documents it
matches under `parts/`. The definition-path source scenarios load it with
`--source parts=...`: `vet schema` there, `list types`, `gen schema`, and
`vet data` (`processing/locations/schema-named/`) name it through the
suite placeholder, and `schemas/inspect/import-source/` carries its own
copies so the shown paths stay relative. `schemas/vet/import-source-literal/`
imports the same documents by literal location and reports the same
digest, the oracle for the expansion. The negatives load it without the
source (`invalid/schemas/*location-source-unknown/`), with an invalid one
(`invalid/schemas/location-source-invalid/`), or with the pattern admitted
only on a profile, which never governs the schema's own imports
(`invalid/schemas/location-pattern-profiled/`).

`meta-schema/canonical-inspect/`, `meta-schema/entry-inspect/`, and
`schemas/inspect/` run `kdlith inspect`, which reads definitions through
the reference processor, prints each typed item as one JSON line, and then
checks the definition as `vet` does. Each scenario asserts ordered runs of
the expected declaration items and scope completions. The four single-file
`meta-schema/canonical-inspect/` scenarios show one canonical contributing
document's items and then exit 1, because a contributing document alone
does not link; `meta-schema/canonical-inspect/merged` reads all four and exits
0. `invalid/schemas/inspect-*` hold schema definitions the reference
processor rejects while binding them, each with its declared code; when
the reader rejects an input, the compile stage does not run.
`processing/inspect-rejects-*` each inspect, through `inspect schema`, the
same input a `vet schema` scenario rejects with a compiler-only code:
the items still stream to stdout, and the run then fails with that code.
The `processing/inspect-rejects-view-*` scenarios are the exception: they
run a stream view of `inspect data` over an erroring read, which still
prints its items before failing. The `processing/inspect-view-*`
scenarios pin each `inspect --view` per target: the implemented views'
output, the inapplicable pairs, and the failure interactions.
`schemas/vet/include-short-form/` and `schemas/inspect/include-short-form/`
pin the `include` short form splicing on the reader path: the typed reader
streams each `include` child as an `expansion` item at its position, and
the schema compiles with the included members in place.
`schemas/vet/include-short-form-literal/` writes those members out and
reports the same digest, the oracle for the splice.
`processing/bind/include-order/` and `processing/bind/include-nested/` bind
data against spliced schemas, `processing/inspect-view-effective-include/`
pins each spliced group's provenance, and `invalid/schemas/include-*` hold
the cycle, undeclared-target, and duplicate-key rejections.

`processing/sch003-span-vet/` and `processing/sch003-span-inspect/` pin the
span of one diagnostic: an overlapping binding (`KDLITH-SCH003`) is reported
at the node declaration, at the same span on both reading paths, because the
reader-path binder check fires first in `vet`.

`processing/cli/` holds the CLI-surface contracts: `export` without its
required arguments, `--version`, the `help` verb, the bare no-arguments
invocation, and the argument-error stratum. The command line takes no
global options: `--verbosity`, `-v`, `--debug`, and `--stdout-format`
before the verb are unexpected arguments. Every argument rejection
exits `2` under its registered code: the `cli001-*` scenarios
pin `KDLITH-CLI001` across the argument forms, the `cli002-*` scenarios
pin `KDLITH-CLI002` on `gen`'s exclusive `--dry-run`/`--check` pair, and
`cli003-export-format` pins `KDLITH-CLI003`; the
`processing/inspect-view-inapplicable-*` scenarios pin `KDLITH-CLI004`.
Each of these holds its streams byte for byte, so a change to clap's
wording or to the command grammar means regenerating their goldens from
the binary's output.

The `*-meta-schema` twins under `processing/list/`, `processing/cache/`,
`processing/export/`, and `processing/read-data-found-meta-schema/` run a
data verb with `--meta-schema` naming the meta-schema entrypoint and reuse
their bundled-default twin's goldens unchanged, and
`invalid/meta-schema/processor-mismatch-*` prove each verb consumes the
override.

`processing/export/` holds the `export` contract scenarios: `--emit
roots` and `--emit <TYPE>` selection over an entry document that imports
another, `--output`, the stream discipline (stdout carries only the data
lines), both delivery modes including a provisional run that fails
mid-stream, the `--sensitive` policies, and `--scope`: the reading is
linked under both scopes, `linked-clean` over a fully-resolved input
under the default and `scope-local-unresolved` pinning that under
`local` the unresolved reference's REF001 reaches stderr without
deciding the exit. `lazy-type` and `lazy-unvalidated` pin `--lazy`: the
emitted records are byte for byte those of `emit-type`, and a node the
demand passes over is not validated. Each scenario carries its own input copies, so the
provenance envelope's source paths and revision digests are stable, and
pins its streams and written files byte for byte with committed
goldens. Editing an input changes its revision digest, so regenerate
the goldens with it. `invalid/export/` holds the `KDLITH-EXP001`-`003`
negative controls and the REF001 failure of the default complete
scope.

`processing/export/json-schema-*` hold the `export schema` scenarios: each
runs the verb over its own `schema.kdl` and pins the JSON Schema it prints
byte for byte (the output is deterministic: `$defs` in name order, every
other member in declaration order). `json-schema-foreign` and
`json-schema-foreign-root` use a schema through `--source probe=foreign`
and pin the qualified `ns.Type` keys. `invalid/export/json-schema-*` pin
`KDLITH-SCH001` (unknown type) and `KDLITH-EXP004` (generic declaration),
and `processing/cli/cli003-export-schema-format` the `--format` rejection.

`format/` holds the `fmt` scenarios. The `file-*` scenarios pin the
schema-less layout: `file-layout` rewrites a document written every
which way in place and `file-stdout` prints the same bytes, leaving the
file alone; `file-check-clean` and `file-idempotent` run over that
output and change nothing; `file-strings` pins every string spelling,
`file-width` the two line limits, and `file-directory` the directory
expansion. The data scenarios share `format/shop.kdl`, whose layout
rules exercise the schema surface: `data-layout` formats under it, and
the `prose-read-*` twins read a document before and after its prose was
refilled and pin the same record lines. `schema-definition` formats a
definition under the meta-schema, and its `-vet-*` twins pin the same
digest before and after. `invalid/format/` holds the `FMT001` and
`FMT003` negatives and a syntax error under `fmt`;
`schemas/vet/layout-rules` and `invalid/schemas/layout-*` pin the
`layout` declarations.

`processing/round-trip/` runs the full chain entrypoint to meta-schema
to schema to data over the committed catalog schema: `vet data` and
`inspect data` each bind a catalog-shaped data document end to end.

`processing/read-data-entry/` pins the `read data --entry` form: the entry
document's declarations compose with the read document, observed through
the bound record's source index. `processing/read-data-entry-import/` pins
the execution-backed composition: the entry's own import executes in the
same session, so a record reached through it is found under its own source
identity. The `processing/read-data-entry-restore*` scenarios pin `read data
--state`: each seeds a `state/` a real `cache refresh` wrote, the
restore positives match their `-replay` twins' stdout goldens byte for
byte (`-revision-miss` matches the plain replay twin), and
the `invalid/data/read-entry-snapshot-*` negatives pin `KDLITH-CTX004`. The data verbs take host inputs the fixtures exercise:
`--source NAME=DIR` registers a named source
(`processing/locations/named-dir`), `--root DIR` names the project root
(`processing/locations/root-flag`), `--handler NAME` installs a built-in
context handler (`processing/bind/handler-effect`), and `--profile NAME`
names the invocation's profile (`processing/bind/profile-bind`).

`processing/resolve/` holds the `--resolve-from FILE` scenarios over
the shared `processing/resolve/schema.kdl`, whose computed defaults each
name one dependency, the key a committed `values.kdl` resolves them by:
non-secret values resolve unredacted while a resolved secret is redacted
unless `--sensitive emit` says otherwise, and a missing key fails with
`KDLITH-BND009`. The `processing/cache/resolve-*` scenarios pin the
resolved values' place in the cache identity: an unchanged value set
hits, a changed one misses and re-binds, and a document for which a
secret was resolved is never cached.

`processing/schema-cache/` holds the compiled-schema cache scenarios,
which are about the definitions a verb reads under, not the data cache
above. Each runs a `check.sh` exercise that names the cache directory
itself through `KDLITH_SCHEMA_CACHE` (unsetting what the run inherits)
and pins every load's `KDLITH_SCHEMA_CACHE_TRACE` line: `identical`
holds the verbs' streams and exits byte for byte uncached, filling and
filled; `stale` edits the imported document under a stored entry;
`corrupt` damages, truncates and replaces entries with directories; and
`other-build` moves entries under another build's directory and
rewrites an entry header to name another build. Their exercises run in
the `std` lane only, as every exercise step does.

`processing/resolution/` holds the contribution-resolution scenarios.
`settings.kdl` declares an option declaration and a setting contribution
whose target is a `ref<Option>`, whose layer is bound from the `layer`
property, and whose `follows` field references another option; each
policy schema beside it (`replace.kdl`, `union.kdl`, `last-wins.kdl`,
`missing-allow.kdl`, `no-layers.kdl`) imports it and declares one
resolution policy naming the shipped `layered` resolver. `key-ref.kdl`
stands alone: its setting holds a map keyed by an option reference
type, so the missing-target check reads map keys as well as fields. Each arm
scenario runs `read data` on its own data document and pins the target's
`resolution` item byte for byte; `order` and `order-shuffled` run `vet
data` over the same contributions in different orders and pin the whole
stream, whose resolution items follow in sorted target order.
`schema-vet`, `schema-list-types`, and `schema-inspect` pin that the
schema verbs load a schema naming `layered`. The `invalid/data/resolution-*`
negatives pin the resolver's refusals (`KDLITH-DLC010`) and a policy
naming a resolver no processor installs (`KDLITH-DLC006`).

`processing/linking/` holds the reference-linking scenarios over the
shared `schema.kdl`, which declares configuration variables composed
from a namespace context and a local name, tools whose reference type
requires a `contract` qualifier, and input sets a namespaced import can
contribute, with an explicit, an explicit-or-context, and an
imported-or-context reference type. The `openworld-*` scenarios run
over the shared `openworld.kdl`, whose reference type declares the
open-world arm: external linking under both scopes, a value-set arm,
and a bound-result cache restore pair. Each qualification policy resolves
under the default complete scope (exit 0); `namespace-gated` pins the
unresolved message naming the namespace; and the `scope-*` and
`inspect-scope-*` pairs run one failing input under both scopes, pinning
that `--scope local` changes only the exit, never the output. The
`references-*` scenarios pin the `references` view's link report: each
outcome on its own, a gated namespace, a contribution's target, and
a duplicate declaration, while `references-scope-local` shows the view
linking under local scope too. The
`invalid/data/reference-*` negatives pin `KDLITH-REF001` through
`KDLITH-REF004` with no `--scope` flag, so they prove the default, and
the `invalid/data/openworld-*` negatives pin the open-world arm's
fail-closed posture: an unlisted member value and a schema declaring
no arm are both `KDLITH-REF001`. The
`pending-*` scenarios, over the shared `pending-schema.kdl`, pin pending
payload validation: `pending-payload-valid` passes, and
`invalid/data/pending-*` and `pending-unresolved-order` pin
`KDLITH-REF005` and its order after the link diagnostics.

`schemas/vet/import-repeat-coalesce/` and
`schemas/vet/import-repeat-instantiate/` pin the two non-default
repeated-import policies on the schema path;
`meta-schema/entry-vet/import-repeat-coalesce/` and
`meta-schema/entry-vet/import-repeat-instantiate/` pin them on the
meta-schema path, where the conform walk now admits the `repeated=` property.
`invalid/schemas/deferred-mechanism/` and
`invalid/schemas/inspect-deferred-mechanism/` pin the retirement of the
deferral marker: its spelling rejects as an unbound node on both reading
paths. `schemas/vet/profile-declaration/`, `schemas/vet/locations-local/`,
`schemas/vet/import-namespace/`, `schemas/vet/identity-reference/`, and
`schemas/vet/secret-provider/` pin the declaration surface of the expanded
documents mechanisms.

`harness/scratch-fail-closed` proves the harness's own scratch
protections fail closed: after the run, the harness plants a symlink and
a foreign file inside the materialized copy and then classifies the copy
against the scenario source, requiring both plants to be reported as
foreign entries — the link recorded and never followed, neither file
silently deleted. It exercises the same declaration format as any
positive scenario plus the `scratch-check` block described below.

`parse/kdl-spec/` and `invalid/kdl-spec/` hold the official KDL v2 test suite,
one scenario per upstream case: valid documents must exit `0` under
`kdlith read input.kdl`, and invalid ones must be rejected with the declared
code. Each negative control keeps the upstream input byte-for-byte in
`input.kdl` and declares its codes in a separate `expect-invalid.txt`, so no
header line alters the document. The pinned upstream commit, the derivation,
and the declared elisions are in `parse/kdl-spec/PROVENANCE.md`.

`parse/indentation/` and its `invalid/data/` negatives pin a KDL v2 rule the
upstream suite leaves implicit: indentation carries no structure. A newline
ends a node and children exist only inside `{ }`, so an indented line after a
brace-less node is a sibling, not a child. Each input is a spec example with
only the construct under test removed.

## Codegen

`codegen/` holds the generation scenarios. `gen schema` generates the
committed meta-schema entrypoint's processor crate end to end into a
scratch `out/` directory inside the materialized copy — never the
reference crate — and does the same for a committed schema
definition. `--dry-run` prints the generator-owned plan while the
scratch check proves nothing was written; `--check` compares against a
destination holding an injected difference and classifies missing,
changed, and stale generator-owned files as `KDLITH-GEN002`; and a
writing run into a destination holding an unowned file at a
generator-owned path is refused `KDLITH-GEN001` before anything is
written. The reference-generation oracle is
`codegen/gen-meta-schema-oracle`: a multi-step codegen-oracle scenario that
generates the entrypoint's processor twice into scratch trees the
harness requires byte-identical, compares the generated `src/**/*.rs`
and `build.rs` against `pkg/rs/schema-kdl` excluding only the
generated-marker header line, compiles the generated crate in a scratch
workspace materialized from the scenario's committed template with the
canonical meta-schema documents at the sibling path its `build.rs` reads,
and exercises the compiled processor's schema reading — every step judged
by the harness and fail-closed on any difference. The schema-form
companion is `codegen/gen-schema-oracle`: the same step chain over a
committed schema definition (no reference comparison — the reference
processor is the meta-schema form's oracle), with the exercise reading a
committed data document through the generated typed reader and
requiring the `KDLITH-BND008` rejection a value outside the schema's
enum type produces. `codegen/gen-schema-ref-import` runs that chain over
the committed catalog schema itself, which imports a second document and
holds a `ref<T>` field: its exercise reads the schema by suite path
(`KDLITH_FX_SUITE`), never a copy, and resolves each reference against
the reading's linked declarations. `codegen/gen-schema-resolver` runs it
over a schema with computed defaults and a secret provider: its consumer
crate registers a resolver reading a committed values file through the
generated `reader_with_resolver`, and the exercise pins the resolved
records, the context each call receives, the provider's command list
arriving as unexecuted data, and the `KDLITH-BND009` rejection of a
value the file does not hold.

The `codegen/gen-workspace-*` scenarios cover the workspace packaging.
Each single-invocation scenario carries a consumer's root `Cargo.toml`, a
`sources.kdl` declaring the `kdlith` origin at a fixed 40-hex rev, and,
where the state needs one, a `.cargo/kdlith-local.toml`. They pin the
root dependency check (`KDLITH-GEN006` missing, different, local), the
patch file (marker only, unowned refusal, drift), the warning for a
`.cargo/config.toml` an earlier kdlith wrote (`KDLITH-GEN009`), and the
unusable or unknown source. Nothing in them needs the origin to exist: the verb never
fetches. `codegen/gen-workspace-oracle` compiles a
`--kdlith-workspace` crate in a scratch workspace and writes the patch
from an override naming the repository checkout (`KDLITH_FX_REPO`),
and no `.cargo/config.toml` beside it. Its
closure guard runs `cargo metadata --offline --locked` over the
repository's own manifest, walks the normal-dependency resolve graph
from the four crates a schema reader names with `jq`, and requires the
kdlith crates it reaches to equal the patched crate list.

## Scenario format v0

`scenario.json` is a JSON object parsed strictly: an unknown key at any level
is a load error, and a load error fails the scenario rather than skipping it.

| Key              | Required | Type             | Meaning                                            |
| ---------------- | -------- | ---------------- | -------------------------------------------------- |
| `binary`         | yes      | string           | Must be `"kdlith"`, the only supported value at v0 |
| `description`    | no       | string           | Free-form description                              |
| `kind`           | no       | string           | `"codegen-oracle"` selects the multi-step kind below; absent means the single-invocation shape |
| `args`           | yes*     | array of strings | The arguments passed to the binary (see below)     |
| `stdin`          | no       | string           | A file of the scenario whose bytes the run gets on standard input (below) |
| `env`            | no       | object           | Environment variables the run sets, each value a string (below) |
| `source-embedded` | no      | array of strings | `NAME=DIR` pairs: run the scenario as an embedded-equivalence pair (below) |
| `expect`         | one of*  | object           | Positive control                                   |
| `expect-invalid` | one of*  | object           | Negative control                                   |

\* required for the single-invocation shape. A `codegen-oracle` manifest
instead requires `entrypoint`, `crate`, and `steps` (below) and carries
neither `args` nor `expect`/`expect-invalid`.

Exactly one of `expect` and `expect-invalid` must be present in the
single-invocation shape.

### Argument placeholder: `{fx-suite}`

An `args` entry may contain `{fx-suite}`. The harness replaces every
occurrence with the canonicalized suite root before running the binary, so a
scenario can name a committed file outside its own directory instead of
carrying a copy of it. A copy of a canonical file would drift from the file
it stands for; the placeholder makes the scenario read the committed file
itself. For example, with the suite at `tests/fixtures`:

```json
"args": ["read", "{fx-suite}/../../pkg/kdl/schemas/schema/types.kdl"]
```

`{fx-suite}` is the only placeholder an `args` entry may carry (a
codegen-oracle manifest may also use `{fx-repo}`, below). Any other
`{fx-` token in `args` is a load error, so a misspelled placeholder
fails the scenario instead of reaching the binary as a literal path. The
expansion is plain text substitution: the harness interprets nothing
else in `args`.

### Golden placeholder: `{fx-version}`

A golden may contain `{fx-version}`. The harness replaces every occurrence
with the version it was built at (the workspace version every crate shares)
before comparing the golden with the captured stream or file, so a release
that bumps `workspace.package.version` leaves the goldens alone; a binary
that writes any other version still differs byte for byte. The same version
is exported as `KDLITH_FX_VERSION` to every command a scenario runs, for a
declared `diff` that compares against such a golden: ``sed
"s/[{]fx-version}/$KDLITH_FX_VERSION/g" FILE | diff - ACTUAL``, as
`gen-schema-extern-files` does (a command may not spell the token itself,
so the pattern brackets its brace). Use it only for the generator's own
version line; a version a scenario fixes itself (`--crate-version`,
`--kdlith-version`) stays literal.

### Standard input: `stdin`

`"stdin": "FILE"` names a committed file inside the scenario directory,
read when the manifest loads (a missing file is a load error), whose bytes
the run gets on standard input; without the key standard input is empty.
The file is an ordinary file of the scenario's copy too, so it can stand
beside a twin that names the same text as a file entry (`processing/import/stdin-anchored`
against `processing/import/stdin-anchored-file`). Every run of the scenario
gets it, through the binary and through the `fx-kdlith-embedded` helper
(the `--fx-fs mem` lane and an embedded-equivalence pair alike). A `-`
entry reads it: `kdlith vet data --stdin-name data.kdl -` binds it as a
document anchored at the project root under that name, and
`kdlith fmt file -` formats it.

### Environment: `env`

`"env": {"NAME": "VALUE", ...}` sets each variable for every kdlith
invocation of the scenario; a value is a string in which `{fx-suite}` is
the only placeholder, expanded as in `args`. Before the scenario's own
variables are set, the harness removes `KDLITH_WORKSPACE_DIRS` from the
environment the run inherits, so a scenario that does not name it never
sees the developer's checkouts. A relative value is read by kdlith from
the run's working directory, the scenario's copy. A scenario whose `env`
sets `KDLITH_WORKSPACE_DIRS` is left out of the `--fx-fs mem` and
`--fx-fs wasi` lanes (`sets_workspace_dirs` in `src/outcome.rs`): the
workspace layer reads the host's directories, which neither backing
serves, and the WASI CLI never reads the variable.

### Embedded-equivalence pair: `source-embedded`

`"source-embedded": ["NAME=DIR", ...]` makes a single-invocation scenario a
pair. Each NAME is a distinct kebab source name and each DIR a directory
inside the scenario. The harness runs the binary with `args` followed by
`--source NAME=DIR` for each pair, then runs the same `args` through the
`fx-kdlith-embedded` helper, which serves the command line through the CLI
library with each DIR's files registered as the embedded source NAME. The
two runs must agree byte for byte on stdout and stderr and on the exit code;
any difference fails the scenario, naming what differs. The expectation is
then judged against the embedded run. The relation is the oracle: an
embedded source must read exactly as a directory holding the same files.
`harness/source-embedded-detects` proves the comparison fails where it
should before any product scenario relies on it.

### Multi-step kind: `codegen-oracle`

A `"kind": "codegen-oracle"` manifest declares an ordered multi-step run
over processor generation. Every judgement stays harness-side: the
processor under test generates, and the harness compares, compiles, and
exercises. The keys beyond `binary` and `description`:

| Key          | Required | Type             | Meaning                                            |
| ------------ | -------- | ---------------- | -------------------------------------------------- |
| `form`       | no       | string           | `"schema"` (default) or `"meta-schema"`: the definition `gen schema` generates; only the schema form takes `sources` |
| `entrypoint` | yes      | string           | The definition entrypoint; both placeholders allowed |
| `crate`      | yes      | string           | The crate name generation publishes                |
| `sources`    | no       | array of strings | `NAME=DIR` named sources every generate step passes as `--source`; schema form only, never empty |
| `steps`      | yes      | array            | The ordered steps; never empty — a zero-step run is a load error |

Each entry of `steps` is an object carrying exactly one step kind:

- `{ "generate": "out" }` or `{ "generate": { "out": "...", "args": [...] } }`
  — run `kdlith gen schema <entrypoint> --crate <crate> --out <out>`,
  plus `--source NAME=DIR` for each `sources` entry; the object form's
  `args` (optional, never empty, strings only) append after that pinned
  argument shape in declared order, placeholders allowed, so a gen flag
  reaches the processor without a declared command. The harness holds no
  flag whitelist: a flag the processor refuses exits nonzero and fails
  the scenario. A nonzero exit fails the scenario either way.
- `{ "determinism": ["tree-a", "tree-b", ...] }` — require every named
  tree to hold exactly the same files with the same bytes; a difference
  names its path.
- `{ "compare": { "generated": "...", "reference": "..." } }` — require
  the generated tree's `**/*.rs` files to match the reference tree's
  byte for byte, excluding exactly the generated marker header line
  (the marker, its newline, and the blank separator); a missing, extra,
  or differing file fails the scenario naming the file.
- `{ "compile": { "workspace": "ws", "copy": {...}, "command": [...] } }`
  — copy the declared repository crates (`copy.crates`, names under
  `pkg/rs`) into `<ws>/rs/` and, when `copy.kdl` is true, `pkg/kdl`
  into `<ws>/kdl/`, then run the declared command; a nonzero exit fails
  the scenario with the command's streams in the report.
- `{ "exercise": { "command": [...], "stdout-contains": [...],
  "stdout-not-contains": [...], "stderr-contains": [...],
  "stderr-not-contains": [...] } }` — run the declared
  command and judge its exit and stream substrings, as a positive
  control does.

The `{fx-repo}` placeholder expands to the resolved repository root —
an explicit `KDLITH_FX_REPO` override when it names a repository root,
else the nearest one above the suite (the override is re-exported as
`KDLITH_FX_REPO` to the run's subprocesses) — so a compare step can
name the read-only reference tree and a suite materialized under an
external scratch root still resolves the repository. The workspace a
compile step builds exists to satisfy the generated crate's own pinned
layout — its `../<name>` path dependencies and its
`include_str!("../../../kdl/...")` seed includes — so the crate
directories land at `<ws>/rs/` and the schema tree at `<ws>/kdl/`, the
positions the generated manifest already assumes. The scenario's
committed template (its `ws/` directory) carries the workspace manifest
and any consumer crate the exercise step runs.

### Positive control: `expect`

```json
{
  "binary": "kdlith",
  "args": ["--help"],
  "expect": { "exit": 0, "stdout-contains": ["Usage: kdlith"] }
}
```

| Key               | Default | Meaning                                   |
| ----------------- | ------- | ----------------------------------------- |
| `exit`            | `0`     | The exact exit code the run must produce  |
| `stdout-contains` | `[]`    | Substrings that must all appear in stdout |
| `stdout-not-contains` | `[]` | Substrings none of which may appear in stdout |
| `stderr-contains` | `[]`    | Substrings that must all appear in stderr |
| `stderr-not-contains` | `[]` | Substrings none of which may appear in stderr |
| `stdout-golden`   | absent  | A committed file the whole of stdout must equal byte for byte |
| `stderr-golden`   | absent  | A committed file the whole of stderr must equal byte for byte |
| `files`           | absent  | Object mapping a path the run leaves in the scenario copy to a committed golden it must equal byte for byte (a regular file, never a link) |
| `absent`          | absent  | Paths the run must not leave in the scenario copy |
| `scratch-check`   | absent  | Violations the harness must plant and then classify itself (see below) |

#### Scratch check: `scratch-check`

The scenario format cannot plant a violation (materialization refuses
symlinks and special files), so the `scratch-check` block is a
harness-internal hook: after the processor run, the harness plants the
declared entries inside the materialized copy and then classifies the
whole copy against the scenario's source directory with a no-follow
walk.

```json
"expect": {
  "exit": 0,
  "scratch-check": {
    "plant": [
      { "path": "planted-link", "kind": "symlink", "target": "/etc/passwd" },
      { "path": "planted-foreign.txt", "kind": "file" }
    ]
  }
}
```

Each plant names a `path` (relative, inside the scenario, not already
present in the scenario source — a planted violation must be foreign to
it) and a `kind`: `"symlink"` with a non-empty `target`, or `"file"`
(which takes no `target`). The check passes only when the classifier
reports every planted entry as a foreign entry of its planted kind,
reports nothing else, and the captured tree holds the planted link
target, the planted file content, and a fresh mtime — all observed
without following the link. If the classification is ever neutralized,
the expected foreign-entry reports go missing and the scenario fails,
which is what makes it a detection meta-fixture.

### Negative control: `expect-invalid`

```json
{
  "binary": "kdlith",
  "args": ["validate", "input.kdl"],
  "expect-invalid": { "input": "input.kdl" }
}
```

`input` is a relative path inside the scenario directory. It must not be
empty, absolute, or contain `..`. The first line of that file declares the
codes the rejection must report:

```kdl
# expect-invalid: KDLITH-SYN001, KDLITH-SYN002
```

The harness reads that line as raw text. It does not use a KDL parser, so a
malformed input still declares its codes. The rules:

- The first line must start with exactly `# expect-invalid:`. A trailing `\r`
  is tolerated.
- What follows is a comma-separated list of codes, each trimmed of
  whitespace. The list must be non-empty and contain no empty entries.
- The run must exit nonzero, and every declared code must appear in stderr.

A missing, unreadable, or malformed header is a load error, and the scenario
fails.

## How a scenario runs

For each run, the harness creates `<scratch root>/<UTC timestamp>-<pid>/`.
Each scenario directory is copied to `scenarios/<name>/` inside it, refusing
symlinks and special files. The binary then runs:

- with that copy as its working directory,
- with stdin closed,
- with the run's `bin/` helper directory first on `PATH`,
- and with `KDLITH_FX_SUITE`, `KDLITH_FX_KDLITH`, `KDLITH_FX_SCRATCH`, and
  `KDLITH_FX_SCENARIO` exported.

A codegen-oracle run also exports `KDLITH_FX_REPO`, the resolved
repository root (an explicit override when one is set, else the nearest
root above the suite; an inherited value naming a root is honored, a
value naming anything else is a loud failure), to every subprocess its
steps start, and sets
`CARGO_TARGET_DIR` to `cargo-target/` inside the run directory, so the
compile and exercise steps of two suite runs at once never build into
one shared target directory. The directory is torn down with the run.

The `fx-env` helper in `bin/` prints those resolved paths. It fails when run
outside a harness run. The `fx-kdlith-embedded` helper (`NAME=DIR... --
ARGS...`) runs one kdlith command line with each DIR embedded as the source
NAME; a tree it cannot load (a link, a special file, or text that is not
UTF-8) exits 3, which no kdlith exit stratum uses.

A failure report lists every unmet assertion, followed by the captured stdout
and stderr. After the run, the harness removes the scratch directories
through a no-follow, descriptor-relative remover: a symlink is unlinked as a
link and never traversed, only the run's own directory is torn down (sibling
runs are untouched), and anything that cannot be removed — or any foreign
file left beside a kept failure — is printed on stderr as a leftover rather
than silently deleted. The only survivors are failed scenarios kept with
`--fx-keep-failed`.

## Adding a scenario

1. Choose the category, then create `<category>/<scenario-name>/`.
2. Write `scenario.json` with `binary`, `args`, and either `expect` or
   `expect-invalid`.
3. For a negative control, add the input file and make its first line the
   `# expect-invalid:` header.
4. Run the suite. To run just the new scenario, add `--fx-filter <name>`.
