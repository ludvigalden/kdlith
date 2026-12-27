# Go packages

`kdlith gen schema --lang go` writes a Go package that reads documents
under one schema. It links no engine: it embeds the schema, loads
libkdlith (the reading core kdlith ships beside its binary) at run
time, and types the core's batches into the schema's Go types by
position. It builds with `CGO_ENABLED=0`.

## Generating

```sh
kdlith gen schema --lang go --go-package shelf --out internal/shelf schema/shelf.kdl
```

The package is named by `--go-package` (lowercase letters and digits, a
letter first, no Go keyword), else by the schema's name lowercased.
`--out` receives `types.go`, `reader.go`, `schema.go` and
`kdlith-manifest`; `--dry-run`, `--check` (drift is `KDLITH-GEN002`,
exit 1) and the refusal to overwrite a file the manifest does not own
(`KDLITH-GEN001`) work as for a Rust crate, and so do `--root`,
`--source NAME=DIR` (a document read from a named source is embedded
as `$NAME/PATH`) and `--handler`. The crate flags (`--crate`,
`--backend`, `--kdlith-*`, `--crate-version`, `--record-digest`,
`--extern-path`) are usage errors with `--lang go`. The meta-schema is
refused.

A schema whose types reuse a used schema's (`"probe.Viewport"`) takes
`--extern NAMESPACE=IMPORT`, the import path of the Go package
generated from the used schema; without one it is `KDLITH-GEN012`.
Generate the used schema's package first:

```sh
kdlith gen schema --lang go --go-package probe --out internal/probe schema/probe.kdl
kdlith gen schema --lang go --go-package shelf --out internal/shelf \
  --source probe=schema/probe --extern probe=example.com/app/internal/probe schema/shelf.kdl
```

The package embeds the used schema's text with its own (no named
source is needed at run time), uses the extern package's types
(`probe.Viewport`) and reads them with its exported `ReadViewport`
(every package exports `Read<T>` for each declared type). Its
`NewReader` calls `CheckUses()`, which refuses an extern package
generated from another version of the used schema
(`kdlith: use probe: the package … was generated from a schema of
digest …`): regenerate the used schema's package first, then this one.
Only direct uses need an `--extern`. A use no type names (a raw node's
`schema`) is refused: it is not resolved when the schema compiles, so
there is no text to embed.

The package imports the runtime module
`github.com/ludvigalden/kdlith/pkg/go` (package `kdlith`), which
depends on `github.com/ebitengine/purego` alone:

```text
require github.com/ludvigalden/kdlith/pkg/go v0.0.0-…
replace github.com/ludvigalden/kdlith/pkg/go => ../kdlith/pkg/go
```

A module beside a kdlith checkout replaces it with the checkout; one
that is not requires a pseudo-version of the repository's commit (or
a `pkg/go/vX.Y.Z` tag). Run `go mod tidy` after the first generation.
Generate with the kdlith whose libkdlith the program will load: the
package opens its schema only in a core that compiles it to the digest
it was generated against.

## The core

`kdlith.Load()` finds the core once per process:

1. the file `KDLITH_CORE` names, and nothing else when it is set;
2. the path `kdlith core path` prints, for the `kdlith` on `PATH`
   (a release archive carries `libkdlith.so` or `libkdlith.dylib`
   beside the binary);
3. otherwise it fails (`kdlith.StatusLoad`) and says both ways to get
   one. In a relmap repository, pinning kdlith (`configure kdl.kdlith
   { pin "X.Y.Z" }`) has relmap install the binary and the library
   together.

A library that does not speak `kdlith-abi/1` is refused
(`kdlith.StatusABI`) before anything else is called. Linux and macOS
load it; other platforms build and fail at the load. `kdlith.Open(path)`
loads a given file.

## Reading

```go
schema, err := shelf.OpenSchema()
if err != nil {
	return err
}
reader, err := shelf.NewReader(schema)
if err != nil {
	return err
}
failed, err := reader.Read([]string{"library.kdl"}, func(item kdlith.Item[shelf.Item]) error {
	switch {
	case item.Record != nil:
		if item.Record.Err != nil {
			return item.Record.Err // a *kdlith.MismatchError: the value did not fit
		}
		if book, ok := item.Record.Value.(shelf.Book); ok {
			fmt.Println(book.Title)
		}
	case item.Diagnostic != nil:
		d := item.Diagnostic
		if d.SourcePath != nil && d.Line != nil {
			fmt.Fprintf(os.Stderr, "%s:%d: ", *d.SourcePath, *d.Line)
		}
		fmt.Fprintln(os.Stderr, d.Code, d.Text())
	}
	return nil
})
```

`Read` returns whether the reading failed (an error diagnostic) and an
error for what ended it: a `*kdlith.Error` with a `Status` and, where
the core wrote them, its `Diagnostics`; `kdlith.StatusOf(err)` reads
the status. Returning an error from the callback stops the reading and
returns it (`kdlith.ErrStop` to stop quietly).

