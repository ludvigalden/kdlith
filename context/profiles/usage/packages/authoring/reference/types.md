# Types

Types say what a field is; bindings say how it is spelled. A logical
field is never inherently "argument 0" or "a child named x".

## Declarations

Inside a `types` container: `string`, `enum`, `object`, `union`,
`map`, `codec`, and `asset` declarations. Type expressions are quoted strings
(`"optional<list<String>>"`) checked by a registered grammar, not
evaluated. Constructors: `optional`, `nullable`, `list`, `map`,
`ordered-map`, `union`, `ref`. A map's key is text, so its key type is
`String`, a string type, an enum or a reference: `map<U64, T>` is
`KDLITH-DLC005`, and a string type with `pattern "[0-9]+"` keys a map by
numbers. Fields are required unless optional;
absence, null, and an empty list are distinct states. A list or map field
fed by children, arguments or entries holds an empty one where none is
written, so requiring it asks for nothing: bound the children
(`children label min-occurs=1`) or the list (`length labels min=1`).
Typed `optional<list<…>>` it is absent where none is written, and
empty where the child that spells the list is written with nothing in
it: under `from { child ports { args } }`, `ports` alone gives an empty
list and no `ports` gives none.
Only a type a case selects is held to it: where the node's own type has
the list optional and the case's requires it, one not written is missing
(`KDLITH-BND004`).

Built-in scalars are `String`, `Bool`, `Integer`, `Decimal`, `U64`,
and `ValueExpr` (any single KDL scalar checked against the holding
field's type).

## Patterned strings and codecs

A `string` type may carry `pattern` (whole-string match),
`min-length`, `max-length`, a built-in `format` (`kebab-case`, `camel-case`,
`lower-snake`, `upper-snake`, `uuid`, `zero-padded` with `width`, or a
semantic format below), `references` to declarations written inside
its text (see `documents.md`, Identity and references), or a registered `validator` with a version, and a `layout` of `prose`
(paragraphs whose line breaks read as spaces) or `verbatim` (never
wrapped); `reference/layout.md` describes both.

A pattern, a format and a length may each say in your words what is wrong
with a text it refuses (Messages of your own, below):

```kdl
string Limit {
    format byte-size spelling=free message="{value} is no size: write one as 64 MiB"
}
string Tag {
    pattern "[a-z-]+" message="{value} is no tag: write small letters and -"
    max-length 20 message="{value} has {value.count} characters: a tag shows 20"
}
```

A text that breaks several is told of the first, in the order format,
pattern, `min-length`, `max-length`.

## Semantic string formats

Nine formats name what a string means. Each is a grammar, checked
whole-string and case-sensitively; a value that breaks it is the
value-type error (`KDLITH-BND003`) every format raises, with the rule it
broke as a note. The typed reader keeps the value a `String`.

```kdl
string Url {
    format url
}
```

| Format        | A value is                                                                                                                                                             |
| ------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `duration`    | one or more `<digits><unit>` groups, units `d h m s ms`, each at most once and in that descending order: `1h30m`, `250ms`, `0s`. No sign, decimal, or space; any number of digits; see below for `spelling=free` and `least=` |
| `byte-size`   | `<digits><unit>`, the unit one of `B KB MB GB TB KiB MiB GiB TiB`, in exactly that case: `512KiB`. No space or decimal; see below |
| `url`         | `http://` or `https://` (lowercase only), a host, an optional `:port` of one to five digits up to 65535, then an optional path, `?query`, and `#fragment`; see below  |
| `http-method` | one of `GET HEAD POST PUT DELETE CONNECT OPTIONS TRACE PATCH`, uppercase                                                                                                |
| `glob`        | a non-empty glob; see below                                                                                                                                            |
| `regex`       | text the engine's regular-expression support (the Rust `regex` crate's syntax) compiles as written, unanchored (a `pattern` is wrapped `^(?:…)$`, a `regex` value is not); the note carries the compile error. The empty expression compiles |
| `timestamp`   | an RFC 3339 date-time: `YYYY-MM-DDTHH:MM:SS`, an optional `.` and one or more fraction digits, then the offset `Z` or `+hh:mm` / `-hh:mm`; see below                    |
| `date`        | a calendar date, `YYYY-MM-DD`; `precision=` admits shorter ones; see below |
| `selector`    | a CSS selector list, Selectors Level 4; see below                                                                                                                                    |

