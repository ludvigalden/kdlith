# Changelog

## 0.6.2 (2026-12-11)

Optional identity parts, typed reference targets

An absent optional field an identity composes is left out of the name instead of
refused as missing. A reference resolves only to a declaration of its target=
type; a name held only as another type is KDLITH-REF001, which names that type.

### Fixed

- An absent optional identity component is left out of the name
- A reference resolves only to a declaration of its target type

## 0.6.1 (2026-12-10)

serde pinned to 1.0.230, not the yanked 1.0.229

serde and serde_derive 1.0.229 were yanked on crates.io, so a fresh resolve of
kdlith 0.6.0's crates could not select them. kdlith now pins serde 1.0.230.

### Fixed

- Pin serde 1.0.230, as 1.0.229 is yanked

## 0.6.0 (2026-12-09)

Uses rooted at their directory, commit in version

A module-path use is rooted at the directory before its file, so a checkout, a
host source and the store read one tree; root-rooted imports must move.
--version names the build's commit. An enum refusal lists the members.

### Breaking

- A module-path use is rooted at the directory before its file

### Added

- List an enum's members when an unknown value is near none of them

### Changed

- Name the git commit a kdlith build was made from in --version

### Migration

- Rewrite a rooted (/) or ../ import of a lockless module-path use relative to
  its source path, the directory its path names before the file, or declare a
  kdlith.lock entry for the repository without path= to keep the repository root
  as the source.

## 0.5.0 (2026-12-08)

Schema uses, raw subtrees, extern crates

- A link swapped into a confined path after its check is refused
- The engine's compile-input Construct enum is non-exhaustive
- Project a type to a JSON Schema with kdlith export schema
- Generate a host crate that reuses a used schema's generated types
- Typed-reuse refusals carry the codes GEN013 to GEN015
- A data reading compiles the governing meta-schema once, not twice
- Embed another schema's syntax as a raw subtree, validated against it
- A regex format's JSON Schema says it is a Rust regular expression
- Use another schema's types without copying them, pinned by kdlith.lock
- The selector format accepts the full Selectors Level 4 grammar
- Eight semantic string formats, from durations and URLs to CSS selectors
- The engine's compile-input SourceInput enum is non-exhaustive
- A change below a used schema is caught at every depth
- The WASI module is 8% smaller, and the lane prints its size

## 0.4.0 (2026-12-08)

Sources through host filesystems, stdin and WASI

- Build kdlith-cli without code generation for wasm32-wasip1
- Read every source through a filesystem backing a host can replace
- Read a data document from stdin, anchored at a directory of a source
- Run kdlith on wasm32-wasip1 with native results across the fixture suite
- Format documents of many schemas in one run with kdlith fmt auto
- Format documents in one canonical layout with kdlith fmt
- Keep a symbolic link a link when kdlith fmt formats through it
- Order fields as declared, steer layout by schema, read prose folded
- Note only unpinned origin sources as unpinned, never a dir source
- Write the local kdlith patch to an opt-in cargo config

## 0.3.2 (2026-11-13)

Schemas can no longer take the meta-schema's name

- Refuse a schema definition named `schema` with `KDLITH-SCH024`, naming the
  file and the reserved word, instead of reading it as the meta-schema

## 0.3.1 (2026-11-12)

Generated enum variants follow Rust camel case

- Spell a generated enum variant in UpperCamelCase from the value's words, split
  at underscores and dashes, so `not_assessed` reads as `NotAssessed` while
  parsing and serialization keep the exact value strings

## 0.3.0 (2026-11-12)

The meta-schema is a schema named schema

- Replace the kdlith dialect with the schema meta-schema: `dialect kdlith`
  documents become `schema schema`, `gen|vet|inspect dialect` become
  `gen|vet|inspect schema`, and `--dialect` becomes `--meta-schema`
- Rename `kdlith-superproc` to `kdlith-schema-kdl`, which reads the canonical
  documents from its kdlith checkout at build time and so builds only as a git
  or path dependency
- Name a generated crate `<schema>-kdl` when `--crate` is not given

## 0.2.0 (2026-11-12)

Readings that scale with the tree

- Link a reading through a hashed identity index: `LinkInputs::new` takes the
  definition, `link_reading` and `check_reading` take the inputs alone, and a
  link's candidates are shared index entries
- Keep nothing of a reading beyond its stream: `read_entry_contexts` returns
  each entry's context without its records
- Read on demand with `ReadOptions::with_demand`, the typed reader's
  `demanding`, and `export --lazy`: bind only the nodes the wanted record types
  can come from
- Bind the documents an import fans out to on several threads with
  `ReadOptions::with_threads` and `--threads N`, with the same stream
- Print the changelog and version from relmap at build time
- Present every relmap export target from `kdlith changelog`
- Lay out generated use lists exactly as rustfmt does
- Replay a repeated invocation exactly as binding gives it: its own
  source-context values, provenance, and container nodes
- Locate spans through a line-start index
- Build binding tables and patterns once per definition
- Find a repeated invocation by its path
- Write item streams and exports in blocks
- Check bound values without copying them
- Scan runs of plain bytes at once
- Find a typed reading's links by site

## 0.1.1 (2026-11-10)

Generator provenance moves into the manifest

- Record the generator provenance in the manifest, not in every file

## Older releases

- 0.1.0 (2026-11-07): Baseline of the first kdlith development line
