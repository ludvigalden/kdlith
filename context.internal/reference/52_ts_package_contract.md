# The TypeScript runtime and generated TypeScript modules

`kdlith gen schema --lang ts` writes a TypeScript module that reads
documents written in one schema through `kdlith-core.wasm`, the reading
core compiled to WebAssembly (`48_core_abi.md`, "The WebAssembly
build"). It types the core's batches by position (`47_wire_contract.md`)
into TypeScript types generated from the schema. This follows the Go
runtime (`51_go_package_contract.md`) and the owner's decisions of 16
December 2026: one shared core, performance first (any choice that
costs speed carries a measurement), and both callback forms, the
synchronous one and one that waits. A JavaScript host reads through the
same core as every other host and carries no engine of its own.

## The runtime package

The runtime is `@kdlith/core` at `pkg/es/core`: ESM, TypeScript under
`strict`, `exactOptionalPropertyTypes` and `erasableSyntaxOnly` (Node
runs its sources as they are), and no runtime dependencies. Its `.`
export is the runtime and works wherever WebAssembly does. Its `./node`
export adds the operating system's files and a loader from a path, and
takes `node:fs` through `process.getBuiltinModule`, so the package
needs no Node types to compile and no bundler shim in a browser. The
package is prepared for npm and not published yet (Publishing,
below). A generated module imports
it as `@kdlith/core` (or whatever specifier `--ts-runtime` names), and
nothing else of kdlith.

- **Loading the core.** `Core.load(source)` takes a compiled
  `WebAssembly.Module`, the module's bytes, a `Response` (or a promise
  of one), or a URL. A response served as `application/wasm` is
  compiled while it streams (`WebAssembly.compileStreaming`). Anything
  else is compiled from its bytes. `Core.compile(bytes)` compiles
  synchronously where the engine allows a module of this size. From
  `@kdlith/core/node`, `loadCore(path?)` reads the file it is given,
  else the one `KDLITH_CORE_WASM` names, else the `kdlith-core.wasm`
  the published package carries at its root. With none of them (a
  checkout of the source carries none), it fails with `Status.Load`
  and says how to get one. `kdlith_abi_version` is called
  before anything else: a module of another version is refused
  (`Status.ABI`, naming both), and so is one missing an export the
  runtime calls.
- **Instances.** A `Core` holds one compiled module and instantiates
  it lazily: one instance for synchronous readings and replays, and,
  where JSPI is used, a second whose `kdlith_host.request` import is a
  `WebAssembly.Suspending` function and whose `kdlith_read` is wrapped
  in `WebAssembly.promising`. The suspending import cannot be the
  synchronous instance's, since calling it outside a promising frame
  traps. An instance that trapped is set aside and made again at its
  next use. Its WASI imports are answered without any file of the
  machine (one preopened directory `/` that holds nothing), so every
  file a reading reads goes through the host.
- **Opening a schema.** `core.openSchema(source)` compiles a
  `SchemaSource` (the main document's name and text, the imported
  documents by the paths their imports spell, `$NAME/PATH` for a named
  source's, the further entry documents, the context handlers the host
  answers, an optional resolver). With `checkDigest` the core refuses
  texts that compile to another digest (`Status.Digest`, naming both).
  A `Schema` holds its digest and the layout the core reports, and
  opens itself in an instance the first time a reading runs there. The
  handles are freed by `close()` or by a `FinalizationRegistry` once
  the schema is unreachable.
- **Reading.** A reading always reads through the host
  (`READ_HOST_FS`). The host's files are `Host.files`, else the core's
  default `files` (`nodeFileSystem` from `loadCore`), else none, and
  the reading fails at its first file. HANDLER requests go to
  `Host.handlers` by name, and VALUE requests to `Host.value` under
  `ReadOptions.hostValues`. CONTRIBUTIONS is not answered: a schema
  whose contributions a host resolver settles ends its reading with
  `Status.Host`, as from Go. A host that throws (or rejects) ends a file
  request as the reading's I/O failure, and a handler or value request
  with `Status.Host` and the reason, as `49_core_callbacks.md` says.
  The entries are paths, or documents held in memory, never both in
  one reading. A document with a `place` is added at it
  (`kdlith_reader_add_source_in`, which a core that predates it lacks:
  `Status.Unsupported`), so its relative imports resolve.
- **Decoding.** `Cursor` and the batch splitter read `kdlith-wire/1`
  generically. `Decoder`, `Fields`, `List` and `Entries` read a
  record's field block by position, and every mismatch is a `Mismatch`
  naming its path. Diagnostics are `Diagnostic` values from a reading's
  diagnostic items, and from the batch the core hands back with a
  failure (`KdlithError.diagnostics`); `renderDiagnostic` gives the
  command line's text of one. A batch is decoded in the
  instance's memory, inside the call that hands it over, with no copy
  in the synchronous and JSPI forms.