**duration and byte-size.** `spelling=free` admits what people write
besides the strict form, which stays the default (`spelling=strict`):

- a duration may have a fraction (`1.5h`), the units `w d h m s ms us ns`
  (`µs` too), still each once and from the longest, or the ISO 8601 form
  (`PT2M`, `P1W2DT3H`). Years and months have no fixed length and are
  refused, as is what is finer than a nanosecond.
- a byte size is a whole number of bytes, at most 2^64 - 1: an amount that
  may have a fraction and `_` among its digits (`1_024`), one space or none, and `B kB MB GB TB PB KiB MiB GiB
  TiB PiB`, or no unit for bytes (`64 MiB`, `1.5 GiB`, `1024`). `KB` is
  refused, since it is read as 1000 bytes and as 1024: write `kB` or `KiB`.
  The strict form has `KB`, which is 1000 bytes there, and no `kB`.

`least=` is the least one admitted, written as the type spells it, itself
included, and compared by what it amounts to (`1 KiB` is `1024`):

```kdl
string Timeout {
    format duration spelling=free least="1s"
}
```

The value stays the text as written; a program reads the amount from it.

**url.** The host is a name of dot-separated labels (ASCII letters,
digits, `-`, `_`; no empty label, none starting or ending with `-`,
one optional trailing dot, so an IPv4 address is a name) or an IPv6
literal in brackets, written as Rust's `Ipv6Addr` parses it (RFC 4291
text forms, an IPv4 tail included; `[::1]`, `[2001:db8::1]`,
`[::ffff:192.0.2.1]`). A zone identifier (`%25eth0`) is rejected: a zone
names an interface of one machine. No user information (`user@`). The path,
query, and fragment hold ASCII letters and digits, `-._~!$&'()*+,;=:@/`
(and `?` in the query and fragment), and `%` followed by two hex digits;
anything else, a space and any non-ASCII text included, is percent-encoded
or rejected. A path is empty or starts with `/`; a second `#` is
rejected. Other schemes, an uppercase scheme, and relative references are
rejected.

`format url schemes="https mailto tel"` names the schemes the value may
have, out of `http`, `https`, `mailto` and `tel`, in place of `http` and
`https`; each is lowercase and has its own grammar. After `mailto:` come
one or more addresses `name@host` separated by commas, then optionally
`?` and `name=value` header fields joined by `&` (with fields, the
addresses may be left out). After `tel:` come an optional `+`, digits
with the separators `-` `.` `(` `)` among them, and optional
`;name=value` parameters. Neither holds a space.

**date.** Four digits of year, two of month and two of day, as a date the
Gregorian calendar has: `2026-02-29` and `2026-13` are rejected. `format
date precision=month` also admits `YYYY-MM`, and `precision=year` that
and `YYYY`; `precision=day` is the default. The value stays the text
written, so a reader sees how precise it is.

**glob.** Tokens are a literal character, a backslash escape (`\*`), `?`,
`*`, `**`, a class, and an alternation. A run of three or more `*` is
rejected, as is a trailing backslash and an unescaped `]` that closes no
class. A class is `[` then an optional `!` or `^`, then one or more
members, then `]`: a character, an escape, or a range `a-z` (the end not
below the start); a `-` first, last, or right after a range is literal,
a `]` is a member only as `\]`, and an unescaped `[` inside is
rejected. An alternation is `{a,b,…}`: at least two non-empty
alternatives separated by `,`, each a sequence of the tokens above,
without a nested `{`; `{a}`, `{}`, `{a,}`, `{,a}`, an unclosed `{`, and
an unopened `}` are rejected. A `,` outside braces is a literal.

