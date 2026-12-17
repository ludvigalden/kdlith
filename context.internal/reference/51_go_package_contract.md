# The Go runtime and generated Go packages

`kdlith gen schema --lang go` writes a Go package that reads documents
written in one schema through libkdlith, the reading core loaded at
run time (`48_core_abi.md`), and types the core's batches by position
(`47_wire_contract.md`) into Go types generated from the schema. The
decision of 16 December 2026: the Go tools that read kdlith schemas
(Rig reads relmap's map, agentenv reads `.brief.kdl`) should read
through the same core as every other host, build with
`CGO_ENABLED=0`, and carry no engine of their own, as a crate
generated with `--backend shared` does (`42_generated_crate_contract.md`,
"The shared backend").

## The runtime module

The runtime is the Go module `github.com/ludvigalden/kdlith/pkg/go`,
whose one package is `kdlith` (`pkg/go/kdlith`). It is a module of its
own in a subdirectory, so the Cargo workspace is untouched, Go's
tooling sees one module with one dependency (`purego`), and a release
can tag it as `pkg/go/vX.Y.Z` beside the repository's `vX.Y.Z`. A
generated package imports it as `kdlith`; nothing else of kdlith is a
Go dependency.

- **Loading the core.** `kdlith.Load()` loads the core once per
  process: the file `KDLITH_CORE` names, and nothing else when it is
  set; else the path `kdlith core path` prints for the `kdlith` on
  `PATH` (the library a release archive carries beside the binary);
  else it fails with `StatusLoad`, saying both ways to get one and
  that a relmap repository pins kdlith (`configure kdl.kdlith { pin
  "X.Y.Z" }`) to have relmap install both. `kdlith.Open(path)` loads a
  given file. The library is opened with `purego` (`dlopen` with
  `RTLD_NOW|RTLD_LOCAL`, no cgo, no C toolchain at build time), and
  `kdlith_abi_version` is the first symbol looked up: a library of
  another version is refused (`StatusABI`, naming both versions)
  before any other is. The loader exists on Linux and macOS; on other
  platforms the package builds and every load fails, naming the
  platform (FreeBSD does not build: `purego` needs cgo there).
- **The C mirrors.** `kdlith_str`, `kdlith_pair`,
  `kdlith_schema_options` and `kdlith_read_options` are mirrored field
  for field in `abi.go`, with compile-time assertions of their sizes
  (176 and 72 bytes for the two option structures) on 64-bit targets;
  purego passes every argument as a word, so structures go by pointer
  and nothing is passed or returned by value. Each call whose failure
  is read through `kdlith_last_error` runs with the goroutine locked
  to its thread, so the error is the call's.
- **Go memory the core reaches.** A goroutine's stack moves when it
  grows or shrinks, and the core keeps no Go pointer past the call
  that receives it, so every piece of Go memory it is handed must stay
  in place for that call. Two routes reach it. A pointer passed as an
  argument (an out-parameter such as `&handle`, the bytes of a path, a
  source or an answer) is an `unsafe.Pointer` converted to `uintptr` in
  the argument list of the call to `call`, the one function that calls
  into the core, never in a helper: `call` carries
  `//go:uintptrescapes`, so the compiler moves what each such argument
  points at to the heap and keeps it alive for the call. purego's
  `SyscallN` carries the same directive, but it covers only the
  conversions in its own argument list, which are none here: before
  `call` had it, an out-parameter on the caller's stack went stale
  when the stack grew inside the call, and the core wrote the handle
  to where the stack had been (a reader opened after a collection read
  "no reader"). Memory reached through a structure (the option
  structures, their `kdlith_str` and `kdlith_pair` arrays and the
  strings those point at) is pinned with a `runtime.Pinner` built
  with the structure and unpinned after the call, which also forces it
  onto the heap. A batch, a request's payload, a layout and an error
  message are the core's memory, which Go reads or copies before the
  next call on the handle.
- **Opening a schema.** `Core.OpenSchema(SchemaSource)` opens a schema
  from its texts (the entry's name and text, the other documents by
  the names their imports spell, the entry documents after the first,
  the named sources' documents as `$NAME/PATH`) or from paths, with
  the context handlers the host answers, an optional resolver name,
  and a compiled-schema cache directory; with `CheckDigest` the core
  refuses texts that compile to another digest (`StatusDigest`,
  naming both). A `Schema` holds the layout the core reports
  (`ParseLayout`), so batches are typed by name without asking the
  core again.
- **Reading.** Reading is the pause/resume form only (`kdlith_step`,
  `kdlith_reader_answer`): the core never calls into Go.
  `Reader.Step` runs a reading to its next batch or request and
  `Reader.Read` drives it to the end, answering each request from a
  `Host`: READ, STAT, LIST and LOCATE from `Host.FS` (an `fs.FS`; a
  leading slash is its root, and a named source under it is named by
  its path in it) or, when it is nil, the operating system's files
  through Go (`ReadOptions.HostFS` routes every file through the host;
  without it the core reads its own); HANDLER from the
  `Host.Handlers` the schema names; VALUE from `Host.Value`
  (`ReadOptions.HostValues`). CONTRIBUTIONS is not answered yet: a
  schema whose contributions a host resolver settles ends its reading
  with `StatusHost`. A host's error ends a file request as the
  reading's I/O failure and a handler or value request with
  `StatusHost` and the reason, as `49_core_callbacks.md` says. LOCATE
  answers the real path: the operating system's through
  `filepath.EvalSymlinks`, and an `fs.FS`'s with its links resolved
  where it implements `fs.ReadLinkFS` (`os.DirFS` does), a link out of
  it answered `OUTSIDE`; an import through a link out of the tree is
  then refused with `KDLITH-LOC002`, as the CLI refuses it
  (`49_core_callbacks.md`, "Confinement").
- **Decoding.** `SplitBatch`, `Batch.Items` and `Cursor` read
  `kdlith-wire/1` generically; `Decoder`, `Value`, `Fields`, `List` and
  `Entries` read a record's field block by position, with every
  mismatch a `Mismatch` naming its path (the field, then each list
  index or map key below it). Diagnostics are `Diagnostic` values
  (code, severity, message, source path, byte span, line, column,
  labels, related notes, facts), from a reading's diagnostic items and
  from the batch the core hands back with a failure (`Error.Diagnostics`).
  Strings a batch holds are read without copying; `Reader.Read` copies
  each batch once, so what is decoded from it stays valid.

## The generated package

`gen schema --lang go [--go-package NAME] --out DIR` writes four files,
each beginning `// Code generated by kdlith; DO NOT EDIT.`:

- `types.go`: the schema's types.
- `reader.go`: the item interface, a decoder per type, the processor
  and `NewReader`.
- `schema.go`: the embedded schema (`SchemaDigest`, the texts as
  constants, `SchemaSource()`, `OpenSchema()`, `OpenSchemaIn(core)`).
- `kdlith-manifest`: the owned paths and the provenance, with
  `#@ package NAME` and `#@ language go` in place of the crate and
  packaging lines; `--dry-run`, `--check` (`KDLITH-GEN002`) and the
  unowned-overwrite refusal (`KDLITH-GEN001`) are the Rust forms'.

The package name defaults to the schema's name, its letters and
digits lowercased; `--go-package` must be lowercase letters and
digits, starting with a letter, and no Go keyword. `--lang go` takes
`--go-package`, `--out`, the reading flags (`--root`, `--source`,
`--handler`) and the modes; every flag that shapes a Rust crate
(`--crate`, `--backend`, `--kdlith-path`, `--kdlith-version`,
`--kdlith-workspace`, `--crate-version`, `--record-digest`,
`--extern`, `--extern-path`) is a usage error under it, and so is
`--go-package` without it. The meta-schema and a schema with a `use`
are refused, as the shared backend refuses them (exit 1, nothing
written).

### Names

Names follow `42_generated_crate_contract.md` in Go's idiom: a type
keeps the schema's name with its first letter capitalized, and a
field, enum member or variant is exported in Pascal case from the same
word split as the Rust snake-case translation
(`render.rs::field_name`), with Go's initialisms upper-cased whole
(`id` renders `ID`, `httpURL` renders `HTTPURL`, `sourceUrl` renders
`SourceURL`). Every field carries a
`json` tag with the field's KDL key. Package-level names the package
declares itself (`SchemaDigest`, `SchemaSource`, `OpenSchema`,
`OpenSchemaIn`, `NewReader`) and the item interface (`Item`, else
`ItemKind` when a type is named `Item`) are reserved: a type spelling
one fails closed, naming it. The decoders, field tables and variant
tables are unexported.

### Types

| Schema                                  | Go                                                                                     |
| --------------------------------------- | -------------------------------------------------------------------------------------- |
| `String`, `Bool`, `Integer`, `U64`      | `string`, `bool`, `int64`, `uint64`                                                    |
| `Decimal`                               | `kdlith.Decimal`, the spelling (`Float()` converts)                                    |
| `ValueExpr`, `raw-kdl`                  | `kdlith.ValueExpr`, `kdlith.RawKDL`                                                    |
| string type                             | `type T string`                                                                        |
| enum                                    | `type T string` and one constant `TMember` per member                                  |
| object, node-local type                 | a struct, one field per schema field, in order                                        |
| union, inline union                     | a struct of one pointer per variant (one set), `Discriminator()`                       |
| codec, declared map                     | a type alias of its output's, or of the map's, Go type                                |
| reference type                          | `struct{ kdlith.Ref }`                                                                 |
| `ref<T>`                                | `kdlith.Ref` (domain, name, spelling, qualifiers, context, site)                       |
| asset type                              | `struct{ kdlith.Asset }` (location, source, digest)                                    |
| `list<T>`                               | `[]T`                                                                                  |
| `map<K, V>`, K a string or string type  | `map[K]V`                                                                              |
| `map<K, V>`, K a reference              | `kdlith.OrderedMap[K, V]`, sorted by key as the Rust reader's `BTreeMap` holds them     |
| `ordered-map<K, V>`                     | `kdlith.OrderedMap[K, V]`, in the order written                                        |
| `nullable<T>`                           | `kdlith.Nullable[T]`                                                                   |
| `optional<T>`                           | `*T`, or `T` itself where it is a slice or a map                                       |

Every type marshals to the JSON the Rust form's serde serialization
writes: an object without its absent optional fields, a union as
`{"variant": value}`, an enum as its member, a reference as its
spelling, a decimal as its spelling, null for a null. The Go lane holds
the two to the same goldens.

### The reader

`NewReader(schema)` is a `*kdlith.TypedReader[Item]` over a schema
opened with `OpenSchema()` or `OpenSchemaIn(core)` (or from
`SchemaSource()` with a cache directory or named sources set); a schema
of another digest is refused (`kdlith.DigestMismatch`, `StatusDigest`),
as the core refuses texts that compile to another, so a package never
types batches written under a schema it was not generated from. `Read(paths, each)` and
`ReadSources(documents, each)` give each item in stream order: a
document starting, a `Record` (a record's or declaration's role, node
and type names, identity, span, site, parent node and document, its
value as the package's type or a `*MismatchError`, and, under
`ReadOptions{Sites: true}`, the site of each field value and of each
list element and map entry, by path: `tags`, `tags.0`, `labels.a`), a
`Diagnostic`, a `Link`, or any other kind with its payload.
`WithOptions` and `WithHost` set the reading's options and host;
`Decode(batches, each)` types batches written elsewhere (`vet data
--format wire`). `Collect` and `CollectSources` read whole with links, and
`Reading.Resolve(ref)` (or `kdlith.ResolveAs[T]`) resolves a reference
to the record of its declaration where the reading linked it, as the
Rust typed reader's `collect` and `resolve` do.

A record is typed by the handler of its role, node and type: a
handler for the node's name first, then one for the type. A record no
handler takes is a `*MismatchError` with the processor's
`KDLITH-GEN003` message, and so is one whose value does not fit,
naming the path of what did not; reading goes on. A value is typed as
the Rust shared backend types it (`kdlith-typed`'s positional
decoders): an absent `optional<T>` is nil and any other absent field is
a mismatch, an enum member is matched by name, a union value is the
variant its map's one key names, else the variant whose prefix a
string or reference spelling starts with, else the first variant that
accepts it, and an inline union takes its first member that fits.

The decoders are direct code, one function per type and one per
object's fields, reading each field where its position puts it; no
reflection and no per-record lookup by name. A stream caches each
node's handler and field table, and records are allocated from a slab
holding their site, parent and identity, so reading a record allocates
its value and little else.

## Verification

The fixture suite is the test (`tests/fixtures/README.md`):

- `codegen/gen-go-*` pin the generator: a package written byte for
  byte (`gen-go-schema`), `--dry-run`, `--check` drift, the
  unowned-overwrite refusal, and the refusals of flags, package names,
  the meta-schema and a `use`. `codegen/gen-go-lane-current` requires
  each package under `tests/tools/kdlith-go/gen` to be current.
- The Go lane (`relmap run kdlith.go`, `tests/tools/kdlith-go`) builds
  those packages with `CGO_ENABLED=0` against the libkdlith beside the
  kdlith under test and runs `tests/fixtures/go`: typed readings in
  every form (the core's files, the host's from the operating system
  and from an `fs.FS`, entries held in memory), each record equal to a
  golden; sites and links equal to what `kdlith inspect wire` decodes
  from the same batches; references resolved; a Go handler and a Go
  value function answering; and the refusals (another digest, no core,
  a missing file, another ABI version, a host's error, an import
  through a link out of the tree in every form). The `gc` case
  (`gc-handler`, `gc-entries`, `gc-asset`) reads a typed scenario a few
  hundred times, each round from a fresh goroutine driven a little
  deeper into its stack, with the collector running without pause and
  each host request served after a collection and from deeper still,
  so the stack grows and shrinks around and between the calls into the
  core; every reading must equal the scenario's golden.
- `codegen/gen-go-oracle` (heavy) reads the same documents with each
  schema's static Rust crate and requires the same goldens, so the Go
  reading and the Rust one agree through them.

Run on linux/amd64; `go vet` of the runtime and the lane passes for
linux/arm64, darwin/amd64 and darwin/arm64, where the C mirrors'
size assertions hold too, but nothing was loaded there.

## Measurements

On the cloud session's 4-core x86-64 Linux host, 16 December 2026, Go
1.26.11, the release libkdlith, reading the reading benchmark's
100 000-record, 3.4 MB document (`49_core_callbacks.md`, "Speed"):

| What                                                         | Size or time                                  |
| ------------------------------------------------------------ | --------------------------------------------- |
| Go typed read (`TypedReader.Read`, 110 000 items, best of 5)  | 183 to 186 ms (static Rust crate: 188 ms)     |
| The core's batches alone, copied, no typing                  | 173 to 181 ms                                 |
| Typing the batches alone (`Decode`, best of 5)               | 34 ms                                         |
| Loading the core                                             | 0.5 ms (2.9 ms with the page cache dropped)   |
| Opening the schema, first in a process                       | 4.4 to 6.4 ms (16 ms with the page cache dropped) |
| Opening it again in the process                              | 0.04 ms                                       |
| Opening it in a new process from `CacheDir`                  | 0.7 to 0.8 ms                                 |
| A minimal consumer, `CGO_ENABLED=0`, stripped                | 2.70 MB (hello world: 1.59 MB)                |
| Building it, standard library cached / nothing cached        | 0.82 s / 4.7 s (hello world: 4.2 s)           |

The typing overlaps the core's binding of the next batch, as in the
Rust shared crate, so a typed read costs about what the batches alone
cost.

## Not yet

- CONTRIBUTIONS requests (a host resolver settling contributions) are
  not answered, and a contribution's value is not typed.
- A schema with a `use` is refused: the used schemas' documents are
  not embedded, and there is no Go form of `--extern`.
- The synchronous form (`kdlith_read`) is not used: it would call into
  Go from the core's thread.
