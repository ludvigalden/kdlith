# Changelog

## 0.14.0 (2026-12-27)

Refuse repeats and cycles, word string rules

Breaking: inspect schema shows a string type's lengths as objects, and some Rust
types have new members; see Migration. New: lists can refuse repeats, references
can refuse cycles, and a string type's format and length errors take a message.

### Breaking

- A string type's format and lengths take the author's message

### Added

- Schemas can refuse a repeat in a list and a cycle of references

### Fixed

- The help on an unbound entry fits who writes only documents
- A failed write to standard error no longer panics

### Migration

- Schemas and documents stay as they are. Read min-length and max-length of a
  string type from inspect schema as {"characters": N}, no longer as a number.
  In Rust, box the StringType of a TypeKind::String, set the new members of
  TypeInput::String and ReferenceInput to None, give a match on ConstraintInput
  an arm for Distinct, and take a length of kdlith-schema-kdl's StringType from
  the characters of its Option<StringLength>.

## 0.13.0 (2026-12-24)

Schemas declare more rules, errors read shorter

Schemas carry their own messages and judge text, numbers and counts that code
checked before. Standard error is shorter and shows 100 diagnostics, inspect
node shows how a node is written, and read data reads declarations.

### Breaking

- The Go and TypeScript readers print diagnostics as the CLI does

### Added

- A constraint, a child group and a pattern take a message of your own
- A run says which checks an error left for the next one
- A children rule can warn and carry its own message
- export --plain writes plain JSON objects
- inspect node NAME shows how a node is written
- The JSON of an item names the item it is written in
- duration and byte-size read what people write
- read data reads a declaration by its name
- Constraints and string types can judge a text
- vet schema warns of a field some cases of a type leave out
- An error says how to write the value, and one mistake gives one error

### Changed

- vet schema refuses a map keyed by a type no text is
- Standard error shows 100 diagnostics and counts the rest
- bound takes any number, and above and below leave out the end
- inspect schema gives a string type's pattern as an object
- referenced takes unless=, and self-references no longer count

### Fixed

- read data --state gives the record that the whole document gives
- A missing or extra brace is reported at the likely spot

### Security

- What follows an unquoted secret is withheld from every message

### Migration

- Key the map with String, a string type (pattern "[0-9]+" for numbers), an enum
  or a reference.
- Pass --max-diagnostics all where a script reads every diagnostic from standard
  error.
- Read the min and max of a bound from inspect schema as decimal strings.
- Read pattern.regex where a script read pattern from inspect schema.
- Under referenced, a declaration that only itself refers to is now reported:
  refer to it from outside, or take referenced off its identity.
- In Go, SeverityInfo is SeverityNote. In TypeScript, the severity "info" is
  "note". Nothing kdlith writes has ever carried the old name.

## 0.12.0 (2026-12-22)

A case decides which fallback fills a field

An absent field takes the fallback of the type its case selects, not that of the
node's own type. A child bound by a case may be spelled as a property where
compact=#true says so.

### Breaking

- An absent field takes the fallback of the type its case selects

### Fixed

- A child of a case may be spelled as a property

### Migration

- Where both the node's type and the type a case selects give a field a
  fallback, records now carry the selected type's.

## 0.11.0 (2026-12-22)

One error a mistake; no secret in raw blocks

- Lose no value where cases bind arguments, children or ordinals
- Let several cases read one argument, or bind one field
- Vet schemas with many cases or many errors far faster
- Refuse schemas no document fits; one mistake gives one error
- A raw block may not show a secret, and Rust items print none
- Show where a pattern breaks, and blame no closed block
- Withhold a secret without quotes that starts with { or ;

## 0.10.0 (2026-12-22)

Readers keep secrets apart and check references

- Readers give a secret its own type and check references
- A schema that would show a secret or cannot resolve is refused

## 0.9.1 (2026-12-22)

Secrets hold tighter and errors name the fault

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

## Older releases

- 0.6.1 (2026-12-10): serde pinned to 1.0.230, not the yanked 1.0.229
- 0.6.0 (2026-12-09): Uses rooted at their directory, commit in version
- 0.5.0 (2026-12-08): Schema uses, raw subtrees, extern crates
- 0.4.0 (2026-12-08): Sources through host filesystems, stdin and WASI
- 0.3.2 (2026-11-13): Schemas can no longer take the meta-schema's name
- 0.3.1 (2026-11-12): Generated enum variants follow Rust camel case
- 0.3.0 (2026-11-12): The meta-schema is a schema named schema
- 0.2.0 (2026-11-12): Readings that scale with the tree
- 0.1.1 (2026-11-10): Generator provenance moves into the manifest
- 0.1.0 (2026-11-07): Baseline of the first kdlith development line
