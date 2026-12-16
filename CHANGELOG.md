# Changelog

## 0.8.0 (2026-12-16)

A shared core with Go and TypeScript readers

libkdlith, a C ABI over the reading core, ships beside kdlith, and
kdlith-core.wasm beside it for JavaScript. kdlith gen schema writes Rust crates,
Go packages and TypeScript modules that read through it.

### Added

- libkdlith reads documents through a C ABI, natively and as WebAssembly
- gen schema --lang go writes Go packages that read through libkdlith
- Compiled schemas can be cached in memory and on disk
- gen schema --backend shared makes crates that load libkdlith at run time
- gen schema --lang ts writes TypeScript modules that read through WASM
- Readings can be written and read as kdlith-wire/1 batches

## 0.7.0 (2026-12-13)

Multi-type references with also-target

A reference type can name further declaration types with also-target=, so one
lookup domain that holds several types resolves a name to any of them. A
single-target reference is unchanged: a name held only as another type is still
KDLITH-REF001.

### Added

- A reference type can resolve to several declaration types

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

- Pin serde 1.0.230, as 1.0.229 is yanked

## 0.6.0 (2026-12-09)

Uses rooted at their directory, commit in version

- List an enum's members when an unknown value is near none of them
- A module-path use is rooted at the directory before its file
- Name the git commit a kdlith build was made from in --version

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

## Older releases

- 0.2.0 (2026-11-12): Readings that scale with the tree
- 0.1.1 (2026-11-10): Generator provenance moves into the manifest
- 0.1.0 (2026-11-07): Baseline of the first kdlith development line