## The host forms

The core calls the host synchronously, through the `kdlith_host`
imports. A JavaScript host's files, handlers and values may answer at
once or with a promise (`Maybe<T>`), and the runtime offers three
forms of reading:

- **Synchronous** (`read`, `collect`). The host answers with values
  only; a promise fails its request. It runs on every engine. A Node
  host reading from `node:fs` and a browser host with its files in
  memory (`memoryFileSystem`) read this way.
- **JSPI** (`readAsync`, `collectAsync`, `asyncForm: "jspi"`). The
  host answers with values or promises. It needs JavaScript Promise
  Integration (`WebAssembly.Suspending`, `WebAssembly.promising`):
  Chromium 137 and later, and the Node 26 the lane runs. The core is
  suspended at each request that waits and resumed with its answer.
  Readings of one core run one after another.
- **Replay** (`readAsync`, `collectAsync`, `asyncForm: "replay"`). The
  host answers with values or promises, on every engine. The reading
  runs synchronously. A request whose answer is a promise is answered
  "not at hand yet" (the core sees a failed request and reads on), and
  answers are cached by request. Once the pass ends, the runtime waits
  for every pending answer and reads again from the start, until a
  pass needs none. Only the clean pass's batches reach the reader.

`HAS_JSPI` says whether the engine has JSPI, and `CoreOptions.asyncForm`
picks the form; the default is JSPI where the engine has it, else
replay. JSPI was chosen as the default because it reads once. Replay
reads once more for each generation of files the host discovers late
(a document whose imports name more files costs a pass per level), and
it calls each handler once per distinct request, since answers are
cached. On the benchmark both cost what the synchronous form costs
(below), so neither is a speed trade. A Node host whose files are on
disk reads synchronously. A browser host whose files come from `fetch`
or a file picker reads with `readAsync`: JSPI in Chromium, replay in
engines without it (Firefox and Safari today). The pause/resume ABI
form (`kdlith_step`) is not offered: the reactor has no thread to run
the reading on, and the module answers `KDLITH_ERR_UNSUPPORTED`
(`48_core_abi.md`).

## The generated module

`gen schema --lang ts [--ts-runtime SPEC] [--ts-integers number|bigint]
--out DIR` writes five files, each beginning `// Code generated by
kdlith; DO NOT EDIT.`:

- `types.ts`: the schema's types and the `Item` union.
- `reader.ts`: a field-name array and a direct decoder per type, the
  processor, and `newReader(schema)`; each declared type's and
  reference type's decoder, `read<T>(d)`, is exported, for a module
  generated from a schema that uses this one.
- `schema.ts`: the embedded texts, `SCHEMA_DIGEST` (a `bigint`),
  `schemaSource()` and `openSchema(core)`, and `checkUses()` where the
  schema reuses a used schema's types.
- `index.ts`: re-exports the three.
- `kdlith-manifest`: the owned paths and the provenance, with `#@ module
  NAME` and `#@ language ts` in place of the crate and packaging lines.
  `--dry-run`, `--check` (`KDLITH-GEN002`) and the unowned-overwrite
  refusal (`KDLITH-GEN001`) are the Rust forms'.

