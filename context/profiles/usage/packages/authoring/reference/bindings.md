# Bindings

A binding maps KDL syntax into a logical field.

## Node declarations

```kdl
node card role=record type=Card {
    parents deck
    field title arg=0
    field labels { from { children label } }
    children label min-occurs=0 max-occurs=2
}
```

`node NAME` with optional `role=`, `type=`, and either `parent=` or a
`parents` child; a node with neither is a root node. A parent no node is
named is `KDLITH-SCH006`. Every field the node's type, or one a case
selects, requires must be bound, or have a fallback: one nothing fills is
`KDLITH-SCH005`. `root=#true`
beside a parent admits the node at the root as well, so one
declaration covers a recursive container that may also start a
document. A declaration may carry `description=` documentation and
`annotation NAME VALUE` facts, which are metadata the processor never
enforces. `parents group=NAME` places the node under every member of
a declared group; `group NAME MEMBER...` under `schema` names the set
once.

## Multi-name declarations

```kdl
node name synonym definition description type=Designation parent=concept {
    field value arg=0
}
```

A declaration may spell several names: `node A B C ...` binds the one
body under every spelling, exactly as the same declaration repeated
once per name does. Each spelling is its own field-source node, so
bound items, the `bound` and `plan` views, and the generated `Item`
variants distinguish the spellings; a generated crate carries one
variant per spelling beside the one `ItemVariant<T>` matching them
all. Name admission is per spelling and fail closed: a spelling that
collides with another declaration under the same placement is
`KDLITH-SCH004` at compile, a non-kebab spelling `KDLITH-BND003` at
bind, and any failing spelling fails the whole declaration.
Placement (`parent=`, `parents`, `parents group=`, `root=#true`),
profiles, compact sources, and `include` splice treat the declaration
as one node with several admitted names; effects apply per spelling
as the separate declarations would.

## Field sources

Shorthands on a `field` binding: `arg=N`, `property=NAME`,
`child=NAME`, `context=SLOT`. A `from` block spells explicit
sources: `argument`, `args`, `property`, `child`, `children`,
`entries`, and `context`. Several sources may populate one field;
`collision reject` makes supplying more than one an error even with
equal values — there is no implicit precedence.

`args` collects the remaining positional arguments; `children`
collects repeated children in order. An `entries NODE
key="arg(0)" value=TYPE` envelope consumes the selected argument as
the map key exactly once, the rest of the node binding as the value.
The entry node is declared like any child, and binds the object type
`value=` names:

```kdl
object EnvVar {
    field value String
}
node service role=record type=Service {
    // In the type: field env "map<String, EnvVar>"
    field env {
        from {
            entries env key="arg(0)" value=EnvVar
        }
    }
}
node env type=EnvVar parent=service {
    field value arg=1
}
```

What a source gathers decides the type its field needs: `args` and
`children` gather a list, `entries` a map, and one `child` hands over one
value. A field that holds no such value is refused (`KDLITH-SCH020`), as
is a field fed by a child one of whose cases binds a type the field does
not hold. A node with a role is an item of its own, never a field's value:
`child` refuses one, and `children` admits it and collects nothing.

A map from a name to a bare scalar has no such spelling: the value is an
object with one field.

A child that only carries values needs no declaration of its own: a
source nested in `child` or `children` takes the values from it. So
`ports 80 443` fills a list:

```kdl
node service role=record type=Service {
    // In the type: field ports "list<U64>"
    field ports {
        from {
            child ports {
                args
            }
        }
    }
}
```

One value on each of several children fills a list too, here
`approver ada` and `approver lin`:

```kdl
node step role=record type=Step {
    // In the type: field approvers "list<String>"
    field approvers {
        from {
            children approver {
                argument 0
            }
        }
    }
}
```

A `node ports parent=service` instead binds an object, which a list
field can't take (`KDLITH-SCH020`).

