---
description: >-
  Driving a generated typed reader from Rust, Go or TypeScript:
  generating the crate, package or module, the reader constructors and builders, items and
  provenance, linking and reference resolution, value resolution, and
  loading schemas held in memory.
binds_to_depth: main...
binds_to_paths: ["**/*.kdl"]
---

# The typed reader

`kdlith gen schema --out DIR schema.kdl` writes a Rust
crate whose typed reader runs the same data reading `vet data`
performs — imports, profiles, handlers, output policy, and the
bound-result cache are decided by the engine's one data reader. It
links only when asked to (`.link` in Rust, `Complete` in Go, `complete`
in TypeScript), where `vet data` always does: without it a dangling
reference is no error. A
tool depends on the generated crate alone: it re-exports the
reading, linking, and diagnostic surface.

Read on demand:

- generating crates, ownership, drift checking, and packaging —
  `reference/generated_crates.md`
- the reader constructors, host-input builders, and in-memory
  sources — `reference/reader_usage.md`
- items, variants, `site` / `origin` provenance, and slot capture —
  `reference/provenance.md`
- `.link`, `collect`, `resolve`, and `settled` —
  `reference/linking_api.md`
- the value-resolution hook and `--resolve-from` —
  `reference/value_resolution.md`
- `--backend shared`: a crate that loads libkdlith at run time instead
  of linking the engine — `reference/generated_crates.md`
- `--lang go`: a Go package read through libkdlith, built with
  `CGO_ENABLED=0` — `reference/go_packages.md`
- `--lang ts`: a TypeScript module read through `kdlith-core.wasm`
  with `@kdlith/core`, in Node or a browser —
  `reference/ts_modules.md`
