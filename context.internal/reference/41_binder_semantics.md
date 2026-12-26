# Binder semantics

The engine's binder (`pkg/rs/engine/src/bind/`) is the runtime
processor that turns a data document into processing items. It is
built from a compiled definition once and never reads the
definition's KDL.

## Dispatch and fields

Each node is matched by its parent's compiled scope, the active
profile, and its name. Arguments, properties, and children land in
the fields their bindings name and are decoded against the field's
type as they arrive. An entries envelope consumes its key argument
once; a repeated key under `duplicate-keys reject` and a second
source under `collision reject` are rejected. A union value is kept
under the name of the node that spelled its variant; a value whose
type is a codec decodes through it as it arrives. A node whose
declaration has a raw member binds its arguments and properties as
usual, while its children block is kept as text: the binder slices the
retained document between the block's `Children` and `End` events, passes
every node inside (`Disposition::Pass`: numbered, never bound) and
supplies the text, with its span, through the raw field's bind at the
node's close; a block-less node leaves the field absent.

An entries envelope's key decodes against its map's key type: a
string-keyed entry keys by the decoded string, a reference-typed key
binds the entry with its reference beside its written form, and a key
decoding to anything else is rejected (`KDLITH-BND010`, the node not
emitted, no key dropped). A value whose type names a declared
reference type binds a structured reference: the reference codec's
captures become qualifiers and name segments per the catalog row, the
`namespace` slot in effect at the bind position is captured only when
the policy admits context, and the domain is the type's `lookup`
(else its `target`).

A node with a `cases` block binds under the type its first matching
case selects; that type's required fields are checked like the node's
own (`KDLITH-BND004`, named `Type.field`), and the selected object
type is closed (`KDLITH-BND014`, whether the value was written,
filled by context or fallback, or spliced by an `include`). The
selected type's literal fallbacks supply absent values as the node's
own do, once the dispatch selects the type: a fallback on a field the
node declares fills that field, and a field only the selected type
declares rides the payload with its fallback value; an unmatched or
`otherwise` instance gets neither, and a required field whose
selected type declares no fallback stays missing. The case
selector is dispatch input and is always admitted; a part's payload
carries it only when the case-selected type declares a field of that
name. An `identity` block
pins its declaration's domain regardless of the selected type: the
composed identity registers under the block's domain, and only a
declaration without one falls back to the selected type's name (its
own when no case fired).

## Constraints at scope completion

After case selection, the binder enforces the node's declared type's
constraints and the case-selected type's (`KDLITH-BND011`): `requires
F G` fails when F holds a value and G none; `all-or-none` fails when
some but not all hold one, once per absent field. A field holds a
value once anything binds it — written, from context, a literal
fallback, the value resolver, or a collection default — so `#null`
and an empty list are supplied. Numeric `bound`s compare the number's
exact value, never a float (`0x1388`, `5000`, and `5e3` all equal
5000), each offender `KDLITH-BND012`, with absent or `#null` fields
unchecked and ends unsigned at this version. Exclusivity lists
(`at-most-one`, `exactly-one-field`, `at-least-one-field`) fail per broken list
(`KDLITH-BND013`), fields named never valued; a literal fallback or a
resolved computed default counts as present, an `include`-spliced
field counts like a declared one, and layered contributions apply
after binding and are outside the lists' reach. A node that breaks a
constraint, misses a selected type's required field, or holds a field
the selected type does not declare is not emitted.

`distinct` (`distinct.rs`) hashes each element of a list to a key once, so a
list costs its length: a number's exact value (one of base 2, 8 or 16 past
2048 characters is compared as written), a text, or all of a reference
that linking resolves it by: its text, the name and qualifiers its codec
reads there, its domain, document and context; an asset as written with its
type and document. So two references that are the same resolve alike, but
where union fields qualify from each other as siblings, a cycle linking
breaks at the last of them; that two spellings name one declaration only linking
can tell, which the binder does not foresee. Each value
held more than once is one `KDLITH-BND018` at its second place.

## Cycles of references

A reference type's `acyclic` is judged when the reading's links are known
(`link.rs`, `cycles.rs`). Each resolved reference is an edge from the
innermost declaration of a target type whose extent holds its site, found in
one sweep over the declarations by position. The strongly connected
components of those edges are found without recursion, and for each one a
breadth-first search from its first-written declaration gives one shortest
cycle. Beside the sorting, all of it is linear in declarations and references
for each acyclic type, and one component is one `KDLITH-REF008`, of which the message names nine declarations at most.
A way round that passes a declaration or a spelling the reading may not show,
or a name that may be the rest of a secret, is withheld whole.

## The author's messages