A `children-group GROUP` or `child-group GROUP` source in a `from`
block admits every member of a declared node group as a source
spelling: at compile the group splices one `children MEMBER` or one
`child MEMBER` source per member at the reference's position, in
member order, exactly as the hand-written repeated form spells them.
A `child-group` field over several members is several alternative
sources, so it carries `collision reject` like its hand-written form;
naming an undeclared group fails compilation (`KDLITH-SCH006`), and a
member spelled both concretely and through the group in one field is
a compile-time duplicate (`KDLITH-SCH005`).

Two derived sources fill a field from its context instead of its
syntax. `from { ordinal key=FIELD }` supplies the field, when nothing
else does, with the node's ordinal among its same-named siblings
under the same parent — counted from 1 per key value and spelled
`key.1`, `key.2`, or bare `1`, `2` when no key is named — so a
collection of mappings may omit an id that repeats its source code.
The key field holds a string, or a reference (`ref<T>` or a declared
reference type): a reference keys by the text it composes into an
identity — explicit qualifiers or else the context namespace, then
its name — so `S1` and `A:S1` written in namespace `A` share one
counter, while a bare `S1` in two namespaces counts twice.
`from { parent FIELD }` supplies the field, when nothing else does,
with the value the enclosing node bound in the named field of its
header, so a child that always repeats its parent's code spells it
once on the parent. An explicit value wins over both, the derived
value composes the declaration's identity like any bound field, and
the compile checks fail closed: the field must admit only strings
(ordinal), the key must be declared and string- or reference-typed,
the parent's field must be declared, and the
parent's field must come from the parent's header
(`KDLITH-SCH005`/`KDLITH-SCH006`); an occurrence with no parent or no
parent value leaves the field absent (`KDLITH-BND004`).

## Compact child spelling

A `child` or `children` source may carry `compact=#true`: the child
may then also be spelled as a property `NAME=VALUE` of the node the
source selects from, binding exactly as a `NAME` child carrying
VALUE as its argument, at the property's position. It qualifies only
when the child's one argument fills everything it binds; anything
richer keeps the block form (`KDLITH-DLC005` on the source,
`KDLITH-BND005` on a property spelling a non-compact child).
Properties cannot repeat a name — a repeated property is
`KDLITH-SYN003`, checked before the compact splice — so a compact
source admits at most one term per child name; spelling a name more
than once uses the block form. In a case body the property spells the
child under that case alone.

## Cardinality and conditions

A child is permitted only when a field binding consumes it or a
`children NAME` rule names it; `min-occurs` / `max-occurs` bound
occurrences, minimums checked at scope completion (`KDLITH-BND002`).
A children rule may carry `when property=FIELD equals=V` branches
and `when-all` / `when-any` combinators, each branch root with its
own bounds; the rule's own bounds are the fallback when no branch
matches, and a rule with branches must spell at least one bound of
its own (`KDLITH-SCH019`). Branches must be provably disjoint
(`KDLITH-SCH017`); the gating property must be a scalar or enum field
(`KDLITH-SCH016`), of this schema or one it uses, and each value one the
field's type has.

`severity=warning` on the rule makes too few or too many a warning, and
`message="…"` says it in your own words (`types.md`, Messages of your own),
the branches' bounds included:

```kdl
children point max-occurs=5 severity=warning message="{name} has {point.count} points: five is the most one remembers"
```

A child a field takes once (`child NAME`) stays refused when it is there
twice: the field could hold only one of them. One a required field takes is
an error where it is missing (`KDLITH-BND004`), whatever the rule warns of.

## Cases and dependent values

A `cases` block selects the logical type a node binds as by property
value: `case property=NAME equals=V type=TYPE` children evaluated
top-down, with an optional `otherwise type=TYPE`. A case-selected
object type binds closed: its required fields are checked as the
node's own (`KDLITH-BND004`) and a field the selected type does not
declare is refused (`KDLITH-BND014`). Its literal `fallback`s supply
absent values on the matched instance as the node's own do — a
fallback on a field the node declares fills it, before the fallback
the node's own type gives that field, and a field only the selected
type declares rides the record with its fallback value — while another
case's or `otherwise` instance gets neither. A fallback of the node's
own type fills no field the selected type does not declare.

