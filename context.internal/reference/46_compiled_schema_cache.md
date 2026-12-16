# Compiled-schema cache

Every reading starts by compiling definitions: the seed (the canonical
meta-schema), a `--meta-schema` when one is named, and the schema the
documents are read under. `kdlith-core`'s `SchemaCache` keeps what
those loads compiled, in memory for the process and, when its host
names a directory, on disk for later processes of the same build. The
cache is an optimisation only: a load through it gives the definition,
and the diagnostics, that compiling gives, and any doubt about an
entry is settled by compiling.

## API

`kdlith_core::SchemaCache` mirrors the loaders of `kdlith-schema-kdl`:
`seed`, `load_meta_schema`, `load_schema`, `load_schema_with_uses`,
`load_schema_sources`, and `load`/`load_sources` (the seed then the
schema, what a generated crate's `load_with`/`load_sources_with` do).
Each returns a `Compiled`: the definition behind an `Arc` (it derefs to
`Definition`, so a generated crate's `reader(&compiled)` takes it) and
the key a schema load under it builds on. A schema is loaded under a
`Compiled` meta-schema, not a bare `Definition`, so its key names the
meta-schema by that meta-schema's own key.

- `SchemaCache::new()` caches in memory only. `with_dir(DIR)` adds the
  disk cache: the library writes nowhere unless its host names where.
- `observe(f)` reports one `Event` per step of a load (`seed: disk`,
  `schema: refused stale`, `schema: compiled`, `schema: stored`, …);
  the CLI prints them with `KDLITH_SCHEMA_CACHE_TRACE`.
- `prune()` removes the directories other builds left under `DIR`;
  `SchemaCache::forget()` empties the process memory.
- A load that fails is never cached; it fails as compiling fails, every
  time.

The CLI routes its definition loads (`schema_cache.rs`: the seed, a
`--meta-schema`, and the schema of `vet`, `list`, `read`, `export`,
`cache` and `fmt`) through one cache built from `KDLITH_SCHEMA_CACHE`;
unset or empty, every load compiles as before. `inspect`'s schema load
stays uncached, since it reports items while it reads the schema, and
`gen` compiles through the codegen crate as before.

## Keying and proof

A load is a function of its arguments and of what it reads. The
arguments are hashed into the key (SHA-256 over length-delimited
fields): the build identity, the load kind, the governing meta-schema's
key, the extensions, the scope, the use mode, the reading options (their
`Debug` form, which names every option that changes a load), and the
entry paths as given, or each in-memory source with its text. What the
load reads is proved, not hashed: each compile runs with recorders
around the options' backing and the thread's default backing (the few
engine paths that read it directly), which write down every distinct
question (locate, read, kind, size, list, follow a link, the working
directory, and the same through each tree a load opens) and its first
answer, reads as a SHA-256 of the bytes. That tape travels with the
entry. Before an entry is used, from memory or from disk, the tape is
played back through the backings the new load would read through; any
different answer, including a file that appeared, vanished or became
unreadable, refuses the entry as stale and the load compiles. A load
that read nothing (every input in memory) has an empty tape and needs
no playback. A question that got two different answers within one load
makes the tape unusable, and that definition is not cached.

A definition holding a resolved schema use is not cached at all,
neither in memory nor on disk: the resolved use holds live document
trees, and the key does not cover a lock or workspace resolution's
state. `UseMode::Referenced`, the default of every data verb, leaves
uses unresolved and is cached.

## Build identity

`build_identity()` is 32 hex digits of a SHA-256 over the core's
version, its build script's digest of the sources a load runs through
(the manifests and `src/` of `diagnostic`, `model`, `parse`, `runtime`,
`engine`, `schema-kdl` and `core`, and `pkg/kdl/schemas/schema/`), the
target triple, `IMAGE_FORMAT`, and the image layout (every persisted
type's field list and every enum's tags). A source tree without those
siblings beside the core (a packaged copy) is identified by its version
alone, which is only sound while the crates are released together, as
they are today with path dependencies. Any change to the engine, the
meta-schema or the image layout is another build: its entries live in
another directory and are never read.

## Disk format

Entries live at `DIR/<build identity>/<key in hex>.kdlc`, written to a
temporary file and renamed into place, so a reader sees a whole entry
or none. An entry is the magic `KDLITHSC`, the entry format (1), the
build identity, the key, the tape, and the definition's image
(`40_engine_contract.md`), followed by a SHA-256 of all of it. Reading
an entry checks, in order: it can be read (`unreadable`), the checksum,
magic, format and lengths (`corrupt`), the build (`other-build`), the
key (`other-key`), the tape's playback (`stale`), and the image
decoding whole (`image`). Every refusal is reported, passed over and the
entry replaced by the recompiled one; nothing in an entry ever decides a
result on its own. The format is internal to the build that wrote it:
it is not a contract and changes without notice.

## What it costs and saves

On the bench schema (`shelf`, one document): the seed compiles in about
1.3 ms after a 0.5 ms parse; read from disk it costs about 0.6 ms, from
process memory under 0.01 ms. The schema load drops from about 1.5 ms to
0.09 ms from disk and 0.05 ms from memory. On relmap's map schema
(nineteen documents) a load drops from about 35 ms to 2.5 ms from disk
and under 1 ms from memory, the remainder being the tape's playback.
A whole `minimal` process reading a tiny document drops from about
6.2 ms to 2.3 ms with a warm directory.

## Pinned by

`processing/schema-cache/identical`, `stale`, `corrupt` and
`other-build` (`tests/fixtures/README.md`). The whole suite also passes
with `KDLITH_SCHEMA_CACHE` set, the directory filling on the first run
and serving the second; a debug build asserts that every definition
stored reads back from its image equal to itself.
