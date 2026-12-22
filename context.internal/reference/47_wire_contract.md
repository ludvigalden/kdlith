# The wire contract: `kdlith-wire/1`

A reading's items as bytes, for a host that does not share the
engine's Rust types: the Go and TypeScript readers decode it across
the core's C ABI and its WASM reactor, and a generated Rust crate can
decode it too (`TypedReader::decode_wire`, behind the engine's
`typed-wire` feature). The contract string is `kdlith-wire/1`
(`kdlith_engine::wire::CONTRACT`); this note is its specification, and
`kdlith_engine::wire` (`pkg/rs/engine/src/wire/`) is its reference
writer and reader.

The design aims at the reading host's cost: a decoder walks the bytes
once, names nothing it can take by position, copies only the text it
keeps, and can step over anything it does not understand. Nodes,
types, fields, enum members and union variants travel as indices the
compiled definition fixes; the batch header pins that definition by its
digest.

## Framing

The stream is a sequence of batches, each a 24-byte header and a body:

| Offset | Size | Field                                                    |
| ------ | ---- | -------------------------------------------------------- |
| 0      | 4    | magic `KDLW`                                             |
| 4      | 2    | version, `1`, little-endian                              |
| 6      | 2    | flags, little-endian (below)                             |
| 8      | 4    | item count, little-endian                                |
| 12     | 4    | body length in bytes, little-endian                      |
| 16     | 8    | the definition's digest, little-endian                   |

The body is the items, back to back: each is its kind (a varint), its
payload length (a varint) and its payload. Every integer inside the
body is an unsigned LEB128 varint unless this note says otherwise;
nothing is aligned, since a decoder reads byte by byte and padding
would only grow the stream. A string is its byte length and its UTF-8
bytes; an optional string is a byte `0` (absent) or `1` and the
string; a list of strings is its count and the strings.

The digest is the definition's own (`Definition::digest`, the 16 hex
digits `vet schema` prints, read as a 64-bit number). A decoder holding
another definition refuses the batch before reading an item of it
(`KDLITH-WIR002` on the CLI); bytes that are not whole batches
(`KDLITH-WIR001`) are refused as well. A writer hands a batch on once
it holds about 64 KiB (`wire::BATCH_BYTES`, `WireWriter::with_batch_bytes`)
and never splits an item, so a batch is self-contained: a host can
decode batches as they arrive.

### Flags

| Bit | Name           | When set                                                        |
| --- | -------------- | --------------------------------------------------------------- |
| 0   | `FLAG_SITES`   | field values are wrapped in their sites (value tag `SITE`)       |
| 1   | `FLAG_ORIGINS` | each field block ends with its fields' origins                  |
| 2   | `FLAG_CONTEXT` | reserved for captured context; no writer sets it yet            |
| 3   | `FLAG_TEXTS`   | each document item ends with the document's text (a string)     |
| 4   | `FLAG_VALUE_SITES` | the values within a value are wrapped in their sites as well; set only beside `FLAG_SITES` |

Each is a reader's opt-in (`WireOptions::with_sites`,
`with_value_sites`, `with_origins`, `with_texts`; `kdlith vet data --format wire --include
sites|value-sites|origins|texts`). A batch without them is what a typed reading needs
and no more.

