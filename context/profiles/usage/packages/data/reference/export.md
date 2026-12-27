# Export

`kdlith export` writes typed records as NDJSON. Selection
(`--emit`) picks which bound items export: the records and declarations
of a type, or with `roots` the items of the entry documents' top-level
nodes. `export` selects bound items only, so a pending typed binding is excluded.

## Lazy export

`--lazy` makes the export read on demand: the reading binds only the
nodes the emitted type can come from. A node whose item is of another
type, and inside which no node of the emitted type can be written, is
passed over where it opens — its text is scanned for its end, and
nothing in it is decoded, validated, or yielded. Imports are still
followed, a node whose effects reach its siblings still binds, and so
does every node on the way down to an emitted one, so each exported
record is byte for byte the record the same export without `--lazy`
writes, its node index included.

A lazy export trusts the tree for what it passes over: an error
inside a skipped node is not reported, and a skipped declaration is
not there to link against. It therefore links nothing and requires
`--emit TYPE` and `--scope local` (`KDLITH-CLI001` otherwise). Vet a
tree with `vet data`; export from a vetted tree lazily.

## The shape of a record

One line is one item, its values tagged with their kind:

```json
{"item":"record","data":{"node":{"source":0,"index":5},"type_name":"Decision","fields":[{"name":"text","value":{"kind":"string","value":"Hire"},"origin":5},{"name":"owner","value":{"kind":"string","value":"Cy"},"origin":5}],"origin":5,"validation":"valid","parent":{"source":0,"index":2}},"provenance":{…}}
```

A number's value is the text the document spells, `"0x10"` or `"1_000"`
as well as `"16"`: read it as a KDL number.

An absent field is left out, and so is `parent`, the `node` of the item this
one is written in, for an item at the document's root and for a
`contribution` (`item_stream.md`, Stream order). `validation` is `provisional` for an item
that holds a reference: it was validated before linking, which had the
whole reading to wait for; a run that ends well has linked it. The JSON
Schema below describes the plain value, which `--plain` writes.

## Plain values

`--plain` writes each line as the JSON object of the item's fields alone,
`{"text":"Hire","owner":"Cy"}`: no kinds, no node, no `parent`, no
provenance, and no type name, so emit one type at a time where the reader
must know it. It is what the JSON Schema of the type (below) describes:

- A number is a JSON number of the same value with every digit it was
  written with, `0x10` as `16` and `1_000` as `1000`. A reader that holds
  numbers as doubles rounds a long one. `#inf`, `#-inf` and `#nan`, which
  only a `ValueExpr` holds, are the strings `"#inf"`, `"#-inf"` and `"#nan"`,
  and so is the spelling of a number in base 2, 8 or 16 of more than 16,384
  digits, whose decimal digits are not worked out.
- A map is an object by its keys, a reference the text it was written as, an
  asset its location, a raw field its text.
- A field typed by a codec is what the codec read, where the schema
  describes the text it reads.
- A redacted secret is the string `"[redacted]"`, whatever its type.
- An absent field is left out; a fallback that filled one is written.
- A `contribution`, which `--emit roots` may select, is its value.

Everything else is as without it: the selection, the linking, the delivery
and the sensitivity policy.

## Provenance envelope

Each exported record carries a provenance envelope beside its data:
the item's node (source and span), the source revisions its
locations name, a shared origin table whose entries are `literal`,
`derived` (with an operation and its inputs), or `resolved` (from the
value-resolution hook), and each field's index into that table. The
`origins` view writes the same envelope for every record,
declaration, and contribution.

## Asset values

An asset field exports as the `asset` value kind,
`{"kind":"asset","value":{"location":…,"source":…}}`, with a
`digest` where its type records one; its origin is the literal
spelling's site.

## Raw values