**timestamp.** The year has four digits (`0000`-`9999`); the month is
`01`-`12`; the day is `01` to the month's length, with February 29 only
in Gregorian leap years (divisible by 4, but by 400 when by 100); the
hour is `00`-`23` and the minute `00`-`59`. The separator is an
uppercase `T`, the zero offset an uppercase `Z`, and seconds are
required. The second is `00`-`59`, or `60` only when the instant is
23:59 UTC once the offset is applied (`23:59:60Z`, `18:59:60-05:00`).
The offset hour is `00`-`23` and its minute `00`-`59`; `-00:00` is
accepted. There is no lowercase `t` or `z`, no space for `T`, no offset
without a colon, and no value without an offset.

**selector.** A comma-separated list of complex selectors as
Selectors Level 4 writes them in a stylesheet rule or hands them to
`querySelector`; only the syntax is checked. The text has no leading or
trailing whitespace (browsers trim it; here one value has one spelling)
and is not empty. A complex selector is compound selectors joined by a
combinator: whitespace (descendant), `>`, `+`, `~`, or `||` (column),
the last four with optional whitespace around them. A compound selector
is, in order, an optional type selector (`a`, `*`, `ns|a`, `*|a`, `|a`,
`ns|*`, `*|*`), then any number of `#id`, `.class`, `[attribute]`,
nesting `&`, and `:pseudo-class`, then any number of `::pseudo-element`
each followed only by pseudo-classes (`::part(x)::before:hover`); it is
not empty. An attribute selector is `[name]` or `[name OP value FLAG]`,
the name optionally `ns|name`, `*|name`, or `|name`, `OP` one of
`= ~= |= ^= $= *=` (no space inside it), the value a quoted string or a
name (not a number), and `FLAG` `i` or `s` in either case. A name is a
CSS identifier: ASCII letters, digits, `_`, `-`, any non-ASCII
character, and `\` escapes (one to six hex digits and an optional
whitespace, or one character other than a line break); it cannot start
with a digit or with `-` followed by a digit. A string is `'…'` or
`"…"` with escapes, and holds no unescaped line break. Whitespace and
`/* … */` comments are allowed where CSS allows them, and a comment
neither joins nor separates tokens: `a/**/.b`, `a /**/ b`, and
`:nth-child(2n+1/**/of a)` are valid, `a/**/b` is not (two names with no
combinator), and a comment at the very start or end of the text is
rejected like whitespace there. A backslash that ends the text is
rejected, though CSS Syntax recovers it as U+FFFD. A pseudo-element
(`::before`, and the one-colon `:before`, `:after`, `:first-line`,
`:first-letter`) ends its complex selector: `a::before span` and
`::before > a` are rejected, and a pseudo-element is not valid inside
`:not()`, `:is()`, `:where()`, `:has()`, `:host()`, `:host-context()`,
`::slotted()`, or the `of` list of `:nth-child()`; `:has()` is not valid
inside `:has()`. Other restrictions the specifications put on pseudo-elements
are not checked.

Pseudo-class and pseudo-element names are not checked against a list: any
identifier is accepted, so `:modal`, `::highlight(x)`, and a vendor name
validate, and so does a name a later specification adds. Functional
pseudos defined by the specifications have their argument checked:
`:not()`, `:has()` (relative selectors, a leading combinator allowed),
`:nth-child()` and `:nth-last-child()` (`An+B`, then optionally `of` and
a selector list), `:nth-of-type()`, `:nth-last-of-type()`, `:nth-col()`,
`:nth-last-col()` (`An+B`: `odd`, `even`, an integer, or `2n+1`, `-n+3`,
`n`, with whitespace allowed only around the sign of `B`), `:lang()` (a
comma list of names or strings), `:dir()` and `:state()` (one name),
`:host()`, `:host-context()`, and `::slotted()` (one compound selector),
and `::part()` (one or more names); `:is()` and `:where()` take a
selector list that may be empty and have empty entries (`:is(a,,b)`),
though a non-empty entry must itself be valid, where a browser would
drop it. One of those names written without its parentheses (`:not`,
`::part`) is rejected, and `:host` alone is fine. Any other functional
form holds a balanced, non-empty run of tokens: closed strings,
matching `()` `[]` `{}`, and no `;` or `!` outside a bracket. Nesting
more than 128 functional pseudos deep is rejected. A leading combinator
(`> a`) is a relative selector and is only valid in `:has()`; at the top
level, and in `:not()` or `:is()`, it is rejected.

The JSON Schema of a format is in the data package's `reference/export.md`.

A pattern codec decodes a matching string into a typed value:

```kdl
codec Stamp output=U64 {
    match #"(?<n>[0-9]+)"#
    capture n U64
}
```

The `match` must cover the whole string; `capture` children type each
named group and the capture set must cover the named groups exactly
(`KDLITH-DLC005`). `output` may be a scalar, for a single capture, or an
object with a field for each capture, and with no required field that
nothing captures, whatever its `fallback`: a value a codec reads holds what
its captures give and no more, while the same type bound from a child gets
its fallbacks. A captured text is checked
against the field's type too, so an enum or a pattern may stand there; a
type of another kind is refused. A capture typed `optional<T>` whose
group takes no part in the match is absent. An object's `constraints`
hold for what the codec reads as well: a text that breaks one is not of
the type, with the constraint in a note. A constraint that only warns
(`severity=warning`) says nothing there.

A codec name is usable wherever a type expression names a type; the
value decodes at bind time while provenance keeps the original
spelling. An optional `namespace NAME` records the reference
namespace a decoded identity belongs to.

A capture may be typed by the codec itself, or by a union or reference
that leads back to it: a list's tail is a list. A text is read through
at most 128 codecs, unions and references, one within another. One
nested deeper is refused as not of the type, a union's too, though
another variant would hold it. So a long list is better written as
arguments or children.

## Assets

An asset type declares a field whose value is a location naming a
file or directory that is not a KDL document:

```kdl
asset Spec {
    kind file            // file (default) | dir
    extensions yaml yml  // without the dot; none admits any
    base source          // document (default) | source
    patterns #true       // a pattern expands as one item of a list
    digest #true         // record a content digest
}
```

The reading resolves the value as it resolves an import location and
checks that it exists, its kind, and its extension; it never reads
the content beyond the digest. See the `data` package's
`imports_and_sources.md`.

## Generic types

A declaration may declare type parameters (`parameter T`) and be
instantiated as `T<A, B>`. Parameters substitute at compile time, so
no generic survives into a compiled plan; arity is checked, and an
instantiation cycle is rejected (`KDLITH-SCH009`).

## Unions

A union lists its variants, each a node name and a type:

```kdl
union Target {
    variant channel Channel prefix="#"
    variant port U64
}
```

A variant is selected by the node name that spells it. A
variant may carry `prefix="…"`: for a union bound from a scalar
value, the variant is selected when the value's text starts with the
prefix, and a scalar no prefix selects binds as the first
un-prefixed variant, in declaration order, whose type accepts it.
The prefix stays in the text the variant's type reads: a pattern or codec
no text beginning with it can match, or an object, is `KDLITH-DLC005`,
unless a child of the variant's name or a node of its type gives the value.
A scalar spelling routed into a reference-typed variant binds as the
decoded reference, which a generated typed reader decodes into that
variant exactly as binding routed it.
Prefixes are checked pairwise at compile time (`KDLITH-SCH010`); once
a prefix selects a variant, a failure inside it is an error, never a
fallback.

## Constraints and sensitivity

An object type may declare explicit policies, in one `constraints`
block beside its fields:

```kdl
object Service {
    field name String
    field level String {
        fallback info
    }
    field host "optional<String>"
    field socket "optional<String>"
    field ports "optional<list<U64>>"
    constraints {
        exactly-one-field host socket
        bound ports min=1 max=65535
        length ports max=8 severity=warning
    }
}
```

`all-or-none`, `requires`, `at-most-one`, `exactly-one-field` and
`at-least-one-field` say which fields go together, enforced by the
binder (`KDLITH-BND011`, `KDLITH-BND013`). The others judge what one field holds:

| Constraint | Asks | Broken |
| --- | --- | --- |
| `bound F min=N max=N` | that a number is in the range; `above=N` and `below=N` leave out the end itself. An end is any number, below zero or with a fraction too, and they are compared on the exact value: `0x1388`, `5000` and `5e3` are one | `KDLITH-BND012` |
| `length F min=N max=N` | that a list has as many elements, whether it came from arguments, children or a property | `KDLITH-BND012` |
| `distinct F` | that a list holds nothing twice; see below | `KDLITH-BND018` |
| `text-length F min=N max=N` | that a text is as long, in characters, or with `unit=words` in words between whitespace | `KDLITH-BND017` |
| `matches F "RE"` | that the pattern matches the whole text | `KDLITH-BND017` |
| `excludes F "RE"` | that the pattern is found nowhere in the text | `KDLITH-BND017` |

Of a list, `bound` and the three on text judge each element alone, and the
error stands at that element. A constraint with no end or whose ends
cross, one whose field is of another kind, a pattern that does not compile
and an `excludes` found in every text are `KDLITH-DLC005`. No more is
checked: a `matches` that no text of the field's type meets is accepted.

`distinct` reports each repeated value once, where it stands a second
time, with a note at the first; of a list a context slot fills, at the node. Values are compared by what they are:
numbers by their value (`0x10` is `16`, `10.0` is `10`), texts letter for
letter, and references and assets as they are written, in one document and,
of references, one context.
What is told as the same always is. Two spellings of one declaration, as
`emma` and `home.emma` in the namespace `home`, are not told: which one a
reference names is only known once the whole reading is linked. Which variant of a union read a value is not
compared: `#a` that a codec reads as `a` is the same as the text `a`. A list
merged of contributions is not judged as a whole, as by no constraint. A
list of objects, maps or lists has nothing to compare by and is
`KDLITH-DLC005`; that nodes differ is said by an identity in a
`scope=document` domain, or one that composes the parent's name
(`documents.md`).

