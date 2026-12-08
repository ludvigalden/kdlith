# The JSON Schema projection of a type

`Definition::json_schema(type_name)` (`pkg/rs/engine/src/json_schema.rs`)
returns the JSON Schema, draft 2020-12, of one declared type as a
`serde_json::Value`; `kdlith export schema` (`pkg/rs/cli/src/export_schema.rs`)
prints it. It exists so a tool's `input_schema` can be written once, as
a kdlith type. The mapping table users read is in the data package's
`reference/export.md`; this page is what a maintainer needs to change
it.

## What is projected

The projection describes the JSON form of a value: the KDL value
without its kind tags, so a string is a string, a list an array, an
object or map a JSON object. It reads the compiled catalogs only: no
data, no nodes, no bindings. A node's compact spellings (an argument,
a property, a child) never show; only the type does.

- The root type is written inline, with `$schema` and `title` (the
  name as asked). Every other named type is a `$defs` entry reached
  through `$ref`. The root also stays in `$defs` when a type reachable
  from it refers back to it (the `referenced` set), so a recursive type
  ends at a `$ref` to a complete entry.
- A built-in scalar is inline and never a definition. A reference type
  and `ref<T>` are inline strings with a description.
- A used schema's type is keyed `ns.Type`, its nested types
  `ns.Inner`, in the namespace as the using schema wrote it; a used
  schema's own uses compose (`ns.inner.Type`). The type is projected in
  the used definition's own catalogs.
- A `$defs` key is any type name, including an instantiation
  (`Pair<String, Mode>`); the `$ref` percent-encodes it as a URI
  fragment of a JSON pointer.

## Decisions

- **Order.** `$defs` entries are in name order (a `BTreeMap`); every
  other member keeps the declaration order of its type (the workspace
  enables `serde_json`'s `preserve_order`). The output is therefore
  deterministic, and the fixtures pin it byte for byte.
- **`required`.** A field is required unless its type is `optional<_>`
  or it carries a fallback (a literal or a computed default), since a
  reading fills it. Objects are closed (`additionalProperties: false`),
  as the binder rejects an entry no field consumes.
- **`nullable`.** A primitive (`string`, `boolean`, `integer`,
  `number`) widens its `type` to `["T", "null"]`, keeping its other
  keywords; any other schema, a `$ref` included, is
  `anyOf: [<T>, {"type": "null"}]`.
- **Unions.** A `oneOf` of the variants' schemas, each titled by its
  discriminator; a variant with a prefix adds `pattern: ^<prefix>`
  (escaped). This is exact only for disjoint variants: the scalar
  fallback to the first un-prefixed variant means a prefixed string can
  match that variant too, and `oneOf` then fails it.
- **Patterns.** A string or codec pattern is wrapped `^(?:…)$`, as the
  engine matches it, so the JSON Schema's unanchored search agrees.
  The case formats and zero-padded width become the pattern that
  spells them (they match the byte rules of `StringFormat::matches`);
  `uuid` maps to `format`. A string type with both a format pattern and
  its own pattern keeps its own in `pattern` and the format's under
  `allOf`. A validator cannot be expressed and is named in a
  description.
- **Unsupported.** Object constraints, defaults, enum member
  descriptions, and text layout are not projected. A codec is its wire
  string with the anchored pattern and a description of its output
  type; an asset a string with a description of the location.
- **Raw nodes.** The type kind has none yet; the match in `define` is
  exhaustive, so adding the kind is one arm: a string with
  `contentMediaType: "application/kdl"`.

## Errors and the verb

An unknown type (also an unresolved or missing qualified one) is the
registered `KDLITH-SCH001`; a generic declaration (its parameters are
unbound, so no schema exists until an instantiation fixes them) is
`KDLITH-EXP004`. Both are returned as a registered record, rendered by
the CLI, exit 1. The planning record named `KDLITH-EXP003` for the
unknown type; its message ("cannot emit …") speaks of `--emit`, and
`SCH001` ("unknown type …") says what is wrong.

`export` takes positional documents and has no subcommands, and its
required flags are named in goldens (`processing/cli/export-missing-arguments`),
so a clap subcommand beside them would change its usage. `run_with_sources`
in `pkg/rs/cli/src/lib.rs` instead tells `kdlith export schema …` apart
by its first two arguments before clap reads the line, and parses the
rest with its own `ExportSchemaArgs`; `help export schema` is handled
beside the generic `help`. An `export` line whose second argument is
`schema` never parsed before (it lacks the required flags), so no
existing line changes.

The verb reads only the schema through `list::load`, so it uses no
codegen, threads, processes, or `canonicalize`, and runs in the WASI
build unchanged.
