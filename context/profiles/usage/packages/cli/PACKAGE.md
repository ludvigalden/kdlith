---
description: >-
  Invoking the kdlith command-line tool: the verb tree, the shared
  inputs every schema- and data-reading verb takes, exit codes, and
  the seven inspect views with their output formats.
binds_to_depth: main...
---

# kdlith CLI usage

kdlith is a single binary with nine verbs, all implemented:

- `gen schema` — generate a Rust processor crate from a schema
  definition
- `vet schema|data` — compile a definition or bind data
  documents against a schema and report every diagnostic
- `fmt file|schema|data` — write documents in the canonical layout,
  or check that they are
- `export` — write typed records as NDJSON; `export schema` prints a
  declared type's JSON Schema
- `inspect schema|data` — show a reading seven ways with
  `--view`
- `inspect node NAME` — show how a node is written: its arguments,
  properties and children, with their types and rules
- `list types|nodes|items` — list a definition's types and nodes, or
  a data reading's items
- `read data` — read one record or declaration by name, optionally from a cached snapshot
- `cache refresh` — cache bound results and context snapshots for a
  state directory
- `changelog` — print the release notes embedded at build time
- `help` — verb help

Definitions and data are KDL v2 documents. `vet` and `inspect` print
their item streams to standard output and their diagnostics to
standard error; an error exits nonzero after everything printable has
been shown.

Read on demand:

- every verb's arguments, `fmt`'s modes and limits, and the
  exit-code strata — `reference/verbs.md`
- the inputs shared across verbs (`--schema`, `--root`, `--source`,
  `--profiles`, `--scope`, `--max-invocations`,
  `--threads`, `--resolve-from`, and the export sensitivity policy
  and `--lazy`) — `reference/host_inputs.md`
- the seven `--view` outputs, their applicability, and ordering —
  `reference/inspect_views.md`
- the key tables for decoding each view's JSON lines —
  `reference/inspect_view_formats.md`

Authoring definitions and data documents, the typed reader and the
diagnostic codes are the `authoring`, `data`, `typed_reader` and
`diagnostics` packages, which activate once the session reads a `.kdl`
file; their minimal documents are in the `authoring` and `data`
packages' `examples/` directories.