`message="…"` on a constraint, a children rule, a child group or a string
type's `pattern`, `format`, `min-length` or `max-length` (`Constraint::Told`,
`Judged::message`, `ChildGroup::message`, `StringType::pattern_message` and
its siblings)
replaces the text of the breach and its registered correction, never its
code, severity or span. `message.rs` reads it: whitespace folded, `{FIELD}`,
`{FIELD.count}` and doubled braces; `vet schema` refuses the rest
(`KDLITH-DLC005`), so filling one in cannot fail. A constraint is judged on
the node's bound values, so its message may name any field of the object. A
child group is judged when the block ends, before the fields its children
fill are bound, so its message may name only what arguments and properties
alone feed, with a literal fallback of the node's own type standing in, and
a children rule's the same and `{CHILD.count}`: a rule whose message
counts is judged when the block ends, once, with the count there is.
Names are checked as the rule is collected; what a value's type can show is
checked in `compile/messages.rs`, once used schemas are resolved. A
placeholder of a withheld field is `a withheld sensitive value`.
In a `bound`, a `text-length`, a `matches` or a `distinct` the judged field's own
placeholder is the value refused, in an `excludes` the part found, and
`all-or-none` is told once. A rule of a string type knows `{value}`, one of
a length `{value.count}` too, and the first rule a text breaks is told
(`decode.rs`, `broken`). Of a withheld value naming the one it broke would
tell of the value: it is told what the type asks for, a length in kdlith's
words, a pattern in its author's, and the format's message only where the
type has no other rule. A pattern of a union's variant, a codec's
capture and the constraints of what a codec reads carry theirs in the note.

## Rules that only warn

A constraint, a child group, a children rule, an identity's `referenced` and
a reference type's `acyclic` take `severity=warning`. A children rule that refuses stops at the first
child too many; one that warns counts it, since the node binds, and is
judged once the scope completes (`ScopeRules::judged`), a when branch's
bounds as the rule itself, a case's by its own rule. A `child` binding holds
one node, so a second stays refused (`Judged::single`). A constraint's
`when` (`Constraint::When`) is asked over the same filled values as the
constraint it wraps.

## Context, items, stream order

A context-bound field takes the slot's value only under `fallback`;
under `fixed` an explicit value must agree. A slot's value, like a
literal fallback, is decoded against the receiving field's type at the
bound node (`fed` in `bind/mod.rs`): the slot's own type admitted it,
but the field's codec, reference type, or list shape has not seen it.
A reference-typed field holds a reference decoded through its codec,
its site the bound node and its context the qualifier slot in effect
there; a `list<T>` field fed one `T` holds a one-element list; a value
the field's type rejects is `KDLITH-BND003` and the node is not
emitted. Fed references link like written ones. Because several fed
references share one node's site, a typed `Reading` keys its links by
site plus domain, name, and qualifiers. Effects follow the
declared timing, and a node that fails applies no following effects.

A bound node yields the item its role names; every diagnostic is an
item in the same stream; fields holding references stay provisional
until linking. A node's `NodeId.index` numbers it within its source
in document order as nodes open (pre-order); a node that does not
bind is numbered, but nodes written inside it are not; a node a
reading's demand passes over is numbered with every node inside it,
as binding them would number them, so the nodes after it keep the
indices a full reading gives them. A node's item
is emitted when the node completes (post-order). Each record and
declaration carries, as `parent`, the `NodeId` of the nearest
enclosing node whose role yields an item — a context control is
passed over — and `None` at a document's root level, including the
root of an imported document. The parent is always in the same
source, has a lower index, and is emitted later in the stream;
readers may rely on this order and linkage. An item's JSON writes
`parent` where there is one, so a cache entry keeps it
(`CACHE_CANONICALIZATION` 2). Each also carries, as `decl`, the position of the node declaration
that bound it among the definition's node bindings: the node index
`kdlith-wire/1` writes (`47_wire_contract.md`), so the writer looks
no node up by name. An item restored from a snapshot or cache carries
no `decl`.

Literals a definition writes (fallbacks, documented defaults, and
`set` values) are decoded against their types when the definition
compiles, through the same decoder.

A record carries no registered identity. Where a data lookup needs
one — `read data ID`, `list items`, and the snapshot index — it uses
the record's bound `id` field when that field holds a string
(`record_identity` in `pkg/rs/engine/src/list.rs`); a resolution item
is found by its target as the contributions wrote it. Where no record has
it, `read data ID` prints the declaration of that name, the parts of its
identity joined with dots as `list items` prints them; a name several
identity domains hold needs `--domain`, and under a `--scope` other than
`complete` only records are looked among.
