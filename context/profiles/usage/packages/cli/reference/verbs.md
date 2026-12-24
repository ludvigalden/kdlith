# Verbs and exit codes

## Definition verbs

`kdlith vet schema FILES...` compiles schema-definition documents
under the bundled meta-schema, or under the one `--meta-schema FILE`
names. A document another one imports is not named beside it: that
imports it twice (`KDLITH-IMP003`). The meta-schema itself, the schema named `schema`, is vetted
the same way and is recognised by its root: `kdlith vet schema
pkg/kdl/schemas/schema/schema.kdl`. Compilation resolves imports,
links every reference, and walks the documents through the
meta-schema's own bindings; any error exits 1. It resolves every
schema `use`, transitively, and after the `ok:` line prints one line
per use, in declaration order:
`use probe: schema probe version 0 at $probe/probe.kdl via=store digest=sha256:…`
(`via` is `source`, `workspace`, or `store`; `digest` is the checked
pin, or the tree's digest, or `none (REASON)` for a tree that has none,
such as one holding a link). `--check-use` also digests each pinned
use's tree as read without its pin (the host source, else the
workspace checkout, else the store's `origin/<key>`) and warns
`KDLITH-USE005` where it differs from the `kdlith.lock` pin;
`--warnings-as-errors` makes that exit 1.

`kdlith inspect node NAME --schema SCHEMA` shows how a node of that name
is written, which is the place to look before writing a document:

```sh
kdlith inspect node step --schema shop.kdl
kdlith inspect node field            # of the schema language itself
```

It prints a block per declaration of the name, headed by where that one
stands: each argument, property and child with its type, whether it is
required, secret, or filled by a fallback, how often a child may stand,
what each case adds, and the rules over them; then each type those name,
told once. It reads the schema alone and takes the schema inputs (`--schema`,
`--meta-schema`, `--root`, `--source`, `--sources`, `--store`, `--lock`).
Without `--schema` the node is one of the schema language. A name the
schema does not declare is `KDLITH-CLI001`, with the names near it. The
text is for reading, not for parsing: a program reads the schema's items
(`inspect schema`) or a type's JSON Schema (`export schema`).

`kdlith list types|nodes --schema SCHEMA` prints a definition's types or node
declarations. `kdlith list items` lists the items a data reading
yields.

## Data verbs

Every data verb takes `--schema SCHEMA` and one or more entry
documents:

```sh
kdlith vet data --schema shop.kdl orders.kdl
kdlith inspect data --schema shop.kdl --view bound orders.kdl
kdlith read data --schema shop.kdl --entry catalog.kdl orders.kdl order-1
kdlith cache refresh --state .kdlith --schema shop.kdl orders.kdl
kdlith export --schema shop.kdl --emit Card --format ndjson orders.kdl
```

`export --plain` writes each item as the plain JSON object of its fields,
the one `export schema` describes, without kinds, node or provenance.

`export --lazy` binds only the nodes the emitted type can come from
and links nothing, so it requires `--emit TYPE` and `--scope local`;
without either it is `KDLITH-CLI001`. Every data verb takes
`--threads N`.

`vet data` under complete scope reads each raw subtree whose binding
names a used schema with that schema, resolving the use as `vet schema`
would: the used schema's own codes are reported at host positions with
a note naming it, and a subtree that conforms records what validated it.
A used schema that cannot be resolved is `KDLITH-RAW003`;
`--allow-unvalidated-raw` makes it the note `KDLITH-RAW004`, and
`--scope local` validates nothing. No other verb validates raw subtrees.
The raw text of a secret field is read too: each error keeps its code and
position and quotes nothing of the text.

A command whose standard output is closed by its reader, as by `head`,
stops writing and reports no error; an export or an item stream cut off so exits 1.

`export --emit TYPE` writes the records and declarations of a type;
`--emit roots` writes those of the entry documents' top-level nodes, which
is nothing where they are `role=container`.

