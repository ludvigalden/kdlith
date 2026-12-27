# TypeScript modules

`kdlith gen schema --lang ts` writes a TypeScript module that reads
documents under one schema. It links no engine. It embeds the schema,
reads through `kdlith-core.wasm` (the reading core compiled to
WebAssembly) with the runtime package `@kdlith/core`, and types the
core's batches into the schema's TypeScript types by position. It runs
in Node and in browsers.

## Generating

```sh
kdlith gen schema --lang ts --out src/shelf schema/shelf.kdl
```

`--out` receives `types.ts`, `reader.ts`, `schema.ts`, `index.ts` and
`kdlith-manifest`. `--dry-run`, `--check` (drift is `KDLITH-GEN002`,
exit 1) and the refusal to overwrite a file the manifest does not own
(`KDLITH-GEN001`) work as they do for a Rust crate, and so do
`--root`, `--source NAME=DIR` (a document read from a named source is
embedded as `$NAME/PATH`) and `--handler`. Two flags shape the module:

- `--ts-runtime SPEC`: the module specifier the files import the
  runtime from. The default is `@kdlith/core`. In a kdlith checkout,
  give a relative path to `pkg/es/core/src/index.ts`.
- `--ts-integers number|bigint`: `Integer` and `U64` values read as
  `number` (the default: exact to 2^53, and a value beyond it is a
  mismatch) or as `bigint` (exact over the whole 64-bit range).

The crate flags (`--crate`, `--backend`, `--kdlith-*`,
`--crate-version`, `--record-digest`, `--extern-path`) and
`--go-package` are usage errors with `--lang ts`, and so are the two
`--ts-` flags without it. The meta-schema is refused.

A schema whose types reuse a used schema's (`"probe.Viewport"`) takes
`--extern NAMESPACE=SPEC`, the module specifier of the TypeScript
module generated from the used schema, written verbatim into the
imports; without one it is `KDLITH-GEN012`. Generate the used schema's
module first:

```sh
kdlith gen schema --lang ts --out src/probe schema/probe.kdl
kdlith gen schema --lang ts --out src/shelf \
  --source probe=schema/probe --extern probe=../probe/index.ts schema/shelf.kdl
```