A string type can say `pattern`, `min-length` and `max-length` too. The
type refuses the value wherever it is used, so it never binds; a constraint
belongs to one object, and may only warn or apply at times. Both may have a
message. A string type takes no `severity=`: put what should only warn in a
`text-length`, a `matches` or an `excludes`. Use the type for what the text
is, the constraint for what you think of it.

Each constraint may carry
`severity=warning`: a breach is then reported under the same code as a
warning, the node binds, and the run passes unless `--warnings-as-errors`
is given. `severity=error` is what a constraint says without it. Each may
also carry a `message` of its own (Messages of your own, below). A field
holds a value once anything binds it — written, from context, a
literal fallback, or `#null`; only a field holding none is absent. A
list or map that no `optional` wraps is never absent, so one of the
five that names it is `KDLITH-DLC005`: type it `optional<list<…>>`.
One that only a case binds is absent under the others, and may be named.

A constraint applies to every value of its object, or with `when` only
while a field holds a value:

```kdl
constraints {
    at-least-one-field time severity=warning message="meeting {name} says no time" {
        when field=kind equals=meeting
        when field=kind equals=call
    }
}
```

It applies where one of its `when` holds, on the values the node ends up
with, fallbacks included. `field` is a field of the object holding one
value, and `equals` a value its type accepts; a secret field is refused, since a
breach would tell its value.