`read data FILE ID` prints the record of FILE whose `id` field is ID, or
where there is none the declaration of that name, spelled as `list items`
prints it. A name that declarations of several domains share needs
`--domain NAME`, which looks only among the records of that type and the
declarations of that domain (the second word of a `list items` line). Of
several in one domain, as where an import shares the name, FILE's own is
meant, and where FILE has none they are refused with their places.
Under `--scope local` or `--scope NAME` declarations are not looked among.
The `--entry` documents bind first, so their declarations are visible to
it and imports and numbering match. `--state DIR` restores the record from a snapshot
`cache refresh` wrote instead of replaying. `--scope local|complete|NAME`
(default `complete`) selects the partition the lookup consults: every
`(target, scope)` partition the resolver settled under `complete`, the
scope-less partition under `local`, and only the partitions of scope
`NAME` under any other kebab-form name (a malformed name is
`KDLITH-CLI001`); a record is found under each, and the scope never
gates the exit.

## The wire: vet data --format wire, inspect wire

`vet data --format wire` writes the item stream as `kdlith-wire/1`
batches instead of JSON lines: binary, each batch a 24-byte header
(the magic `KDLW`, the version, flags, the item count, the body
length, and the schema's digest) and its items, with nodes, types,
fields, enum members and union variants by index. It is what the Go
and TypeScript readers decode, and their golden tests read it.
`--include sites|value-sites|origins|links|texts` (repeatable) adds each
value's site, those of the values within a value too, each field's origins, the reading's links after its items, or
each document's text at the end of its document item (`inspect wire`
prints it as the document's `text`);
`--include` without `--format wire` is `KDLITH-CLI001`. Diagnostics
and the exit are `vet data`'s.

`inspect wire --schema SCHEMA [FILE]` reads batches (from `FILE`, or
standard input when it is absent or `-`) under the schema they were
written for and prints each item as the JSON line `vet data` prints,
names restored, a record's `sites` and the `link` items when the
batches carry them. An item of a kind it does not know is skipped and
counted on stderr. Bytes that are not whole batches are
`KDLITH-WIR001`; a batch written under another schema's digest is
`KDLITH-WIR002`, refused before any of its items.

```sh
kdlith vet data --schema shop.kdl --format wire orders.kdl > orders.wire
kdlith inspect wire --schema shop.kdl orders.wire
```

## export schema

`kdlith export schema --schema SCHEMA --type NAME [--format json-schema]`
prints the JSON Schema (draft 2020-12) of one declared type: a
document a tool's `input_schema` takes as it is. It reads the schema
only, never data, so it takes the schema inputs (`--schema`,
`--meta-schema`, `--root`, `--source`, `--sources`, `--lock`) and no
entry documents; the schema loads with complete checking, as `list
types` loads it. It needs no code generation, so the WASI build runs it.

```sh
kdlith export schema --schema shop.kdl --type Order
```

`--type` names a declared type, a built-in, an instantiation as the
schema renders it (`Page<String>`), or `NS.Type`, a type a used schema
declares. A name no schema declares is `KDLITH-SCH001`; a generic
declaration, whose parameters are open, is `KDLITH-EXP004`. `--format`
takes only `json-schema`; any other value is `KDLITH-CLI003`.

A raw subtree field (`raw-kdl`) is a string with `contentMediaType`
`application/kdl`: its KDL text. When every raw binding that fills it
names the same used schema, its `description` says so (`KDL validated
by used schema probe (profile desktop)`); where they differ it says
nothing.

The output is one pretty-printed JSON document on standard output,
byte for byte the same for the same schema: `$defs` in name order,
every other member in declaration order. `export` itself keeps its
grammar (`--emit`, `--format ndjson`, entry documents); `export schema`
is told apart before it, and only when the line has no `--emit` and has `--type`, a
help flag, or no `--format` (so a forgotten `--type` is named), so a data document named `schema` still exports
(`export schema --schema S --emit T --format ndjson`) and no `export`
command line changes. `kdlith
help export schema` prints its help.

```json
{
  "$schema": "https://json-schema.org/draft/2020-12/schema",
  "title": "Row",
  "type": "object",
  "properties": {
    "token": { "type": "string", "writeOnly": true },
    "size": { "type": ["integer", "null"] }
  },
  "required": ["token", "size"],
  "additionalProperties": false
}
```

The mapping is in the data package's `reference/export.md`.

## fmt

`kdlith fmt file|schema|data|auto FILES...` writes documents in the
canonical layout, replacing each file whose text differs. `file` needs
no schema; `schema` formats schema definitions under the layout rules
of the bundled meta-schema (or `--meta-schema FILE`); `data --schema
SCHEMA` formats data documents under that schema's. A directory names
every `.kdl` file under it, its hidden entries passed over; `-` reads
standard input and prints to standard output.

`auto` formats documents of many schemas in one run, as a tool that
knows which schema governs which file asks (relmap's `core.kdl-format`
check, from a map's classes). Each document is read under the schema
the nearest `--schema=FILE` before it names, and `--schema=` names
none; a document under no schema is formatted as a schema definition
when its first node is `schema`, else by the layout alone. Each schema
is compiled once. Options come before the documents: any later
argument that starts with `-` and is neither `-` nor `--schema=FILE`
is `KDLITH-FMT004`.

```sh
kdlith fmt file map/
kdlith fmt data --schema shop.kdl --check orders.kdl
kdlith fmt schema --stdout shop.kdl
kdlith fmt auto --check --schema=shop.kdl orders.kdl --schema= shop.kdl notes.kdl
```

- `--check` writes nothing and reports each document whose text
  differs (`KDLITH-FMT001`, exit 1); `--stdout` prints each formatted
  document instead of writing it. The two exclude each other.
- `--width N` and `--content-width N` set the line limits for the
  whole run, over the schema's: a line at indentation `i` ends by
  column `min(width, i + content-width)` wherever a break can fall
  (defaults 100 and 80).

The layout depends only on what the document holds: its nodes,
values, and comments, where its empty lines fell, and which strings
were written bare. Formatting is idempotent, never changes a value,
and is verified before anything is written: the result is read back
and compared with the document, and a layout that would not read back
as the document is reported (`KDLITH-FMT002`) and nothing is written.
A file is replaced in one step (written beside it, then renamed over
it); a write that fails is `KDLITH-FMT003`. A document that is not
KDL v2 fails as `read file` fails it. The layout itself, and the
schema rules that steer it, are in the `authoring` package's
`reference/layout.md`.

## sources

`kdlith sources plan --sources FILE [--store DIR]` prints one JSON line
per origin source: `source`, `origin` (`git`, `rev`, `path`), `pinned`
(its digest or `false`), `target` (its path under the store), and
`materialised`. `sources verify` re-hashes each stored origin tree,
one line per origin with `status` `verified`, `unpinned`, `mismatch`
(`KDLITH-LOC007`, exit 1), or `absent` (`KDLITH-LOC006`, exit 1) and
the tree's `digest`. `sources list` prints every source with its
`kind`, who `declared` it (`manifest` or `host`), `pinned`, the
`digest` of the tree a reading reads (the value to pin it by), and
`overridden`; a source a `kdlith.lock` declares is `declared` `lock`.
Without `--sources`, `plan` and `verify` read the lock (`--lock FILE`,
else `kdlith.lock` in the root), and with neither are `KDLITH-CLI001`.

`kdlith sources lock [--lock FILE] --store DIR` pins each origin the lock
declares to the digest of its tree at the store's unpinned
`origin/<key>`, one JSON line per origin in name order:
`{"source":…,"target":"origin/<key>","pinned":"sha256:…","previous":<pin|false>,"status":"pinned|repinned|unchanged"}`.
It rewrites the lock in place, atomically and only when a pin changed,
preserving every other byte: an existing `pinned` value is replaced,
otherwise one `pinned "sha256:…"` line is inserted after the `origin`.
An absent tree is `KDLITH-LOC006` and writes nothing; it never reads or
writes the store's `sha256/`. Without a lock it is `KDLITH-CLI001`.
Nothing is fetched.

## gen

`gen schema` requires `--out DIR` before the definition documents, each
of which generates a module named after its file: letters, digits and `_`
only before the `.kdl`;
`--crate NAME` names the published package and defaults to the
schema's name with the `-kdl` suffix. `--dry-run` prints the
plan and writes nothing; `--check` compares the generated tree
against `--out` and reports drift (`KDLITH-GEN002`) without writing;
the two modes exclude each other. A write over a path the run's
manifest does not own is refused (`KDLITH-GEN001`). Both forms take
the packaging flags `--kdlith-path PATH` / `--kdlith-version VER`
(mutually exclusive) and `--kdlith-workspace`, which excludes the
other two; with no packaging flag the manifest names the kdlith
crates as sibling paths beside `--out`, and a writing run whose
sibling layout resolves to no kdlith crate is refused before
anything is written (`KDLITH-GEN008`, one record per unresolvable
dependency). The flagless default is a contract, not a fallback: it
resolves only when the generated crate sits beside the kdlith crates
themselves, and a consumer generating anywhere else passes
`--kdlith-path` to point at them (the refusal message says so).
`gen schema` additionally takes `--root`, `--source`, and
`--handler`.

Both forms take `--crate-version VER`, which writes the crate's
`version` (`2.3.4` verbatim) or, as `workspace`, `version.workspace =
true`, so the crate carries no version of its own; `workspace` needs
`--kdlith-workspace` (otherwise the run is refused before anything is
written), and with no flag the generator's own version is written, as
before. `--record-digest` records the definition's digest in the
manifest, which a crate needs before another `gen schema` can name it
with `--extern`.

`gen schema --extern NAMESPACE=CRATE` (repeatable) reuses the types a
used schema's `as=` namespace names in typed fields from that schema's
own generated crate. The generated crate depends on CRATE, re-exports
each reused type as `pub use <crate>::types::Name as NamespaceName`, and
never declares it again. CRATE is a member of the `--kdlith-workspace`
workspace, found among the directories beside `--out` and named
`{ workspace = true }`, or the crate at `--extern-path NAMESPACE=DIR`,
read relative to `--out` and written verbatim as `{ path = "DIR" }`. A
typed use no `--extern` names is `KDLITH-GEN012`; a crate found nowhere
is `KDLITH-GEN011`; a crate whose manifest records another definition
than the used schema resolves to now (another name, version or digest,
or no digest) is `KDLITH-GEN010`. A used schema's own typed uses need
no `--extern`: its crate already holds their types, and its manifest
must record each one's definition as it resolves now (`KDLITH-GEN010`
otherwise). NAMESPACE may also be the path of such a use,
`--extern probe.units=CRATE` (and `--extern-path probe.units=DIR`),
to name its crate apart from another use of the same namespace; each
segment must be kebab-case (`KDLITH-CLI001`, exit 2). A
reused type in an inline union is `KDLITH-GEN013`, a reused type whose
own name another type of the crate has is `KDLITH-GEN014`, and extern
crates that disagree are `KDLITH-GEN015`. A use only raw bindings and
validation name needs no `--extern`, and generates as if it were not
there.

`gen schema --backend shared` (default `static`) generates a crate
that links no engine: it depends on `kdlith-shared` alone, embeds the
schema's texts and digest, and reads through libkdlith loaded at run
time (`KDLITH_CORE`, else beside the executable, else the platform
loader; see the typed reader's generated-crates reference). Several
entry documents and documents read from a named source (`--source`)
are embedded as they are read. The meta-schema and a schema with a
`use` are refused for it (exit 1, nothing written).

`gen schema --lang go` (default `rust`) writes a Go package instead of
a crate: `types.go`, `reader.go`, `schema.go` and the ownership
manifest under `--out`, reading through libkdlith with the Go runtime
`github.com/ludvigalden/kdlith/pkg/go` and buildable with
`CGO_ENABLED=0` (see the typed reader's Go packages reference). The
package is named by `--go-package NAME` (lowercase letters and digits,
a letter first, no Go keyword; exit 1 otherwise), else by the schema's
name with its letters and digits lowercased; `--go-package` without
`--lang go` is a usage error (exit 2), and so is any flag that shapes a
crate under it (`--crate`, `--backend`, `--kdlith-path`,
`--kdlith-version`, `--kdlith-workspace`, `--crate-version`,
`--record-digest`, `--extern-path`). `--dry-run`, `--check`
(`KDLITH-GEN002`) and the unowned-overwrite refusal (`KDLITH-GEN001`)
behave as for a crate, and `--root`, `--source` and `--handler` are
read the same way. `--extern NAMESPACE=IMPORT` names the import path of
the Go package generated from a used schema whose types the schema
reuses (a typed use without one is `KDLITH-GEN012`); the used schema's
text is embedded with the schema's own. The meta-schema and a schema
with a use no type names are refused (exit 1, nothing written).

`gen workspace --sources FILE [--root DIR] [--kdlith-source NAME]`
checks a consuming cargo workspace against the kdlith source the
sources manifest declares (default name `kdlith`): it prints the
`[workspace.dependencies]` lines a generated schema reader needs, each
`kdlith-<crate> = { git = "<git>", rev = "<rev>" }`, reports a line
that is missing, different, or local (`KDLITH-GEN006`), and writes the
owned `.cargo/kdlith-local.toml`, which cargo applies only through
`cargo --config`. A `.cargo/config.toml` an earlier kdlith wrote is
warned about (`KDLITH-GEN009`) and left alone. `--dry-run` and
`--check` behave as on the other forms; see the typed reader's
generated-crates reference for the patch file and the one-time cache
seed.

## core path

`kdlith core path` prints the absolute path of the reading core,
libkdlith (`libkdlith.so`, `libkdlith.dylib`, `kdlith.dll`), that this
kdlith was shipped with: the file beside the running binary, links to
the binary resolved, printed once it loads and speaks this kdlith's
`kdlith-abi` version. A host or a packager asks it where the library
is; a crate generated with `--backend shared` loads that library at
run time. A library that is missing, does not load, or speaks another
ABI version is `KDLITH-CLI005` (exit 1), naming the path and the
reason.

## changelog and --version

`kdlith changelog [--target TARGET]` prints one of the relmap export
targets the binary embedded when it was built, and `kdlith --version`
prints the version it presents. The build asks relmap for both when it
finds relmap (`RELMAP_BIN`, or `relmap` on `PATH`; `RELMAP_BIN=` set
empty builds without it): the embedded targets are relmap's full export
of the repository's `changelog/` records — `markdown` (the default,
the same text as the root `CHANGELOG.md`), `ndjson` (one JSON record
per line), `index` (`changelog.index.json`), and `metadata`
(`changelog.metadata.json`) — and the version is what
`relmap version tools/kdlith` reports. `--version` appends the git
commit the binary was built from as build metadata, `+g<12 hex>` (or
`.g<12 hex>` after metadata the version already has), so
`kdlith 0.5.0+unknown.aeddd873ee4a.g627692227f39` names its commit.
The commit is the HEAD of the source tree's own repository and does not
reflect uncommitted changes; a build outside a git work tree omits it. Each target is written out
unchanged, byte for byte. An unknown target is an argument fault
(exit 2). A build without relmap still succeeds: `--version` prints
the Cargo version (with the commit), and `changelog` fails with `KDLITH-CHG001`
(exit 1) on every target. A relmap that is found but fails fails the
build.

## Exit strata

- 0 — success, including warnings-only runs (a warning fails the run
  under `--warnings-as-errors`; a note never does)
- 1 — a diagnostic or gate failure the run reports (binding, link,
  export delivery, drift check, generation refusal, cache fault,
  changelog data unavailable, an unformatted document under
  `fmt --check`, a core library `core path` cannot use)
- 2 — an argument fault (`KDLITH-CLI001` through `KDLITH-CLI004`),
  reported before any document is read

Inspect views keep the show-then-fail rule: every printable item or
view line is written, then the exit follows the diagnostics.