A node's values are read once, as its own type has them. Where the
selected type gives a field another type, such as an enum for a string,
the value is judged against that too (`KDLITH-BND003`, `KDLITH-BND008`)
and stands as it was read. A type no such value can have is refused at
compile (`KDLITH-SCH020`): a number for a string, or a codec or an asset
for one, since the text was never read through it.

A case body may also carry `field` and `children` binding
declarations, of fields the node's own `type=` declares, adding to the node's common ones exactly while that
case matches:

```kdl
node figure role=record type=Figure {
    field id arg=0
    field kind property=kind
    field title property=title
    cases {
        case property=kind equals=funnel type=Figure {
            field depth property=depth
            children section min-occurs=1
        }
        case property=kind equals=bar type=Figure {
            field note property=note
            children segment min-occurs=1
        }
        otherwise type=Figure
    }
}
```

A node whose value no case names binds as `otherwise` says; without an
`otherwise` it is refused (`KDLITH-BND001`).

The common bindings always bind, for every case. A matched case's
bindings add to them; under any other case, or `otherwise`, they
contribute nothing: another case's child is an
unknown node (`KDLITH-BND001`) and another case's property an unbound
entry (`KDLITH-BND005`). Two cases may read one argument, property or
child each into a field of its own, or bind one field each in its own
way; the matched case says which. A
case-level children rule enforces its
bounds only under its own case, composing with the rule's `when`
branches. A field one case binds alone should be optional in the
node's type, since it is absent wherever that case does not match, its
fallback too; `vet schema` warns of one that is not (`KDLITH-SCH025`).
A case-level binding naming what the node binds in common — a field
name, or a child name a common rule or field source takes — is
refused at compile (`KDLITH-SCH023`). A node whose cases declare
bindings settles its dispatch in the header: every case property
binds from a property and reads no context slot or type-declared
default (`KDLITH-DLC005`).

A case body may also carry a `children-group NAME` rule over a node
group. It expands, for that case alone, to one `children` rule per
member carrying the group rule's bounds and `when` branches, exactly
as if the members were spelled one by one:

```kdl
group controls button slider
node panel role=record type=Panel {
    field id arg=0
    field kind property=kind
    cases {
        case property=kind equals=form type=Panel {
            field buttons { from { children button } }
            field sliders { from { children slider } }
            children-group controls min-occurs=1 max-occurs=3
        }
        otherwise type=Panel
    }
}
```

A member a case already rules directly, or through an earlier group,
is `KDLITH-SCH005`; a member the node rules or consumes in common is
`KDLITH-SCH023`; an undeclared group is `KDLITH-SCH006`. Group
from-sources (`children-group` or `child-group` inside a case field's
`from` block) splice for that case alone, one source per member at
the reference's position, under the same duplicate and collision
checks as at node level.

A `value` block binds a node's remaining payload against a
referenced declaration's member (`against target=FIELD member=FIELD`
plus a `codec` such as `argument-tail`, `fixture-value`, `from-kind`,
or `from-type-name`). When the target declaration is not yet compiled
the binder emits a pending typed-binding item carrying the payload
raw; linking validates it against the resolved declaration's member
type (`KDLITH-REF005`). The item and that message show a
withheld payload in its place where the member, or the type it has, is
secret, for any type the reference may name. Under `from-type-name`,
where the declaration names the type, that is every payload of a schema
with a secret field.

A `from-kind` binding whose kind selects a choice set may name the
field holding it — `against target=FIELD member=FIELD choices=FIELD`
— so one declaration type can host two choice-checked payload
families, each under its own field; an omitted `choices` keeps the
default `choices` field, and a named field the referenced type does
not declare fails definition compile.