### Messages of your own

Each constraint, a `children` rule, the groups `exactly-one` and `at-least-one`
of a node, and a string type's `pattern`, `format`, `min-length` and
`max-length` take `message="…"`. It replaces the
text of the error and nothing else: the code, the severity and the place
stay, and the correction kdlith would print is left out, since yours says
what to do; of a string type, so is the note of the rule the text broke.
Where a codec reads the object, or a prefix picks the variant of
a union, the error stays kdlith's and yours is its note. Say what is wrong and how to put it right:

```kdl
constraints {
    at-least-one-field publisher author severity=warning message="source {id} names neither publisher= nor author="
}
```

prints `warning[KDLITH-BND013]: source s names neither publisher= nor
author=` for the source `s`.

| In a message | Stands for |
| --- | --- |
| `{FIELD}` | what the node holds in that field, as text; `(no FIELD)` where it holds none |
| `{FIELD.count}` | how many elements a list field holds; in a `text-length`, of the field it judges, how long the text is |
| `{CHILD.count}` | in the message of `children CHILD`, how many there are: such a rule is judged once, at the node that holds them, not at each child past the limit, save where the child fills a field that takes one: a second is refused where it stands |
| `{child}`, `{child.count}` | in the message of `children-group GROUP`, which rules each member in turn, the member at hand and how many of it there are |
| `{value}` | in the message of a string type's rule, the refused text |
| `{value.count}` | in the message of a `min-length` or `max-length`, how many characters the refused text has |
| `{{`, `}}` | a brace |

