# Workspace architecture and crate boundaries

## The crate stack

Every edge below is a `[dependencies]` entry in a member manifest; a
crate depends only on crates beneath it.

```
diagnostic
  └─ model
       ├─ typed                    (also diagnostic)
       │    └─ shared              (also diagnostic, model)
       ├─ parse
       │    └─ format          (consumed by cli)
       └─ runtime
            └─ engine              (also parse, typed)
                 └─ schema-kdl     (also runtime)
                      ├─ core      (also diagnostic, engine, model, parse, runtime)
                      │    └─ libkdlith        (also typed; cdylib kdlith)
                      └─ codegen
                           └─ cli  (also core, engine, format, model, parse, shared)
                                ├─ kdlith-bin       (binary kdlith)
                                └─ kdlith-fixtures  (also codegen)
shared
  └─ kdlith-abi                    (test tool; loads libkdlith)
```

| Crate               | Path                          | Role                                                                                                                                                                                                                                            |
| ------------------- | ----------------------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `kdlith-diagnostic` | `pkg/rs/diagnostic`           | The diagnostic record, the code registry (`KDLITH-<AREA><NNN>`; a code is never renumbered or reused), the response envelope, and the exit strata. Encodes nothing of its own.                                                                  |
| `kdlith-model`      | `pkg/rs/model`                | Data-only vocabulary: source coordinates, node and symbol identities, origins, bound values, and the items a session yields. No processing logic.                                                                                                |
| `kdlith-parse`      | `pkg/rs/parse`                | The streaming KDL v2 pull parser and writer, with fail-closed limits, and the syntax tree (`tree`) that keeps what the event stream drops — comments, empty lines, slashdashed text, spellings — for the formatter; it accepts exactly what the pull parser accepts, with the same errors. Derived from just-kdl and kdlite; attribution in `src/NOTICE.md` and `src/upstream/`.                                                                                     |
| `kdlith-typed`      | `pkg/rs/typed`                | The typed layer a generated crate is spelled with, and nothing that reads: the traits (`FromValue`, `Shaped`, `LogicalType`, `ItemVariant`), the shapes and declaration macros, `Declarations` and `Handler`, the `kdlith-wire/1` format and its index tables (`WireSchema`, with their layout bytes), and, behind `typed-wire`, the positional decoders and `decode_records`. The engine re-exports it, so a static crate names it through the engine; a shared crate names it through `kdlith-shared`. |
| `kdlith-shared`     | `pkg/rs/shared`               | The runtime of a shared-backend generated crate: it loads libkdlith at run time (`KDLITH_CORE`, then beside the executable, then the platform loader), drives it through `kdlith-abi/1` (`48_core_abi.md`), and types its batches by position through the crate's declarations. It links no engine. |
| `kdlith-format`     | `pkg/rs/format`               | The canonical layout `kdlith fmt` writes: a document's syntax tree (from `kdlith-parse`'s `tree`) rewritten by an optional `Policy` and laid out under the line limits, every result read back and compared with its document before it is returned. It knows no schema: `kdlith-cli` derives the `Policy` from a compiled definition. |
| `kdlith-runtime`    | `pkg/rs/runtime`              | What every processor shares, hand-written or generated: binding frames, context operations and handlers, sessions and the import invocation stack, provenance, export delivery, and the derived-state store. It has no parser.                  |
| `kdlith-engine`     | `pkg/rs/engine`               | The shared processor core: compiles definitions once into catalogs and a processing plan, binds documents through that plan, reads data (`DataReader`), links references, exports, hosts the typed-reader machinery (`src/typed/`), and writes and reads the item stream as `kdlith-wire/1` (`src/wire/`, `47_wire_contract.md`; typed decoding behind the `typed-wire` feature). |
| `kdlith-schema-kdl` | `pkg/rs/schema-kdl`           | The hand-maintained reference processor for schema definitions, and the host of the definition loaders (`seed`, `load_meta_schema`, `load_schema`, and their `_sources`, `_with` and `_with_uses` forms).                                                    |
| `kdlith-core`       | `pkg/rs/core`                 | The reading core: one dependency that re-exports the crates a reading host links (`diagnostic`, `model`, `parse`, `runtime`, `engine`, and `schema-kdl` as `schema`) and none it does not (no codegen, formatter, or CLI), and that owns the compiled-schema cache (`SchemaCache`, `46_compiled_schema_cache.md`). |
| `libkdlith`         | `tools/libkdlith`             | The reading core as a library: `kdlith-core` behind the hand-written C ABI `include/kdlith.h` (`kdlith-abi/1`, `48_core_abi.md`; the callbacks `kdlith-callbacks/1`, `49_core_callbacks.md`), built as `libkdlith.so`/`libkdlith.dylib` beside `kdlith` and as the WebAssembly reactor `kdlith-core.wasm` (`tools/libkdlith/wasm.sh`). |
| `kdlith-codegen`    | `pkg/rs/codegen`              | Deterministic crate generation: one emission model per definition, written under a pinned writer profile, with the ownership manifest that guards writes and reports drift.                                                                      |
| `kdlith-cli`        | `pkg/rs/cli`                  | The clap command tree, one module per verb (`generate`, `vet`, `fmt`, `export`, `inspect`, `list`, `read`, `cache`, `sources`, `changelog`) beside the shared usage, handler, values-file, and reporting modules, and `schema_cache`, which routes the definition loads through `kdlith-core`'s cache when `KDLITH_SCHEMA_CACHE` names a directory.                                       |
| `kdlith-bin`        | `tools/kdlith`                | The binary `kdlith`: a `main.rs` over `kdlith_cli::run()`.                                                                                                                                                                                      |
| `kdlith-abi`        | `tests/tools/kdlith-abi`      | The runner of the ABI scenarios (`tests/fixtures/abi`): it loads libkdlith through `kdlith-shared` and drives both callback forms against the `vet data --format wire` goldens; `wasm.mjs` beside it drives `kdlith-core.wasm` under Node, and `header.c` is the header's compile check. |
| `kdlith-fixtures`   | `tests/tools/kdlith-fixtures` | The fixture harness. It depends on `kdlith-cli` only for its embedded-sources helper (`run_with_sources`) and on `kdlith-codegen` only for the generated-marker constant its oracle comparison excludes; it never interprets its own expectations through the processor under test. |

