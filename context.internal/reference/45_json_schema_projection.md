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
- **Unions.** An `anyOf` of the variants' schemas, each titled by its
  discriminator, following the engine's first-match dispatch
  (`decode.rs`): a prefixed scalar variant carries `pattern: ^<prefix>`
  (escaped), and each un-prefixed scalar variant carries `not: {type: string, pattern:
  ^(?:<all prefixes>)}`, since a prefix selects its variant with no
  fallback. Prefixes of one union never overlap (`SCH010`), so prefixed
  branches exclude each other. A variant of an object, map, or union
  or map type is spelled by a child node, and the binder wraps its
  value under the discriminator (`bind/mod.rs`), so it projects as the
  closed one-member object carrying it (`Spelling::Child`). A variant
  that is itself a union binds its scalars directly and its child-bound
  variants under their discriminators: an `anyOf` of the inner union
  bare and wrapped (`Spelling::Either`), which also admits an inner
  child-bound variant spelled bare, a looseness. A prefixed variant of
  a non-string schema gets `type: string`, and its prefix pattern joins
  an existing pattern through `allOf`.
- **Constraints.** `bound` is `minimum`/`maximum` on the field (on
  `items` for a list), merged with a built-in's own range;
  `requires` and `all-or-none` are `dependentRequired`, without the fields that have a fallback; a bound on a nullable list reaches `items` inside its `anyOf`; `length` is `minItems`/`maxItems` on the array; a constraint of `severity=warning` projects to nothing, since a JSON Schema can only refuse; `exactly-one-field`,
  `at-least-one-field` (an `anyOf`) and `at-most-one` are `allOf` entries over `required`. `U64` has
  `maximum: 18446744073709551615`. `Integer` accepts `1.0` in 2020-12, a
  known limit.
- **Map keys.** `propertyNames` is the key type's `$ref` for an enum,
  pattern, or other string type, and a digits pattern for `Integer`
  (signed) and `U64`. The engine never binds a map with such keys
  (`BND003`: expected U64, found a string), so the projection states
  the key type only.
- **Patterns.** A string or codec pattern is wrapped `^(?:…)$`, as the
  engine matches it, so the JSON Schema's unanchored search agrees.
  The case formats and zero-padded width become the pattern that
  spells them, and so does `date`, with `format: date` where only whole days are admitted (they match the byte rules of `StringFormat::matches`);
  `uuid` maps to `format` and also carries its hex pattern, since a validator need not enforce `format`. A declared reference type keeps its syntax codec's pattern. A string type with both a format pattern and
  its own pattern keeps its own in `pattern` and the format's under
  `allOf`. The semantic formats: `duration`, `byte-size`, and
  `http-method` are exact whole-string patterns (the duration one is one
  alternative per first unit, so it is non-empty without a lookahead);
  `url` is `format: uri` and `timestamp` `format: date-time`, each with a
  `description` that says what kdlith checks beyond the JSON Schema
  format (a URL of the admitted schemes without user information, the schemes as a `pattern` when declared; seconds and an
  uppercase `T` and `Z`). `regex` has no `format`, a decision made
  on evidence: JSON Schema's `regex` means ECMA-262, and kdlith accepts
  the Rust regex crate's dialect, a different language rather than a
  stricter one. Node's `RegExp` throws on `(?i)abc` and `(?P<n>a)` with
  or without the `u` flag, reads `a\z` as a literal `z` (an error under
  `u`), and reads `[[:alpha:]]` as a class of `[:alph` followed by `]`
  (an error under `u`, a nested class under `v`), while lookaround and
  backreferences go the other way. A validator enforcing `format: regex`
  would reject the common kdlith values, so only a `description` names
  the dialect ("A Rust regular expression (regex crate syntax), not
  ECMA-262") and says it is why there is no `format`. `glob` and
  `selector` have no exact regular expression, so a `description` names
  the kdlith format; `selector` has no `format` of its own because JSON
  Schema defines none for CSS. A validator cannot be expressed and is named in a
  description.
- **Unsupported.** Object constraints, defaults, enum member
  descriptions, and text layout are not projected. A codec is its wire
  string with the anchored pattern and a description of its output
  type; an asset a string with a description of the location.
- **Raw nodes.** A `raw-kdl` field is its text, the node's children
  block: `{"type": "string", "contentMediaType": "application/kdl"}`,
  inline (never a `$defs` entry, like a built-in). The type has no
  schema of its own; the raw bindings that fill the field are node
  declarations, so `object` looks for the declarations whose `type` is
  the object and whose raw binding fills the field. When all of them
  name the same used schema and profile, the member carries the
  `description` `KDL validated by used schema NS (profile P)` (without
  the parenthesis when no profile is named); when they differ, or none
  names a schema, there is no description, because no one schema
  describes the text. A field's own `description` replaces it.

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
beside the generic `help`. The route is taken only when the line has no `--emit` and has `--type`,
a help flag, or no `--format` either (so a forgotten `--type` is named
as missing); the flag scan stops at `--` (`is_export_schema`): `export schema --schema S --emit T
--format ndjson` still exports a data document named `schema`
(`processing/export/schema-named-document`). A line with neither falls
to the plain `export`, and its errors.

The verb reads only the schema through `list::load`, so it uses no
codegen, threads, processes, or `canonicalize`, and runs in the WASI
build unchanged.