`FLAG_TEXTS` carries each document's text, the bytes its items were bound
from, so a host can show or keep what was read without reading the file
again (a document held in memory, a host's files). It came after the
first release of `kdlith-wire/1` and follows this section's rule for a
minor addition: a new flag, which a reader opts into
(`KDLITH_WIRE_TEXTS`, Go's `ReadOptions.Texts`, TypeScript's
`texts`), and which changes the bytes only of the batches that set it,
as `FLAG_SITES` changes how a value is written. The text ends the
document item, after the place, so a decoder that predates the flag
and reads a document's leading fields still reads them; one that knows
it reads the text only where the header sets the flag. A new item kind
beside the document was the other choice; it was not taken because a
writer may hand a batch on between two items, so a host would hold a
document item it could not complete until the next batch, where the
text in the item is there when the document is. The reading carries
the text only when asked (`ReadOptions::with_document_texts`), so a
reading without the flag copies nothing.

## Item kinds

| Kind | Item              | Payload                                                                                                    |
| ---- | ----------------- | ---------------------------------------------------------------------------------------------------------- |
| 1    | document          | source id, path, optional digest, place (`0`, or `1`, optional source name, directory), and under `FLAG_TEXTS` the document's text |
| 2    | record            | record head, field block                                                                                    |
| 3    | declaration       | record head, identity (domain, name strings), field block                                                   |
| 4    | contribution      | node id, target reference body, value, optional layer, optional scope, origin, validation, place          |
| 5    | import            | node id, expression, targets, optional namespace, projected slots, repeated (`0` reject, `1` coalesce, `2` other), location, origin |
| 6    | pending binding   | node id, field, reference body, raw value, origin, node name, member, optional choices, codec             |
| 7    | expansion         | node id, target reference body, optional member, location, origin, optional owner, position               |
| 8    | diagnostic        | the diagnostic record as JSON text                                                                          |
| 9    | scope completion  | source id, optional node id                                                                                  |
| 10   | resolution        | target reference body, value, layers, optional scope                                                        |
| 11   | sources           | the sources item's data as JSON text                                                                         |
| 12   | link              | reference type index, reference body, optional node, optional field, key flag, optional attempt, outcome, candidates, gated, mistyped |

A **record head** is: node index, type index, node id (source id,
node index in its source), origin, validation (`0` valid, `1`
provisional, `2` invalid), place, optional parent node id. A **place**
is the node's span as start offset and length, then its site: `0`
none, `1` a location, `2` the span's own source and offsets, so only
start line, start column, the end line's distance from the start line
and end column follow. A **location** is a source id and both
positions (offset, line, column each). A **node id** is a source id
and an index; an optional one is a presence byte first.

A **reference body** is: domain, name strings, the written spelling,
qualifier count and each (key, value), optional context, location.

A **link** is one entry of the reading's link report
(`--include links`), written after the reading's items: the index of
its declared reference type (in the definition's `references` order),
the reference, where it was written (node, field, whether it is a map
key), the qualified attempt, the outcome (`0` resolved, `1` external,
`2` unresolved, `3` ambiguous, `4` unmet qualifiers, then their count
and each qualifier with its optional spelled and declared value), the
candidates (node id and identity each), and the gated and mistyped
declaration types.

Diagnostics and the sources item travel as JSON text: they are rare,
their shape is the diagnostic envelope's, and a host already decodes
that.

### Skipping

Every item carries its length, so a decoder steps over an item kind it
does not know and goes on (`Decoded::Skipped`; `inspect wire` counts
them on stderr). Every composite value carries its length too, so a
value tag a decoder does not know is stepped over the same way. A
later minor addition is a new item kind, a new value tag, or a new
flag; anything that changes the meaning of existing bytes is a new
version and a new contract string.

## Field blocks

A record's or declaration's fields are a **field block**, and so is
an object value's body:

1. the count `N` of the declared fields;
2. `N` values, in declaration order, an absent field written `ABSENT`
   (`0x00 0x00`);
3. the count of extra fields, those the declaration does not name, and
   each one's name and value;
4. the order trailer: `0` when the item listed its fields as the block
   does (declared ones in order, then the extras), else the count of
   present fields and each one's slot (a declared index, or `N` plus
   the extra's position) in the item's order, so a decoder restores
   the item exactly;
5. with `FLAG_ORIGINS`, for each present field in block order: its
   origin, a redacted flag, and its trace (the origin records: `0`
   literal and a location; `1` derived, the operation, a location and
   the input origins; `2` provided and its provider; `3` resolved, a
   location and its providers).

A typed decoder reads the declared fields by position and needs
nothing past the extras' count; a generic decoder restores names from
the definition.

## Values

A value is a tag byte, its body's length (a varint) and its body.

| Tag | Name      | Body                                                                                         |
| --- | --------- | -------------------------------------------------------------------------------------------- |
| 0   | `ABSENT`  | empty: a declared field that is not there                                                     |
| 1   | `NULL`    | empty                                                                                         |
| 2   | `BOOL`    | one byte, `0` or `1`                                                                          |
| 3   | `NUMBER`  | the number's spelling, as bound                                                               |
| 4   | `STRING`  | the text                                                                                      |
| 5   | `LIST`    | count, values                                                                                 |
| 6   | `MAP`     | count, then each key (a value: `STRING`, `ENUM` or `REFERENCE`) and its value                 |
| 7   | `REFERENCE` | a reference body                                                                            |
| 8   | `ASSET`   | location, source, optional digest, state (`0` detached, `1` written: type, text, location; `2` resolved) |
| 9   | `RAW`     | text, source id, both positions, optional schema, optional profile, validation (`0`, or `1` and schema, version, digest), document path |
| 10  | `OBJECT`  | type index, field block                                                                       |
| 11  | `ENUM`    | type index, member index                                                                      |
| 12  | `VARIANT` | type index, variant index, form (`0` node form, `1` scalar), the variant's value             |
| 13  | `SITE`    | location, then the value it wraps                                                             |

A writer types a value by the shape its field declares: an enum
member by index, an object by its field block, a union by its variant
(a node-form value by its discriminator; a scalar by the variant whose
prefix its text starts with, else the first variant without a prefix
whose type takes it, as binding chose), a declared map's keys by their
key type. A value its shape does not fit, a foreign or inline-union
type, or a type the writer cannot name is written generically by its
own kind (`STRING`, `MAP`, …), so a writer never fails on what binding
produced; a decoder takes either form. A resolved asset carries no
source-set fingerprint: that is the writing process's own, so an asset
decoded from the wire is opened through the reading that wrote it.

### Sites

With `FLAG_SITES` each field's value is wrapped in `SITE` with the
location of its trace's root, and a list or map gathered from several
supplies wraps each element in its own; a value nested deeper takes the
nearest site around it. With `FLAG_VALUE_SITES` those are wrapped too:
each field of a nested object, each element of a list within one, and the
value a union's variant holds, wherever a node or an entry of its own
spelled it. A path names them by field, position or key, and by the
discriminator of a variant a child node spells (`body.0.para.text`). It
is a flag of its own because it changes the bytes of the batches that
set it. A reader that lists sites by path spells every path out, so what
it holds grows with depth times the number of values. A decoder that does not want them steps over
the wrapper (`Cursor::value`); `inspect wire` lists them under a
record's `sites` (path, source, span, line, column).

## Indices

Every index is fixed by the compiled definition alone, so a generator
can emit it as a constant and the digest pins all of them:

- **Types**: the position in the definition's type catalog
  (`Definition::types`): the seven built-ins first (`String`, `Bool`,
  `Integer`, `Decimal`, `U64`, `ValueExpr`, the raw-KDL type, at 0 to
  6), then every declared type in declaration order across the
  contributing documents (each document's own order, documents in the
  order the definition's entry and imports contribute them), then each
  generic instantiation in the order the compiler first meets it — the
  declared types' fields in catalog order, then the nodes' fields,
  cases and fallbacks, then the context slots, depth first. A generic
  template keeps its index and is never written. A node-local item type
  (a record or declaration node with no `type=`) has no catalog entry:
  its items carry type index `0`, which no record's type can be, and
  their fields are the node's.
- **Nodes**: the position in the definition's node bindings
  (`Definition::bindings`), in the same contribution order. The binder
  carries it on each record and declaration (`BoundRecord::decl`), so
  the writer looks nothing up; an item restored from a snapshot is
  found by its node's name.
- **Fields**: an object type's compiled fields in declaration order,
  an `include` spliced where it is written; a node-local type's, the
  node's field bindings in order.
- **Enum members and union variants**: declaration order.

The definition's digest covers its summary, which lists the declared
types in catalog order and the nodes in binding order, so two
definitions that would index anything differently have different
digests.

## Where the bytes come from

`kdlith_engine::wire::WireWriter` writes items into a batch buffer it
reuses: `push` each item (and `push_links` the link report), `take`
each batch once `is_full` and at the end. `read_batches` drives a
`DataReader` through one: the CLI's `vet data --format wire` is that,
with links when asked. The writer encodes the engine's items after the
data reader's post-processing (asset resolution, contribution
resolution), not inside the binder: that post-processing rewrites
values, and writing from the bound items keeps one place that decides
what an item holds. The cost is one pass over values already in
memory (a 100 000-record reading encodes in about 27 ms against a
binding of about 180 ms); writing from the binder's frames would save
little of that while duplicating what the post-processing decides.

`decode_stream` is the generic reader: each item back as the JSON
line `vet data` prints, names restored (`kdlith inspect wire`).
`TypedReader::decode_wire` is the typed one: each record and
declaration through the generated handlers, by position.

## Positional decoding in Rust

Behind the engine's `typed-wire` feature, `FromValue` gains
`from_wire`, which the declaration macros implement for each generated
type: an enum reads its member index, an object its field block (a
`Fields` over the block, read by position), a union its variant index.
A type without one decodes the generic value. `Fields::take` keeps its
signature, so a generated crate's source is the same with the feature
on or off; without it the macros add nothing, and a consumer that only
reads documents carries no wire decoder.

In process, a typed reading does not go through the wire: the bound
record's fields are already in memory, and `Fields::of_item` reads
them where they are, each at the next place, with no index table and
no allocation (writing them as a field block and reading it back
measured slower than taking them by name).

## Where the decoders live, and the layout bytes

The format (`wire::format`, `wire::kind`, the cursor), the index tables
(`WireSchema`) and the positional decoders (`decode_records`,
`FromValue::from_wire` and the `Wire*` helpers behind `typed-wire`) are
`kdlith-typed`'s (`pkg/rs/typed/src/wire/`), which the engine
re-exports; the writer, and the tables built from a `Definition`, are
the engine's. A reader with no engine (a shared-backend crate through
`kdlith-shared`, a host of another language) gets the tables from the
core as **layout bytes** (`kdlith_schema_layout`; the encoding is
specified in `48_core_abi.md`, "The schema layout"): every type by
name and kind, every node by name with its type, enough to restore the
names a field block, a member or a variant stands for.

`WireSchema::to_layout` writes them and `WireSchema::from_layout`
reads them back (refusing another magic, another version, or bytes
left over); their digest is the batch header's, so a decoder checks a
batch against the schema it holds by one comparison.
`decode_records(wire, declarations, batch, each_record, each_other)` is
the typed reading of one batch without a `TypedReader`: each record and
declaration through the crate's handlers, every other item as its kind
and payload.