The Go runtime is no crate: `pkg/go` is the Go module
`github.com/ludvigalden/kdlith/pkg/go`, whose package `kdlith` loads
libkdlith with purego (no cgo), drives it through `kdlith-abi/1` and
types its batches for a package `kdlith gen schema --lang go` writes
(`51_go_package_contract.md`). `tests/tools/kdlith-go` is a Go module
of its own beside it: the runner of the Go scenarios
(`tests/fixtures/go`) and the generated packages they read through
(`gen/`), built by the map's `go` action with `CGO_ENABLED=0`. Neither
is a workspace member; Cargo never sees them.

The TypeScript runtime is no crate either: `pkg/es/core` is the package
`@kdlith/core`, which loads `kdlith-core.wasm`, drives it through the
`kdlith_host` imports and types its batches for a module `kdlith gen
schema --lang ts` writes (`52_ts_package_contract.md`).
`tests/tools/kdlith-ts` beside it runs the TypeScript scenarios
(`tests/fixtures/ts`) under Node through the modules under its `gen/`,
in the map's `ts` action.

A tool that reads a schema depends on that schema's generated crate,
which re-exports the reading, linking, and diagnostic surface it needs;
the generated crate does not depend on `kdlith-core`, so its contract
(`42_generated_crate_contract.md`) is unchanged. `kdlith-core` is the
facade for a host that wants the reading core without a generated
crate, or the compiled-schema cache in front of a generated crate's
`load`: it adds the cache and nothing a reader would not already link,
and the hosts of other languages are meant to share it rather than
each link their own selection of the crates beneath it. They share it
as libkdlith: the same core behind a C ABI, loaded at run time, which
a crate generated with `--backend shared` reads through too
(`42_generated_crate_contract.md`, "The shared backend").

## Where the cycle breaks

The engine compiles definition input that a reader produces; it does
not read definition syntax itself. Reading a definition needs a
processor for the meta-schema, so the loaders live one crate up, in
`schema-kdl`, and `codegen` sits above it because it loads definitions
through those loaders before it emits. The one place the engine reads
definition syntax directly is the seed bootstrap
(`compile_meta_schema`), which compiles the four canonical documents
`schema-kdl`'s build script copies in from `pkg/kdl/schemas/schema/`.
`40_engine_contract.md` ("Self-hosted compilation") states the
equivalence the seed is held to.

## Boundary rules

- **Reusable logic lives in the engine.** Anything both the reference
  processor and a generated processor need — catalogs, binding,
  linking, the data reader, the processor/definition conformance check
  (`KDLITH-GEN003`), the duplicate-argument-binding check
  (`overlap.rs`), the typed reader — belongs in `engine` or `runtime`,
  so every generated processor inherits the same behavior.
  `schema-kdl` holds only the meta-schema's own declarations plus
  glue, and it is the code-generation oracle: generating from
  `pkg/kdl/schemas/schema/schema.kdl` must reproduce it
  (`codegen/gen-meta-schema-oracle`).
- **One data path.** `TypedReader` is a typing adapter over the
  engine's `DataReader`, the reader every data verb uses, so imports,
  profiles, handlers, output policy, and the bound-result cache are
  decided once. Linking has one implementation as well: `vet data`
  and a linked typed reading call `link_reading`, and `export` calls
  `check_reading`, the same pass reporting only the failed links.
- **The formatter knows no schema.** `kdlith-format` depends on the
  parser alone; `pkg/rs/cli/src/layout.rs` turns a compiled
  definition's `layout` rules and binding conventions into the
  `Policy` it applies, and the one rule that changes a reading —
  prose folding — lives in the engine's decoder, so a reading and the
  formatter agree on it.
- **Verbs are thin.** Each `pkg/rs/cli/src/<verb>.rs` loads
  definitions, calls one engine or codegen surface, and maps the
  outcome to an exit stratum. Data goes to standard output and
  diagnostics to standard error; a data verb mirrors its diagnostics to
  standard output as JSON lines only when asked (`--diagnostics
  json`).