Each file imports the runtime with `import type * as k` (types only)
or `import * as k`, from `@kdlith/core` unless `--ts-runtime` names
another specifier (a path to `pkg/es/core/src/index.ts` in a checkout,
as the lane's modules do). Imports between the generated files end in
`.ts`, as Node's type stripping and `allowImportingTsExtensions` need.

`--lang ts` takes `--ts-runtime`, `--ts-integers`, `--extern`,
`--out`, the reading flags (`--root`, `--source`, `--handler`) and the
modes. Every flag that shapes a Rust crate (`--crate`, `--backend`,
`--kdlith-path`, `--kdlith-version`, `--kdlith-workspace`,
`--crate-version`, `--record-digest`, `--extern-path`) and
`--go-package` is a usage error under it, and so are `--ts-runtime`
and `--ts-integers` without it. A schema with a use no type names is
refused (exit 1, nothing written), as the Go form refuses it. The
meta-schema is refused as a usage error (exit 2): only Rust is
generated for it.

### Used schemas

A schema whose types reuse a used schema's is generated as the Go form
generates it (`51_go_package_contract.md`, "Used schemas"):
`--extern probe=SPEC` names the module specifier of the TypeScript
module generated from the used schema, written verbatim into the
imports (`../probe/index.ts` beside it, or a package name). A typed use
no `--extern` names is `KDLITH-GEN012`.

- The used schemas' texts, at any depth, are embedded by their
  `$NAME/PATH` names, so the core resolves the use from them.
- `probe.Viewport` is the extern module's type, imported with `import
  type * as probe` in `types.ts` and `import * as probe` in `reader.ts`,
  and reads with its exported `readViewport`.
- `checkUses()` compares the extern module's `SCHEMA_DIGEST` with the
  digest of the used schema's wire tables as this module compiles it,
  and calls the extern module's own `checkUses()` where it has one;
  `newReader` calls it after the digest check, so a module whose extern
  module was generated from another version of the used schema throws
  (`kdlith: use probe: the module … was generated from a schema of
  digest …`).

### Names

A type keeps the schema's name; a type that is no TypeScript
identifier fails closed, naming it. A field is a property spelled as
its KDL key (quoted where the key is no identifier), so a value's
properties are the JSON keys of the Rust form's serde serialization.
An enum's member constants are Pascal case, from the same word split
as the Rust translation (`render.rs::enum_variant`). The module-level
names a type would collide with (`SCHEMA_DIGEST`, `Map`, `Array`) are
reserved, and a type spelling one fails closed. The item union is
`Item`, else `ItemKind` when a type is named `Item`. Field tables, and
the decoders of node-local types and inline unions, are unexported.

### Types

| Schema                                   | TypeScript                                                                                                  |
| ---------------------------------------- | ----------------------------------------------------------------------------------------------------------- |
| `String`, `Bool`                         | `string`, `boolean`                                                                                         |
| `Integer`, `U64`                         | `number` (exact to 2^53; a value beyond it is a mismatch), or `bigint` under `--ts-integers bigint`          |
| `Decimal`                                | `k.Decimal`, its spelling (a `string`)                                                                      |
| `ValueExpr`, `raw-kdl`                   | `k.ValueExpr` (a discriminated union on `kind`), `k.RawKDL`                                                  |
| string type, codec                       | a type alias of `string`, or of the codec's output                                                          |
| enum                                     | a union of string literals, and a `const` object of the members by name                                     |
| object, node-local type                  | an interface, one property per schema field, in order                                                       |
| union                                    | a union of one-key objects, `{ variant: value }`, discriminated by the key                                   |
| inline union                             | a union of the member types, the value as itself                                                            |
| reference type, `ref<T>`                 | `k.Ref` (domain, name segments, spelling, qualifiers, context, site)                                        |
| asset type                               | `k.Asset` (location, source, digest)                                                                        |
| `list<T>`                                | `T[]`                                                                                                       |
| `map<K, V>`, declared map                | `Map<K, V>`, its entries sorted by key as the Rust reader's `BTreeMap` holds them (`sortedMap`)              |
| `ordered-map<K, V>`                      | `Map<K, V>`, in the order written                                                                           |
| a `sensitivity=secret` field of type T   | `k.Secret<T>`, inside its `optional` where it has one                                                        |
| `nullable<T>`                            | `T \| null`                                                                                                 |
| `optional<T>`                            | an optional property, `key?: T \| undefined`                                                                |
| a used schema's type `ns.T`              | the extern module's `T`, read with its `readT`                                                              |

`Item` is the union `{ typeName: "Book"; value: Book } | …` of every
type an item node reads, named by the type, or by the node for a node
that declares no `type=`. A reader's callback narrows on `typeName`.
`k.stringify(value)` writes the JSON the Rust form's serde
serialization writes: an object without its absent optional fields, a
union as `{"variant": value}`, an enum as its member, a reference as
its spelling, a `Map` as an object, a `bigint` as a number. The lane
holds its readings to the Go lane's goldens through it.

### The reader

`newReader(schema)` is a `k.TypedReader<Item>` over a schema opened
with `openSchema(core)` (or `core.openSchema(schemaSource())` with
handlers or named sources set). A schema of another digest is refused
(`Status.Digest`) before anything is read. `read(entries, each)` and
`readAsync(entries, each)` give each item in stream order:

- a document starting (its source and path, and under
  `ReadOptions.texts` its text, `FLAG_TEXTS` of `47_wire_contract.md`);
- a record (role, node and type names, a declaration's identity, span,
  site, parent node, document, the `Item` spread into it (its
  `typeName` narrows its `value`) or its `error` as a `MismatchError`, and, under `ReadOptions.sites`, the site of
  each field value and of each list element and map entry, by path:
  `tags`, `tags.0`, `labels.a`; `k.siteOf(record, "tags", "0")`, and under `valueSites` those of the
  values within a value, `body.0.para.text`);
- a diagnostic;
- a link;
- any other kind, with its payload.

`withOptions` and `withHost` make another reader. A reading checks
references unless `ReadOptions.local`, and withholds secrets unless
`ReadOptions.secrets`. `decode(batches,
each)` types batches written elsewhere (`vet data --format wire`).
`collect` and `collectAsync` read whole with links, and
`Reading.resolve(ref)` and `Reading.resolveAs(ref, typeName)` resolve a
reference to its declaration's record or value, or throw a `LinkError`
naming the outcome, as the Rust and Go readers' `collect` and
`resolve` do. Returning `false` from `each` stops the reading. An
exception thrown from `each` stops it and is rethrown once the core has
returned.

A record is typed by the handler of its role, node and type: the
node's first, then the type's. A record no handler takes, or whose
value does not fit, is a `MismatchError` naming the path of what did
not fit, and reading goes on. Values are typed as the Go runtime and
the Rust shared backend type them: an absent optional is `undefined`,
an enum member is matched by name, a union by its key, else by a
spelling's prefix, else by the first variant that accepts it.

The decoders are direct code, one function per type and per object's
fields, reading each field at its position. There is no reflection and
no lookup by name per record. A stream caches each node's handler and
reuses one decoder over the batch's bytes.

## Verification

The fixture suite is the test (`tests/fixtures/README.md`):

- `codegen/gen-ts-*` pin the generator: a module written byte for byte
  (`gen-ts-schema`; `gen-ts-bigint` with `--ts-integers bigint` and a
  `--ts-runtime` path), `--dry-run`, `--check` drift, the
  unowned-overwrite refusal, and the refusals of flags, the
  meta-schema and an untyped `use`; `gen-ts-extern` a module reusing a
  used schema's types through `--extern`, and `gen-ts-extern-missing`
  its refusal without one (`KDLITH-GEN012`).
  `codegen/gen-ts-lane-current` requires each module under
  `tests/tools/kdlith-ts/gen` to be current.
- The TypeScript lane (`relmap run kdlith.ts --with wasi`,
  `tests/tools/kdlith-ts`) runs under the Node relmap provisions,
  against the `kdlith-core.wasm` the `core-wasm` action builds, over
  `tests/fixtures/ts`. It runs typed readings in every form (the
  operating system's files through `node:fs`, the scenario held in
  memory, entries held in memory, every host answer a promise under
  JSPI and under replay), each record equal to the Go lane's golden.
  Sites and links must equal what `kdlith inspect wire` decodes from
  the same batches. It covers references resolved; a handler and a
  value function answering at once and as promises; a reading stopped
  from its callback; loading from `KDLITH_CORE_WASM` and from a
  streamed response; and the refusals (another digest, no core, an
  absent file, another ABI version, a host's error, a handler's
  error, an import through a link out of the tree, which `node:fs`
  answers at once and as promises and the core refuses with
  `KDLITH-LOC002`, and an extern module generated from another version
  of the used schema, `stale-use`). The `extern` scenario reads a
  schema reusing a used schema's types through that schema's own
  module.
- The goldens are the Go lane's, which `codegen/gen-go-oracle` (heavy)
  holds to each schema's static Rust crate, so the TypeScript, Go and
  Rust readings agree through them.
- `relmap check` type-checks `pkg/es/core` and the lane (generated
  modules included) with the TypeScript their manifests pin, and
  formats and lints them with Biome (`biome.json`; the generated
  modules are left to the generator). They are one pnpm workspace at
  the repository root (`pnpm-workspace.yaml`, `pnpm-lock.yaml`), which
  `relmap install` installs.

A smoke run read real schemas' documents through generated modules and
compared each document's record count and outcome with `kdlith vet
data`:

- webprobe: 956 documents agree but three, each an import through a
  symbolic link out of the tree, which the CLI refuses
  (`KDLITH-LOC002`) and a host's files then read; a host's files now
  refuse them alike (`49_core_callbacks.md`, "Confinement").
- uiforge: 372 documents, all agree.

## Measurements

On the cloud session's 4-core x86-64 Linux host, 16 December 2026,
Node 26.13.1, reading the reading benchmark's 100 000-record, 3.4 MB
document (`49_core_callbacks.md`, "Speed"), 110 003 items, best of 5:

| What                                                       | `opt-level = 3` (shipped)    | `opt-level = "z"` |
| ---------------------------------------------------------- | ---------------------------- | ----------------- |
| Typed read, synchronous (`read`)                           | 226 ms                       | 356 to 371 ms     |
| Typed read, JSPI, answers given at once                    | 225 ms                       | 356 to 358 ms     |
| Typed read, JSPI, every answer a promise                   | 221 ms                       | 349 to 355 ms     |
| Typed read, replay, every answer a promise                 | 217 ms                       | 350 to 352 ms     |
| The core's batches alone, no typing                        | 191 ms                       | 313 to 316 ms     |
| Typing the batches alone (`decode`)                        | 23 ms                        | 22 to 27 ms       |
| Typed read with sites                                      | 257 ms                       | 399 to 421 ms     |
| Compiling the module (`new WebAssembly.Module`)            | 6 ms                         | 4.9 to 5.3 ms     |
| Instantiating it                                           | 1.1 ms                       | 1.2 ms            |
| Opening the schema, first in a process                     | 58 ms                        | 47 to 50 ms       |
| Opening it again in the process                            | 1.0 ms                       | 0.56 ms           |
| `kdlith-core.wasm`, raw / gzipped                          | 3.63 MB / 1.20 MB            | 2.43 MB / 856 KB  |

The native readings of the same document: the static Rust crate 177 to
188 ms, the Go package 183 to 186 ms, the core's batches through
libkdlith 173 to 181 ms. The WebAssembly core reads about 10% slower
than native (191 against 173 to 181 ms), and typing adds what it adds
in Go. With three entries (the benchmark's and two small ones) and
every answer a promise, JSPI read in 268 ms and replay in 264 ms.

- **Optimisation level.** The core is built at `opt-level = 3`. Built
  for size it is a third smaller (856 KB against 1.20 MB gzipped) and
  reads about 60% slower. Performance first decides it.
- **Cold start.** A new Node process importing the runtime and a
  generated module takes 27 to 34 ms. Loading the core takes 8 ms,
  opening the schema 48 to 54 ms, and reading a small document 5 ms:
  89 to 101 ms in all. Node compiles WebAssembly lazily, so the first
  schema open pays for compiling the functions it runs. With
  `--no-wasm-lazy-compilation` the load takes 32 to 37 ms and the open
  14 to 15 ms, 76 to 79 ms in all; `--no-liftoff` costs about 2 s.
- **Code cache.** Node offers no WebAssembly code cache to a program
  (V8 caches a module compiled from a streamed response in Chromium
  only), so a Node host compiles the module once per process. A long
  run keeps one `Core`; a browser loads it with `Core.load(url)` to
  stream and cache.
- **Callback forms.** The synchronous, JSPI and replay forms cost the
  same within noise. Suspending at each request costs nothing
  measurable at this size, and replay's second pass is avoided when
  every answer is cached by the time the first pass ends. So all three
  are offered, and the asynchronous default is JSPI where the engine
  has it.

## Publishing

`@kdlith/core` is a member of the kdlith line: `map/lines.kdl` keeps
`pkg/es/core/package.json`'s version in step with the workspace's, since
the package carries the release's WebAssembly core and a generated
module opens its schema only in the core of the kdlith that generated
it. `pkg/es/core/pack.sh WASM OUT` packs it as npm will publish it:
`tsc -p tsconfig.build.json` compiles the sources to `dist/` (JavaScript
with `.js` imports, and declarations; Node strips no types under
`node_modules`), the core is copied to `kdlith-core.wasm` at the root,
and `pnpm pack` writes the manifest with `publishConfig`'s `exports`
(`dist/`) in place of the checkout's (`src/`), so the workspace keeps
reading the sources. The tarball holds `dist/`, `kdlith-core.wasm`,
`package.json` and `LICENSE`.

`map/delivery.kdl` declares the `npm` target (`kind=npm-registry`,
public, `latest` for stable) and the `kdlith-core-npm` artifact
(`kdlith-core-{version}.tgz`), which goes to no target: no release
builds or publishes it. Publishing is two edits once npmjs.com is set
up: `to npm` on the artifact, and `release-build: kdlith.release-build`
in `.github/workflows/relmap.yml`. That action
(`.github/release/build.sh`) runs relmap's own release build on the
decision without the npm artifact, which `relmap release build`
refuses as a kind it does not make, then packs the tarball around the
WebAssembly core it just built, on the runner that builds the files of
no platform. relmap's workflow publishes it through its `release-npm`
action, with provenance from this public repository's OIDC token.

## Not yet

- CONTRIBUTIONS requests (a host resolver settling contributions) are
  not answered, and a contribution's value is not typed.
- A use no type names is refused: it is not resolved when the schema
  compiles, so there is no text to embed. A reused codec type is
  refused.
- The package is not published (Publishing).
- `kdlith_step` is not offered from WebAssembly (above).