Under `from-type-name` the member holds a type name as a string, and
the payload binds under the declared type that string names: a bare
name resolves to the declared type it spells, and a `list<T>` or
`optional<T>` spelling admits those forms. A name no declared type
answers, or a payload that does not decode as the named type, fails
closed at link (`KDLITH-REF005`); a reference resolving external
carries no declaration, so its payload stays pending. Scalar-union
named types decode with the binder's scalar-union order, prefix first
then the first accepting un-prefixed variant.

## Path-typed values

A `value-from-path field=PATH` block types a node's remaining payload
by the field the path names, resolved against the subject type the
node's own case dispatch selects:

```kdl
node set type=SetOperation parent=changes {
    field path arg=0
    field kind property=kind
    value-from-path field=path
    cases {
        case property=kind equals=module type=ModuleCard
        case property=kind equals=concept type=ConceptCard
    }
}
```

A scalar payload binds through the same decode paths a static binding
of the resolved field's type takes, and a dotted path
(`validity.from`) walks the subject type's object fields. An
object-typed path admits the child block form: the child's properties
compose the payload, each checked in the resolved object's own field
types, and a child without any is refused (`KDLITH-BND001`). A path the subject type does not declare fails closed at bind
(`KDLITH-BND015`), as does a payload that fails the resolved field's
type (the same code a static binding produces). The dispatch's
selected type is the subject the path resolves against, not the type
the node binds as — its required fields and closed shape stay the
subject's. A node whose dispatch selects no subject type leaves its
payload a pending typed-binding item, preserved raw and never
validated: the bound view shows it, `read data` and export exclude
it. The named field must be one the node binds and admit only
strings, and no `value` block may sit beside it (`KDLITH-DLC005`); a
path-typed value is never a reference and never enters the link
stage.

## Raw subtrees

A `raw FIELD [TYPE]` member keeps the node's own children block as
text instead of binding it: the field holds the block's verbatim KDL
between its braces, byte for byte (comments, slashdashed nodes and
string spellings included), with its span in the host document. The
field's type is the built-in `raw-kdl`, or `optional<raw-kdl>` when the
node may be written without a block; no other field takes either type
(`KDLITH-SCH020`). `schema NS` names the use whose schema the text is
written in, and `profile P` a profile that schema declares
(`KDLITH-RAW002` for a namespace no use declares, `KDLITH-SCH006` for a
profile the used schema lacks):

```kdl
schema host version="1" {
    use "$probe/probe.kdl" as=probe version="0"
    node check role=record {
        field name String arg=0
        raw flow {
            schema probe
        }
    }
}
```

```kdl
check home {
    step "https://example.com"
}
```

The node's arguments and properties bind as usual; its children are
never bound by the host, so a declaration with a raw member may not also
bind or constrain them (children rules, a field fed by a child,
`children`, `entries`, `expand` or group sources, descendants, a
sequence, `value-from-path`, or `role=container`: `KDLITH-RAW001`). To
keep only part of a node's children as text, give the text a node of its
own and bind that node as a child. A `use` only a raw binding names is
untyped, so loading the schema never reads the used schema. Only `vet
data` reads the text with it (see the data verbs).

## Include expansion

An `include NAME` child splices the entries of the named keyed member
of a declaration into the collection being bound, at the expansion
point, in declaration order (`KDLITH-SCH009` on a cycle, `BND006` on
a key collision). Provenance records both the declaration site and
the inclusion site.

## Duplicate keys and compile checks

`duplicate-keys reject` on keyed collections is the fail-closed
spelling (`KDLITH-BND006`). The compiler rejects overlapping bindings
(`KDLITH-SCH003`), unconsumed arguments, and contradictory ownership
of children. Bindings compile into a plan; a definition's KDL is
never reinterpreted per record.