**What a reading checks.** All that `kdlith vet data` checks: `Read`
binds and checks each item, and links the reading's references once the
last document is read. A reference that finds nothing (`KDLITH-REF001`),
a name declared twice (`KDLITH-REF002`), a declaration nothing
references (`KDLITH-REF007`) and a way round of `acyclic` references
(`KDLITH-REF008`) follow the items as diagnostics, and an
error among them makes the reading a failed one: take what the callback
gathered only once `Read` has returned.
`WithOptions(kdlith.ReadOptions{Local: true})` leaves references
unchecked, as `--scope local` does: for one file of a set whose others
declare what it names, or where the files are vetted elsewhere.

**Secrets.** A field with `sensitivity=secret` is a `kdlith.Secret[T]`
of its type (`*kdlith.Secret[T]` where it is optional). A reading
withholds what it holds: `secret.Withheld()` is true, and
`secret.Value()` gives the zero value and `false`.
`ReadOptions{Secrets: true}` hands the values over to a program that
needs them, and changes nothing else: no diagnostic, link or mismatch
quotes one, and the verdict is the same. Printing, formatting and
marshaling a `Secret` write `[redacted]` whether it holds its value or
not (an address, where `fmt` meets one in an unexported field), so a
record can be logged; only `Value` gives it. The paths of a record's
`Sites` name the keys of a secret map. A `Secret` is not comparable
with `==`: compare what `Value` gives. A document whose value is itself the text
`[redacted]` reads as withheld. A core older than the option withholds.

- **Items.** Each `kdlith.Item[shelf.Item]` is one of: a document
  starting (`Path`), a `Record` (role, node and type names, identity
  of a declaration, span, `Site`, `Parent`, `Document`, the `Value` as
  the package's type or `Err`), a `Diagnostic` (code, severity,
  message, source, span, line and column, labels, notes; `Render()` is
  the text the command line prints for it), a `Link`, or
  another kind with its `Payload`, whose `Bytes` hold a contribution's
  secrets under `Secrets`, and which prints as its length alone. Every item node's type implements
  the package's `Item` interface (`ItemKind` when the schema has a type
  named `Item`).
- **Options.** `reader.WithOptions(kdlith.ReadOptions{…})`: `Sites`
  (each record's `Sites`, the site of every field value and of each
  list element and map entry, by path: `tags`, `tags.0`, `labels.a`;
  `record.SiteOf("tags", "0")`), `ValueSites` (`Sites`, and the site of
  every value within a value by its path, a union's variant included:
  `body.0.para.text`), `Links`, `Local`, `Secrets`, `Profiles`,
  `Root`, `Sources` (named sources a `$NAME/` location addresses),
  `HostFS`, `HostValues`, `Texts` (each document item's `Text`, the
  document's text, as the core read it).
- **In memory.** `reader.ReadSources([]kdlith.Document{{Name, Text}},
  each)` reads entry documents held in memory. A document belongs to no
  source, so an import inside it other than a `$NAME/` location fails
  (`KDLITH-LOC001`), unless `Place` places it as a file of a directory:
  `&kdlith.Place{Dir: "docs"}` in the reading's root (else the
  process's directory), `&kdlith.Place{Source: "lib"}` at a named
  source's root. A core before `kdlith_reader_add_source_in` refuses a
  placed document (`StatusUnsupported`).
- **The host.** `reader.WithHost(&kdlith.Host{…})` answers the core's
  requests: `FS` (an `fs.FS`; a leading slash is its root) serves every
  file under `ReadOptions.HostFS` (nil: the operating system's files
  through Go); `Handlers` serve the context handlers the schema names
  (open the schema from `SchemaSource()` with `Handlers` set);
  `Value` answers absent computed defaults under `HostValues`. A
  host's error ends the reading with `StatusHost` and the reason.
  Contribution resolvers are not served from Go yet.
- **Linking.** `reader.Collect(paths)` (or `CollectSources`) reads
  whole with links; `reading.Resolve(ref)` gives the record a
  `kdlith.Ref` resolves to, and `kdlith.ResolveAs[shelf.Author]` its
  value as a type, or a `*kdlith.LinkError` naming the outcome
  (unresolved, ambiguous, external, unmet qualifier).
- **Batches written elsewhere.** `reader.Decode(batches, each)` types
  batches `kdlith vet data --format wire` wrote under the same schema.

## Types

A schema's types become Go types: objects are structs with one
exported field per schema field and the KDL key as its `json` tag;
enums are `type T string` with a constant per member; unions are
structs of one pointer per variant with `Discriminator()`; `optional<T>`
is a pointer (or the slice or map itself); `nullable<T>` is
`kdlith.Nullable[T]`; maps keyed by strings are Go maps, maps keyed by
references and every `ordered-map` are `kdlith.OrderedMap`; references
are `kdlith.Ref` (a reference type is a struct embedding one); assets
are a struct embedding `kdlith.Asset`; `Decimal` is `kdlith.Decimal`,
its spelling. Each marshals to the same JSON as the Rust crate's serde
form.

## Schemas from a named source or a cache

`SchemaSource()` is what `OpenSchema` passes; set its `CacheDir` to
keep the compiled schema across processes (a new process then opens it
in under a millisecond), and open it with `core.OpenSchema(source)`.
Documents the schema reads from a named source are embedded; the named
sources a document under the schema reads are passed in
`ReadOptions.Sources` (relmap's map, for one, reads its schemas'
`$relmap/…` documents).