The module embeds the used schema's text with its own, uses the extern
module's types and reads them with its exported `readViewport` (every
module exports `read<T>` for each declared type). Its `newReader`
calls `checkUses()`, which throws for an extern module generated from
another version of the used schema. Only direct uses need an
`--extern`. A use no type names (a raw node's `schema`) is refused.

The files import each other with `.ts` extensions, so Node runs them
as they are (type stripping, Node 22.18 and later) and `tsc` checks
them with `allowImportingTsExtensions`. A bundler takes them as it
takes any TypeScript. Generate with the kdlith whose
`kdlith-core.wasm` the program will load: the module opens its schema
only in a core that compiles it to the digest it was generated
against.

## The core

```ts
import { loadCore } from "@kdlith/core/node";

const core = loadCore(); // KDLITH_CORE_WASM's file, else the package's own core; or loadCore(path)
```

In a browser, or anywhere without `node:fs`:

```ts
import { Core } from "@kdlith/core";

const core = await Core.load(new URL("./kdlith-core.wasm", import.meta.url));
```

`Core.load` takes a URL, a `Response`, the module's bytes or a
compiled `WebAssembly.Module`. A response served as `application/wasm`
is compiled while it streams. `Core.compile(bytes)` compiles
synchronously. A module of another `kdlith-abi` version is refused
(`Status.ABI`) before anything else is called. Keep one `Core` per
process: compiling the module takes a few milliseconds, and the first
schema opened in it takes tens of milliseconds.

## Reading

```ts
import * as k from "@kdlith/core";
import { newReader, openSchema } from "./shelf/index.ts";

const reader = newReader(openSchema(core));
const failed = reader.read(["library.kdl"], (item) => {
	if (item.kind === "record") {
		if (item.record.error) throw item.record.error; // a k.MismatchError: the value did not fit
		if (item.record.typeName === "Book") console.log(item.record.value.title);
	} else if (item.kind === "diagnostic") {
		const d = item.diagnostic;
		const place = d.sourcePath === null || d.line === null ? "" : `${d.sourcePath}:${d.line}: `;
		console.error(`${place}${d.code} ${d.text}`);
	}
});
```

`read` returns whether the reading failed (an error diagnostic among
its items). What ends a reading otherwise is thrown as a
`k.KdlithError` with a `status` and, where the core wrote them, its
`diagnostics`. Returning `false` from the callback stops the reading.

**What a reading checks.** All that `kdlith vet data` checks: `read`
binds and checks each item, and links the reading's references once the
last document is read. A reference that finds nothing (`KDLITH-REF001`),
a name declared twice (`KDLITH-REF002`), a declaration nothing
references (`KDLITH-REF007`) and a way round of `acyclic` references
(`KDLITH-REF008`) follow the items as diagnostics, and an
error among them makes the reading a failed one: take what the callback
gathered only once `read` has returned. `withOptions({ local: true })`
leaves references unchecked, as `--scope local` does: for one file of a
set whose others declare what it names, or where the files are vetted
elsewhere.

**Secrets.** A field with `sensitivity=secret` is a `k.Secret<T>` of its
type. A reading withholds what it holds: `secret.withheld` is true, and
`secret.value` is `undefined`. `withOptions({ secrets: true })` hands the
values over to a program that needs them, and changes nothing else: no
diagnostic, link or mismatch quotes one, and the verdict is the same. A
`Secret` prints and stringifies as `[redacted]` whether it holds its
value or not, so a record can be logged; only `value` gives it. The
paths of a record's `sites` name the keys of a secret map. A document whose value is
itself the text `[redacted]` reads as withheld. A core older than the
option withholds.

- **Items.** Each item is one of: a document starting, a `record` (a
  record or a declaration: role, node and type names, a declaration's
  identity, span, site, parent, document, and the module's `Item`
  spread into it: its `typeName` narrows its `value`; or its `error`), a
  `diagnostic` (code, severity, message, source, span, line and
  column, labels, notes; `k.renderDiagnostic(diagnostic)` is the text the
  command line prints for it), a `link`, or another kind with its `payload`,
  whose `bytes()` hold a contribution's secrets under `secrets`, and
  which prints as its length alone.
- **Options.** `reader.withOptions({ … })`: `sites` (the site of
  every field value and of each list element and map entry, by path:
  `k.siteOf(record, "tags", "0")`), `valueSites` (`sites`, and the site of
  every value within a value by its path, a union's variant included:
  `k.siteOf(record, "body", "0", "para", "text")`), `links`, `local`, `secrets`, `profiles`,
  `root`, `sources` (named sources a `$NAME/` location addresses),
  `hostValues`, `texts` (each document item's `text`, the document's
  text, as the core read it).
- **In memory.** Entries may be documents held in memory
  (`reader.read([{ name, text }], each)`), and a host's files may be
  too (`k.memoryFileSystem({ "/library.kdl": text })`). A document
  belongs to no source, so an import inside it other than a `$NAME/`
  location fails (`KDLITH-LOC001`), unless `place` places it as a file
  of a directory: `{ name, text, place: { dir: "docs" } }` in the
  reading's root (else the process's directory), or
  `place: { source: "lib", dir: "" }` in a named source.
- **The host.** `reader.withHost({ files, handlers, value })` answers
  the core's requests. `files` serves every file a reading reads (from
  `loadCore`, the operating system's files are the default). `handlers`
  serve the context handlers the schema names; open the schema with
  `core.openSchema({ ...schemaSource(), handlers: [...] })`. `value`
  answers absent computed defaults under `hostValues`. A host that
  throws ends the reading with `Status.Host` and the reason.
  Contribution resolvers are not served from TypeScript yet.
- **Answers that wait.** A host whose answers are promises (files
  from `fetch`, a file picker, a database) reads with `readAsync` or
  `collectAsync`. The core is suspended on each answer where the
  engine has JavaScript Promise Integration, and the reading is
  replayed once the answers are in where it has none
  (`CoreOptions.asyncForm`, `k.HAS_JSPI`). Both cost what a
  synchronous reading costs. `read` refuses an answer that is a
  promise.
- **Linking.** `reader.collect(entries)` (or `collectAsync`) reads
  whole with links. `reading.resolve(ref)` gives the record a `k.Ref`
  resolves to, and `reading.resolveAs(ref, "Author")` its value as
  that type, or throws a `k.LinkError` naming the outcome (unresolved,
  ambiguous, external, unmet qualifier).
- **Batches written elsewhere.** `reader.decode(bytes, each)` types
  batches `kdlith vet data --format wire` wrote under the same schema.

## Types

Objects are interfaces whose properties are the KDL keys. Enums are
string-literal unions, with a `const` object of the members. Unions
are one-key objects (`{ image: Image } | { video: Video }`), and an
inline union is its members' union. `optional<T>` is an optional
property and `nullable<T>` is `T | null`. Lists are arrays. Maps and
ordered maps are `Map`s: a map's entries are sorted by key, an ordered
map's are in the order written. References are `k.Ref`, assets
`k.Asset` and `Decimal` is its spelling. `k.stringify(value)` writes
the same JSON as the Rust crate's serde form.