A raw field exports as the `raw` value kind,
`{"kind":"raw","value":{"text":…,"source":…,"span":…}}`, with the
binding's `schema` and `profile` where it names them and `validated`
(the used schema's name, version and digest) when a validating reading
read the text with it. Export never validates.

## Sensitivity

An explicit output policy decides how sensitive fields are emitted —
emit, omit, or redact. A `secret` field is emitted only when the policy
explicitly says emit; otherwise it is redacted (`[redacted]`), whatever
its origin, including a value the `--resolve-from` file supplied, and
wherever the object declaring it stands: in the item itself, within a
value of it at any depth, or on the path a `value-from-path` payload was
typed by. An object a node with `cases` bound does not say which type it
bound as, so a field one of those types declares secret is withheld
under each of them; typed by a declared union it names its type, and
only that type decides. A payload that found no type is kept as written,
as nothing says it is sensitive. Diagnostic messages never name a
concealed value, nor a secret one the policy emits, and what a secret
field holds names no reference and no declaration under any policy.

## Delivery

Under complete scope the reading is linked before delivery, and a
link diagnostic fails the run: atomic delivery publishes nothing. Under
`--warnings-as-errors` a warning fails it the same way.
Provisional delivery keeps the lines it already wrote with an
`KDLITH-EXP002` warning naming their count. Under local scope every
selected item exports with its references as written.

## JSON Schema of a type

`kdlith export schema --schema FILE --type NAME` (and the engine's
`Definition::json_schema(name)`) projects one declared type to a JSON
Schema, draft 2020-12, for a tool's `input_schema`. It describes the
JSON form of a value: the KDL value without its kind tags. The root
carries `$schema` and `title` (the type name) and is written inline;
every other named type is an entry of `$defs`, reached through
`$ref` (the root is kept there too only when a member refers back to
it). A type of a used schema is keyed `ns.Type`.

| KDL                                   | JSON Schema                                                            |
| ------------------------------------- | ---------------------------------------------------------------------- |
| object                                | `type: object`, `properties`, `required`, `additionalProperties: false` |
| field `optional<T>`, or with a fallback | left out of `required`                                                |
| `nullable<T>`                         | `type: ["T", "null"]` for a primitive T, else `anyOf: [T, {type: null}]` |
| `list<T>`                             | `type: array`, `items`                                                 |
| `map<K, V>`, `ordered-map<K, V>`      | `type: object`, `additionalProperties: V`, `propertyNames` when K constrains the spelling |
| enum                                  | `type: string`, `enum`                                                 |
| string `pattern`, `min-length`, `max-length` | `pattern` (anchored whole-string, its groups unnamed), `minLength`, `maxLength` |
| string `format`                       | `uuid` as `format`; the case, zero-padded, `duration`, `byte-size`, and `http-method` formats as the `pattern` that spells them (under `allOf` when the type has a pattern too), a duration's and a byte size's `least` and what the pattern of `spelling=free` cannot say as a `description`; `url` and `timestamp` as `format` `uri` and `date-time` with a `description` of kdlith's stricter check, a `url` with `schemes` with their `pattern` too; `date` as `format` `date` and the `pattern` of the forms its `precision` admits (the pattern alone below `day`); `regex` as a `description` alone, never `format: regex` (see below); `glob` and `selector` as a `description` naming the format |
| string `validator`                    | a `description`: a JSON Schema does not express it                     |
| union                                 | `anyOf` of its variants, each titled by its discriminator. A scalar variant is bare: a prefixed one carries `pattern: ^prefix`, an un-prefixed one `not: {type: string, pattern: ^(?:prefixes)}`. A variant of an object or map is spelled by a child node and bound under its discriminator, so it is `{type: object, properties: {disc: …}, required: [disc], additionalProperties: false}`; a variant that is itself a union is an `anyOf` of the inner union bare (its scalars bind directly) and wrapped |
| `ref<T>`, a reference type            | `type: string`, a `description` naming the target                      |
| `sensitivity=secret` field            | `writeOnly: true`                                                      |
| codec                                 | `type: string`, the anchored codec `pattern`, a `description` naming the output type |
| asset                                 | `type: string`, a `description` of the location                        |
| `String`, `Bool`, `Integer`, `Decimal`, `U64`, `ValueExpr` | `string`, `boolean`, `integer`, `number`, `integer` with `minimum: 0` and `maximum: 18446744073709551615`, any scalar |
| constraint `bound`                    | `minimum`, `maximum`, `exclusiveMinimum` and `exclusiveMaximum` on the field, on `items` for a list field; an end of more digits than a double holds is the next number outward, so the schema refuses nothing the bound admits |
| constraint `text-length`              | `minLength` and `maxLength` likewise; nothing for `unit=words`, which a JSON Schema does not count |
| constraint `matches`, `excludes`      | an `allOf` entry likewise: the anchored `pattern`, or `not` of a string with the `pattern`: where a validator reads a pattern otherwise than kdlith (below), the `not` may refuse what kdlith accepts |
| constraint `length`                   | `minItems` and `maxItems` on the list field (inside the `anyOf` arm of a nullable list) |
| constraint `distinct`                 | `uniqueItems` on the list field, which compares references as they are spelled |
| constraint `requires`, `all-or-none`  | `dependentRequired` |
| constraint `exactly-one-field`, `at-least-one-field`, `at-most-one` | `allOf` entries: `oneOf` or `anyOf` over `required`, or `not` of `anyOf` over pairs |
| any of these over a field with a `fallback` | that field counts as given, since reading fills it: the others are required in `allOf`, or refused by `not`; a computed fallback leaves the rule out |
| a constraint with `severity=warning` or a `when` | nothing: a JSON Schema can only refuse, and refuse always |
| map key type                          | `propertyNames`: the key type's schema for an enum or pattern |

Not projected: the rules of names and references over a whole reading
(`acyclic` among them), defaults, enum member descriptions, and the folding of
a prose string (named in a `description`). A union is an `anyOf`
because the engine dispatches by first match: a scalar with a prefix
belongs to that variant alone, and any other scalar to the first
un-prefixed variant that accepts it. JSON Schema 2020-12 cannot tell
`1.0` from `1`, so an `Integer` accepts `1.0` there. Patterns are the
engine's (Rust `regex`) syntax, which an ECMA-262 validator reads alike
for the common forms; a validator may ignore `format`, so `uuid` also
carries its hex pattern.

**Why `regex` has no `format`.** JSON Schema's `format: regex` means an
ECMA-262 pattern, and a `regex` value is Rust `regex` crate syntax, a
different language in both directions: `(?i)abc`, `(?P<name>…)`, `\z`,
and `[[:alpha:]]` are valid in kdlith, and an ECMA-262 engine (checked
with Node's `RegExp`) throws on the first two with or without the `u`
flag, reads `\z` as a literal `z` without it and throws with it, and
accepts `[[:alpha:]]` without a flag as a different pattern (the set
`[:alph` followed by `]`), throws under `u`, and accepts it under `v` as a
nested class;
lookaround and backreferences are the reverse, valid there and rejected
by kdlith. A validator that enforces `format: regex` would therefore
reject ordinary kdlith values (`(?i)` and `(?P<n>)` are the common ones),
so the projection leaves `format` out and the `description` says
"A Rust regular expression (regex crate syntax), not ECMA-262". An
author who wants the portable subset can add a `pattern`.
