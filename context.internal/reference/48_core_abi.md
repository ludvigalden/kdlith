# The core ABI: `kdlith-abi/1`

libkdlith (`tools/libkdlith`) is the reading core, `kdlith-core`,
behind a C ABI: a host in any language opens a schema and reads
documents under it, and gets the reading's items as `kdlith-wire/1`
batches (`47_wire_contract.md`), the bytes `vet data --format wire`
writes. The ABI is the header `tools/libkdlith/include/kdlith.h`,
written by hand (no generator stands between the contract and its
text): its comments are the reference for each function, and this note
is the design. The host's side of a reading, the requests the core
makes and the answers it reads back, is `kdlith-callbacks/1`
(`49_core_callbacks.md`).

The library is built three ways from one crate: `libkdlith.so` and
`libkdlith.dylib` (crate type `cdylib`, library name `kdlith`), which a
release packs beside `kdlith` in each platform's archive, with
`kdlith.h` (`map/delivery.kdl`: the tarball's `library` and `include`),
and `kdlith-core.wasm`, the WebAssembly reactor (`relmap run
kdlith.core-wasm --with wasi`), which a release publishes once, for
every platform, as `kdlith-core-{version}.wasm` (the `kdlith-core` file
artifact, built by that action). `tools/libkdlith` is a component of the
kdlith line, so the library and the module carry the CLI's version. It links `kdlith-core` and
`kdlith-typed` and nothing that generates, formats or exports.

## The surface

| Function                    | What it does                                                                                                                                                        |
| --------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `kdlith_abi_version`        | The `kdlith-abi` version the library implements: `1`. A host checks it before anything else.                                                                         |
| `kdlith_version`            | The library's version, a NUL-terminated string the library owns.                                                                                                      |
| `kdlith_last_error`         | The status and message of the last failure on the calling thread.                                                                                                     |
| `kdlith_last_diagnostics`   | The diagnostics of the last failure (a schema that did not compile) as one `kdlith-wire/1` batch of diagnostic items.                                                  |
| `kdlith_schema_open`        | Compile a schema under the canonical meta-schema, through the compiled-schema cache (`46_compiled_schema_cache.md`), from its texts or its entry path; check its digest. |
| `kdlith_schema_digest`      | The compiled schema's digest: the batch header's.                                                                                                                     |
| `kdlith_schema_layout`      | The schema's index tables as bytes (below), for a reader that compiles nothing.                                                                                      |
| `kdlith_schema_free`        | Free a schema; readers made from it keep it alive.                                                                                                                    |
| `kdlith_reader_new`         | A reader under a schema, with its options: wire flags, scope, host flags, batch size, profiles, root, named sources.                                                 |
| `kdlith_reader_add_path`    | Add an entry document by path.                                                                                                                                       |
| `kdlith_reader_add_source`  | Add an entry document held in memory, under a shown name; it belongs to no source, so it has no place and a relative import inside it fails closed.                    |
| `kdlith_reader_add_source_in` | Add an entry document held in memory at a place (`kdlith_source_options`): a file of a directory of the local source or of a named source, its relative imports resolving there. A later minor addition (below). |
| `kdlith_read`               | The synchronous form: read every entry on the calling thread, each batch to a function, each request to the callback table.                                          |
| `kdlith_step`               | The pause/resume form: run the reading to its next step (BATCH, NEED, DONE or ERROR) and hand out its bytes.                                                         |
| `kdlith_reader_answer`      | Answer the request the last NEED step returned.                                                                                                                      |
| `kdlith_reader_failed`      | Whether an error diagnostic was among the reading's items: `1`, `0`, or `-1` before the reading ended.                                                               |
| `kdlith_reader_free`        | Free a reader, also in the middle of a reading.                                                                                                                      |
| `kdlith_answer_bytes`       | Set a synchronous callback's answer bytes (copied).                                                                                                                  |
| `kdlith_alloc`, `kdlith_dealloc` | Memory the core owns, for a host that cannot hand the core pointers of its own (a WebAssembly host writing into the module's memory).                           |

Handles (`kdlith_schema`, `kdlith_reader`, `kdlith_answer`) are
opaque. Strings are UTF-8 as a pointer and a byte length
(`kdlith_str`), never NUL-terminated on the way in. Every function that
can fail returns a status, `KDLITH_OK` (0) or one of `KDLITH_ERR_ABI`,
`ARGUMENT`, `SCHEMA`, `DIGEST`, `READ`, `HOST`, `STATE`, `CALLBACK`,
`CANCELLED`, `INTERNAL` and `UNSUPPORTED` (1 to 11); the message is
`kdlith_last_error`'s, kept per thread. A panic inside the core never
crosses the ABI: every export runs under `catch_unwind` and reports
`KDLITH_ERR_INTERNAL`, after which the handle is to be freed.

## Versions

Two numbers move independently: `KDLITH_ABI_VERSION` (the functions
and structures) and `KDLITH_CALLBACKS_VERSION` (the requests and their
answers). Every options structure starts with the ABI version and its
own `size`; the core refuses another version, and a size smaller than
the one it knows, with `KDLITH_ERR_ABI`, so a later
minor version can append members a host built earlier does not pass.
The callback table carries the callbacks version and its size the same
way (`KDLITH_ERR_CALLBACK`). A batch carries the schema's digest, and a
schema opened with `KDLITH_SCHEMA_CHECK_DIGEST` is refused when it
compiles to another digest than the host was generated against
(`KDLITH_ERR_DIGEST`, before any reading), so a host never types bytes
under tables it was not built for.

## Opening a schema

`kdlith_schema_open` takes its texts or its path:

- **Texts.** `.name` and `.text` are the main document, `.imports` the
  schema's other documents, each by the path its import spells relative
  to the main one. The texts are held as an in-memory named source
  (`kdlith-schema`) with the main document anchored at its name's
  directory, so a relative import resolves among them and nothing is
  read from disk. A name `$NAME/PATH` is the document PATH of the named
  source NAME instead, held in an in-memory source of that name, so a
  `$NAME/` import location (a pattern included) resolves to it as it
  would to the directory a reading names. `.entries` names the entry
  documents after the main one, each among `.imports`, compiled beside
  it in that order (the order changes the digest, as the order of
  `vet schema`'s arguments does). A crate generated with
  `--backend shared` opens its schema this way, from the texts it
  embeds.
- **A path.** `.path` is the entry document, read with its imports
  through the core's filesystem, or through the host's when
  `.callbacks` is given (requests LOCATE, READ, STAT, LIST); `.entries`
  are the paths of the entry documents after it, and `.sources` the
  named sources (each a name and its directory) its `$NAME/` locations
  address.

A schema with a `use` opens either way too: the used schema's
documents are named `$NAME/PATH` among the texts, or found through
`.sources`, as the use's location spells them (`abi/schema-entries`
opens one of two entries and a named source; a used schema is read the
same way, and the shared backend does not yet embed one,
`42_generated_crate_contract.md`).

The compiled schema's digest does not depend on where its documents
were read from (the digest covers the compiled summary, whose only
paths are `use` lines), so the texts and the path of one schema open to
one digest. `.handlers` names the context handlers the host answers;
`.resolver` the contribution resolver it answers (empty: the core's
`layered`); `.cache_dir` a directory the compiled schema is cached in
across processes. Within a process a schema opened again is taken from
the in-memory cache.

## The schema layout

`kdlith_schema_layout` hands out the tables a positional decoder needs,
borrowed while the schema lives (`WireSchema::to_layout`,
`pkg/rs/typed/src/wire/layout.rs`). Integers are unsigned LEB128
varints unless stated; a string is its byte length and its UTF-8 bytes;
an optional string is a presence byte (`0`, `1`) then the string.

```
layout   := "KDLL" u16-le version (1) u64-le digest types nodes
types    := count { name kind }
kind     := 0 scalar-code
          | 1 count { member-name }                     enum
          | 2 fields                                    object
          | 3 count { discriminator opt-prefix shape }  union
          | 4 shape shape                               map
          | 5 shape                                     codec output
          | 6                                           generic template
nodes    := count { name type-index type-name local }
local    := 0 | 1 fields                                a node-local type
fields   := count { field-name shape }
shape    := 0 | 1 scalar-code | 2 type-index | 3 shape (list)
          | 4 shape shape (map) | 5 shape (optional) | 6 shape (nullable)
scalar-code := 0 text | 1 bool | 2 u64 | 3 integer | 4 decimal | 5 any
             | 6 reference | 7 asset | 8 raw KDL
```

Types and nodes are listed by their `kdlith-wire/1` index
(`47_wire_contract.md`, "Indices"). The layout's digest equals
`kdlith_schema_digest`; `kdlith-shared` refuses a layout whose digest
differs.

A function is added the same way: `kdlith_reader_add_source_in` came
after kdlith 0.8.0 under `kdlith-abi/1`, so the version did not move.
A host looks it up as optional (Go, the Rust shared backend and the
WebAssembly runtime do) and refuses a placed document with
`KDLITH_ERR_UNSUPPORTED` where the library lacks it; nothing a host
built earlier calls changed. It takes a versioned options structure,
`kdlith_source_options` (the ABI version, its size, the name, the
text, the named source and the directory), rather than more
arguments, so a later place (a document's identity, its digest) can be
appended to it as the read options take members. The place is the
engine's `SourceHome`: an empty `source` is `LocalAt { dir }`, the
reading's root or else the process's directory, and a named one is
`Named { source, dir }`, a named source of the reading (the Rust
shared backend's `Reader::add_source_in` passes both); the document is anchored exactly as `vet data --stdin-name`
anchors standard input, so the batches of an entry placed as a file of
its own directory are those of the file read from disk, byte for byte
(`abi/placed`).

## Reading

A reader is made under a schema with `kdlith_read_options`: `wire`
(`KDLITH_WIRE_SITES`, `VALUE_SITES`, `ORIGINS`, `TEXTS`, `LINKS`: what `vet data
--format wire --include` adds; a core that predates `TEXTS` ignores the
bit and sets no `FLAG_TEXTS`, so a host reads no text from it), `scope` (`KDLITH_SCOPE_COMPLETE` checks references,
the failed links following the items as diagnostics), `flags`
(`KDLITH_READ_HOST_FS` reads every file through the host,
`KDLITH_READ_HOST_VALUES` asks the host for absent computed defaults,
`KDLITH_READ_SECRETS` hands over the values of secret fields, which are
otherwise the string `[redacted]`; a core that predates the bit ignores
it and withholds them),
`batch_bytes` (the size a batch gathers before it is handed on; 64 KiB
by default), the profiles, the project root and the named sources.
Entries are added by path or as texts, then read once, in one of the
two forms of `49_core_callbacks.md`; a second reading of one reader is
`KDLITH_ERR_STATE`. The batches are byte for byte what
`vet data --format wire` writes for the same entries and options:
the ABI scenarios (`tests/fixtures/abi`) hold every form to the CLI's
goldens.

`kdlith_read` returns `KDLITH_OK` when the reading ran to its end, also
when it reported error diagnostics (`kdlith_reader_failed` then says
`1`); `KDLITH_ERR_READ` when it could not (a refused entry), with the
diagnostics already handed over in batches; `KDLITH_ERR_HOST` when the
host answered what the reading cannot go past; `KDLITH_ERR_CANCELLED`
when the batch function returned nonzero.

## Ownership

What the host passes in is borrowed for the call and copied where it
must outlive it (texts, names, options). What the core hands out is
the core's: a batch or a request until the next call on that reader, a
layout while its schema lives, an error or a diagnostics batch until
the next call on the thread. The host frees every handle it was given:
a schema with `kdlith_schema_free` (readers keep it alive), a reader
with `kdlith_reader_free`, also in the middle of a reading
(`49_core_callbacks.md`, "Freeing a reading midway"). Answer bytes are
copied by `kdlith_answer_bytes` and `kdlith_reader_answer`.

## How each host loads it

- **Rust** (`kdlith-shared`, the shared backend's crates) opens the
  library with the platform loader at run time and calls either form.
- **Go** binaries stay `CGO_ENABLED=0`: the Go runtime
  (`github.com/ludvigalden/kdlith/pkg/go`, `51_go_package_contract.md`)
  loads libkdlith at run time with purego's `dlopen` (no cgo, no C
  toolchain at build time), from `KDLITH_CORE`, else the path
  `kdlith core path` prints, refuses a library whose
  `kdlith_abi_version` is not 1 before any other symbol is looked up,
  and reads through pause/resume only (`kdlith_step`,
  `kdlith_reader_answer`), so the core never calls into Go
  (`49_core_callbacks.md`). The structures are mirrored field for
  field and passed by pointer; their sizes are asserted at compile
  time. Linux and macOS load it (linux/amd64 is where it ran); other
  platforms build and fail at the load.
- **JavaScript** hosts load `kdlith-core.wasm` (below) and read in the
  synchronous form through its imports.

## The WebAssembly reactor

`kdlith-core.wasm` is built for `wasm32-wasip1` as a reactor: it has no
`_start`; the host calls `_initialize` (Node's `WASI.initialize`) and
then the same exports the header declares, with pointers and `size_t`
as 32-bit offsets into the module's memory, which the host fills
through `kdlith_alloc`. Target `wasm32-wasip1` was chosen because the
CLI's WASI build is already built and tested for it (the WASI fixture
lane), so the core reads files through the same preopens and
`PWD`-relative working directory; `wasm32-unknown-unknown` would need a
filesystem of the host's for every read, and the component model
(`wasip2`) is not yet what the JavaScript hosts load. The module is
built for speed (`opt-level = 3`, LTO, one codegen unit, symbols
stripped, `panic = "abort"`): built for size (`opt-level = "z"`) it is
a third smaller and reads about 60% slower (`52_ts_package_contract.md`,
"Measurements").

The host's functions are imports, since a WebAssembly host cannot
hand the module function pointers: with a null callback table and a
null batch function `kdlith_read` asks `kdlith_host.request(user, kind,
payload, len, answer)` for each request and gives each batch to
`kdlith_host.batch(user, ptr, len)` (a nonzero return stops the
reading). The pause/resume form needs a thread the reactor does not
have: `kdlith_step` returns `KDLITH_STEP_ERROR` with
`KDLITH_ERR_UNSUPPORTED`. A JavaScript host whose answers come as
promises reads through `@kdlith/core`, which suspends the module on
them with JavaScript Promise Integration, or replays the reading where
the engine has none (`52_ts_package_contract.md`). `tests/tools/kdlith-abi/wasm.mjs` reads the ABI
scenarios through the module under Node and holds its batches to the
same goldens (`relmap run kdlith.core-wasm-abi --with wasi`).

## Measurements

On the cloud session's 4-core x86-64 Linux host, 16 December 2026,
release builds:

| What                                                   | Size or time                                        |
| ------------------------------------------------------ | --------------------------------------------------- |
| `libkdlith.so`, release, stripped                      | 6.39 MB (2.48 MB gzipped); 8.60 MB unstripped       |
| `libkdlith.so`, size-optimised (`z`, LTO, abort)       | 3.25 MB (1.33 MB gzipped)                           |
| `kdlith-core.wasm` (the `core-wasm` action, `3`)       | 3.63 MB (1.20 MB gzipped)                           |
| `kdlith-core.wasm` built for size (`z`)                | 2.43 MB (856 KB gzipped)                            |
| Loading the library (`dlopen`, symbols resolved)       | 0.25 to 0.3 ms                                      |
| Opening a schema, first in a process                   | 5 to 6 ms (the static crate's first `load`: 5 ms)   |
| Opening it again in the process                        | 0.03 ms (the in-memory cache)                       |
| Opening it in a new process from `.cache_dir`          | 0.7 to 0.8 ms                                       |

From Go (`51_go_package_contract.md`, "Measurements"), loading the
library takes 0.5 ms and opening the schema the same 4.4 to 6.4 ms,
0.04 ms again and 0.7 to 0.8 ms from a cache directory. Reading times
are in `49_core_callbacks.md`.