- A constraint's message names any field of its object, so a message names
  its node by the field that holds its name. In a `bound`, a `text-length`,
  a `matches` or a `distinct`, the field it judges stands for the value refused, not for
  the whole list, and in an `excludes` for the part the pattern found.
- The message of a group or a `children` rule names only fields read from
  arguments and properties alone, and in every case, since it is judged
  before the node is complete; a case's own rule may name what its case
  binds. A literal fallback counts; one that is computed, or that only
  a case's type declares, is refused. A field with a value its own error
  refuses reads `(FIELD refused)`.
- A text stands as it is, without quotes; write them in a raw string where
  you want them: `message=#"source "{id}" names …"#`. kdlith quotes a text
  where that is needed to see it: an empty one, one with leading, trailing
  or repeated spaces, and one with a line break or an invisible character
  read `""`, `"kg "` and `"k\ng"`.
- A value longer than 120 characters is cut, and a list is its elements
  with commas between; one without elements reads `(no FIELD)`. A secret
  field, or one that takes its value from a secret, reads `a withheld
  sensitive value`. Which rule of a string type a secret breaks is not told,
  so its lengths are then told as what they ask, not in your words, and the
  message of its format only where the type has no other rule.
- `all-or-none` with a message is one error, not one for each field the
  node lacks.
- Line breaks and runs of spaces in a message read as one space.
- `vet schema` refuses a message that is empty, has a brace that opens or
  closes nothing, or names a field it can't have or whose value has no text
  to show: an object, a map or a union with one of them (`KDLITH-DLC005`).

A string type's `validator`, a codec's `match` and a reference type's
`acyclic` take no message.

A logical field may carry `sensitivity=secret` or
`sensitivity=reference`: `secret` marks a resolved sensitive value,
`reference` an identifier that locates one. Every serialization and
diagnostic surface applies an explicit output policy — emit, omit, or
redact — and a `secret` field is never emitted unless the policy
explicitly says emit.

What a secret field holds stays secret wherever the schema hands it on,
and a schema that would show it is `KDLITH-DLC005`:

- A field that reads a context slot a secret field sets (`set token
  field=token`), takes it with `from { parent token }` or spells it into
  an ordinal (`ordinal key=token`) is `sensitivity=secret` too, under
  every type the `cases` of its node may select.
- A slot set from an object with a secret field has the object's type,
  not one that looks like it without saying which field is secret.
- A `handler` is given every field in the clear, and is taken to set the
  slot of each field's name, as `copy-fields` does. One that sets another
  slot from a secret field answers for it itself.
- No name is made of one: not an identity, a declaration's `arg=0`
  where it has no identity block, an import's path, `as=`,
  `repeated=` or `project`, a `value-from-path` path, a contribution's `layer` or `scope`, the
  slots `remove-from-args` names, or a slot that qualifies references.
- No link reads one of the declaration it names: not the kind, the
  choices or the type of a `from-kind` or `from-type-name` payload, a
  required `qualifier`, or an `open-world` arm's `system-member`.
- What a secret field decides still shows: the type a `case` on it
  selects tells that the value is the one the schema writes there.
- A raw block is text to this schema: the field that keeps it is
  `sensitivity=secret` where the schema it names has a secret field.
  `vet schema` refuses it otherwise, and `vet data` where it reads that
  schema for the first time; every other reading keeps the text as is.
- It holds no reference: nothing within a secret is linked, so one that
  names nothing would pass unsaid. Type it as text, or leave out the
  sensitivity.

`documented-default` is metadata only; `fallback VALUE`, a child of the
type's field as above (a node's own `field` takes none), supplies an
absent value of a node that binds the type; what a codec reads gets none. A computed fallback (`fallback computed=#true { dependency
"region" }`) is a descriptor the processor never computes — its value
arrives through the value-resolution hook (`--resolve-from` on the
CLI).
