# Changelog

## 0.11.0 (2026-12-22)

One error a mistake; no secret in raw blocks

vet schema refuses a raw block that would show a secret and a required field
nothing binds. A mistake gives one error, where to mend it. Each case of a node
binds as it says; before, a value could be refused or lost.

### Breaking

- Lose no value where cases bind arguments, children or ordinals
- Refuse schemas no document fits; one mistake gives one error
- A raw block may not show a secret, and Rust items print none

### Fixed

- Let several cases read one argument, or bind one field
- Show where a pattern breaks, and blame no closed block

### Performance

- Vet schemas with many cases or many errors far faster

### Security

- Withhold a secret without quotes that starts with { or ;

### Migration

- Bind the field, make it optional or give it a fallback; correct or remove the
  parent, the lookup domain, the prefix or the value that vet schema names.
- Give a raw field sensitivity=secret where vet schema asks for it. Read a
  contribution's values with contribution::<C>(), not from the JSON of a
  TypedItem.

## 0.10.0 (2026-12-22)

Readers keep secrets apart and check references

Generated readers give a secret a type that prints as [redacted], and the Go and
TypeScript readers check references by default. No message or link quotes a
secret. Schemas that would show one, or whose rules can never hold, are refused.

### Breaking

- Readers give a secret its own type and check references
- A schema that would show a secret or cannot resolve is refused

### Migration

- Regenerate, and update the Go or TypeScript package and the core together: an
  older core withholds every secret. Remove Complete: true (complete: true),
  which is now the default; set Local: true (local: true) to read a file whose
  references are declared elsewhere. Read a secret with Secrets: true (secrets:
  true) and Value() (value). Bytes() (bytes()) gives the bytes of an item's
  Payload (payload). inspect schema names the second field of a requires
  constraint other-field, not required.
- Run kdlith vet schema: each refusal names the field. Give a field that takes a
  secret sensitivity=secret too; name items by a field that is not secret; type
  a secret reference as text; declare the domain a reference names; and type a
  list that may be absent as optional<list<T>>.

## 0.9.1 (2026-12-22)

Secrets hold tighter and errors name the fault

A value written without quotes in a secret field is no longer printed. Schemas
no document can fit are refused, errors point at the part at fault, a cache
refresh writes far less, and a registered source is read at its lock entry's
path.

### Changed

- A fallback is held to its bound only where a node can hold it
- A registered source is read at its lock entry's path
- Errors say what was meant, and secret raw text is checked
- No name within a node that feeds a secret is printed
- Words without quotes, or a missing profile, give one error
- A pending payload never prints a secret of a type it may be of
- A cache refresh writes state in proportion to the files it reads
- A schema error points at the part of the declaration that is wrong
- A schema no document can fit is refused, with what was meant
- Nothing a secret raw text names is printed
- A used type and what a codec reads are held to their own rules

## 0.9.0 (2026-12-22)

Stricter schemas and nested secrets withheld

- fmt keeps every comment around a brace and wraps long texts fast
- format date reads calendar dates, and format url names its schemes
- Every bound value is held to the type its schema declares for it
- Reading a document with a very long line no longer slows with its length
- Messages quote nothing within a secret, and ordinals count every key
- A sensitive field inside a value is withheld at any depth
- A schema can say which names within items and texts must be declared
- A misspelled identity field is refused, and exported patterns are plain
- vet schema refuses rules that can never hold and says what it wants
- A union value lands under the variant its case selected
- --include value-sites says where each value inside a value stands
- A rule can be a warning, ask for at least one child, or be unbounded
- A skipped sequence step and an empty block on a leaf are refused
- Object constraints at-least-one-field and a list length bound
- A sequence step with min-occurs 0 is optional instead of raised to 1
- @kdlith/core is prepared for npm and finds the core it carries
- Go packages and TypeScript modules reuse a used schema's types
- Imports through a link out of the tree are refused through host files
- Entries held in memory can be placed so their relative imports resolve
- Wire document items can carry the document's text

## 0.8.0 (2026-12-16)

A shared core with Go and TypeScript readers

- libkdlith reads documents through a C ABI, natively and as WebAssembly
- gen schema --lang go writes Go packages that read through libkdlith
- Compiled schemas can be cached in memory and on disk
- gen schema --backend shared makes crates that load libkdlith at run time
- gen schema --lang ts writes TypeScript modules that read through WASM
- Readings can be written and read as kdlith-wire/1 batches

## 0.7.0 (2026-12-13)

Multi-type references with also-target

- A reference type can resolve to several declaration types

## 0.6.2 (2026-12-11)

Optional identity parts, typed reference targets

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

## Older releases

- 0.4.0 (2026-12-08): Sources through host filesystems, stdin and WASI
- 0.3.2 (2026-11-13): Schemas can no longer take the meta-schema's name
- 0.3.1 (2026-11-12): Generated enum variants follow Rust camel case
- 0.3.0 (2026-11-12): The meta-schema is a schema named schema
- 0.2.0 (2026-11-12): Readings that scale with the tree
- 0.1.1 (2026-11-10): Generator provenance moves into the manifest
- 0.1.0 (2026-11-07): Baseline of the first kdlith development line
