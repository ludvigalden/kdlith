# Documents, imports, and profiles

## Structural document rules

`document { first { exactly-one A B } }` requires the first active
semantic node to be exactly one of the listed nodes; an import may
neither precede nor supply it. `document { following ... }` names the
nodes permitted after the first. Inside a node declaration,
`exactly-one A B` requires exactly one of the named children at scope
completion, and `at-least-one A B` one or more of them (`at-least-one A`
asks for that one child, as `min-occurs=1` does). Both take
`severity=warning`, which reports a breach as a warning and lets the node
bind, and a `message` to say it in your words (`types.md`, Messages of
your own). Descendant rules bound a named node anywhere in the
declaring node's subtree, never crossing an import boundary. An
ordered `sequence` of steps and alternatives compiles into the same
per-scope checks; repetition stays with occurrence bounds. A step's
absent bounds mean exactly once; `min-occurs=0` makes it optional (with
no `max-occurs`, at most once), `unbounded=#true` lifts the upper bound
(`step section min-occurs=1 unbounded=#true`; beside `max-occurs` it is
refused, `KDLITH-SCH005`), and `max-occurs=0` is refused
(`KDLITH-SCH005`), since the step would admit nothing. A child that
leaves a step before its minimum is met is refused where it stands
(`KDLITH-BND002`), the first step included, and the sequence is not
judged further in that scope: a broken order is one diagnostic.

Two things follow for the author. A child is counted for the earliest
step that still admits it, so of two steps in a row naming the same
node the first takes all it can: write one step with the summed bounds
instead. And a step counts for every node of the declaration: where
only one case, or one `when` branch, admits its child, give the step
`min-occurs=0`, or no node of the other cases can be complete.

A node that admits no child takes no children block: `name "x" {}`
and a block whose children are all commented out are `KDLITH-BND005`.
A node that admits children (through a case, only where the node
matched it), a container, and a node whose payload is bound raw or by
`value-from-path` may have an empty one.

## Imports

A schema whose documents import others declares the node that does it,
with the one role `source-import` and its first argument as the path; the
field's name is free. A node within another needs the parent's
`children import` as well:

```kdl
node import role=source-import root=#true parent=shelf {
    field location String arg=0
}
node shelf role=container {
    children import
    children book
}
```

In a document: `import PATH` with optional `as=NAME`. Every path is a
location:
`rel/path` resolves from the importing document's directory, `/path`
from its source root, and `$name/path` from the root of the named
source. A location never leaves the source it resolved against
(`KDLITH-LOC002`); a location naming no document is
`KDLITH-LOC001`; an unregistered `$name` is `KDLITH-LOC003`.

An import may carry `repeated=reject` (the default), `coalesce`
(equal context reuses the first invocation), or `instantiate`, where
the import node binds it: `field repeated "optional<String>"
property=repeated`; it binds `as` the same way, and either field may
have any name. The
imported document receives only the projected selection of the
caller's context; its context mutations never return to the caller.
Each `project` token names a declared slot, or a declared namespace —
projecting every slot in it, so the list never goes stale when the
schema grows a slot into the namespace; a token naming neither a slot
nor a namespace is `KDLITH-SCH006` (or `KDLITH-DLC008` inside the
meta-schema), never a silently empty projection.

An import carrying `as=NAME` preserves the namespace: the namespaced
document resolves its own declarations unqualified, while every other
document reaches them only through the namespace. A namespace must be
unique in its document, and a gated reference that cannot resolve is
`KDLITH-REF001` naming the namespace.

Pattern syntax (`*`, `**`, flat `{a,b}`) is admitted only where a
`locations { patterns star=#true doublestar=#true braces=#true }`
rule enables it, with `allow-empty=#true` for empty matches. No rule
admits environment-variable interpolation.

## Schema uses

`use PATH as=NAMESPACE version=VERSION` (a child of `schema`) refers to
another schema, written and versioned elsewhere, without contributing to
this one: the used schema compiles as its own definition, and none of its
declarations merge into this schema's. `PATH` is `$name/rel`, a document
in a named source, or a module path `HOST/OWNER/REPO/PATH` (for example
`github.com/example/probe/schema/probe.kdl`), resolved in order through a
source the host registers under the repository's name (or the name a
`kdlith.lock` entry gives it), a checkout under a `KDLITH_WORKSPACE_DIRS`
directory, and the store through `kdlith.lock`; kdlith never fetches.
The used schema's source is the repository's tree at the lock entry's
`path=`, else at the directory `PATH` names before its file
(`schema/probe.kdl` is rooted at `schema`), on all three layers; its `/`
imports resolve there. A `$name/rel` use of a source the host registers
is read under the lock entry's `path=` too, so that `--source
name=CHECKOUT` reads what the store would; where no such file is there,
`rel` is read from the root of the registered directory, which may be
the checkout or the directory at `path=` itself.
`version=` is the used schema's root version this schema was written
against (a difference is `KDLITH-USE002`); `as=` is a free alias, a
kebab name unique among the schema's uses. Both are required. A path
that leaves its tree, by `..` or through a link, is `KDLITH-LOC002` on
both spellings, as any location leaving its source is.

```kdl
schema "host" version="0" {
    use "github.com/example/probe/schema/probe.kdl" as="probe" version="0"
    types {
        object Window { field viewport probe.Viewport }
    }
}
```

A used schema's types are reachable only qualified, `NAMESPACE.TypeName`,
wherever a bare type name may stand in a field, a variant or a case; a
node's own `type=` names a type of this schema. A qualified type takes no
type arguments. A bare name this schema does not declare but a used one does
is `KDLITH-USE003`, an unknown namespace or a name the used schema does
not declare `KDLITH-SCH001`. Typed reuse carries value types only: a
foreign type a foreign node binds (directly or through its fields), a
generic one, one whose texts hold the used schema's references, or `ref<>`
to one is `KDLITH-USE006`. A value of a foreign
type is decoded by the used schema's own rules, so an unknown enum
member is `KDLITH-BND008` with the type shown `probe.Viewport`. A case
may select one: the node is then held to its fields, constraints and
fallbacks and withholds its secrets, while its item keeps the type name
of the node's own `type=`.

A use a type names resolves whenever the schema loads; one no type names
resolves only under `kdlith vet schema`, which resolves every use,
transitively, and prints one `use` line for each. Schemas that use each
other, or a use chain deeper than 32, are `KDLITH-USE004`. A used schema's
own uses resolve against the same sources and the root's `kdlith.lock`; a
lock inside a used tree is ignored. Foreign documents are shown as
`$NAME/rel`. A meta-schema uses no other schema, and a generated crate
reuses a used schema's type only through the used schema's own
generated crate, which `gen schema --extern NAMESPACE=CRATE` names
(`KDLITH-GEN012` without it).

## Profiles

`profile NAME { roots { allow TYPE ... } }` names a selection of
roots and nodes, and a node declaration may carry `profile=NAME` so
one node name binds differently per profile. A profile may carry
`extends=NAME` (inheriting roots and match rules child over parent),
`default=#true` (one per schema, `KDLITH-SCH013`), and `match` rules:
`path-suffix`, `path-prefix`, and `file-name` compare the entry
document's root-relative source path. Selection is resolved once per
entry document, before any node binds, in one total order: an
explicitly named profile; else a listed profile set's matching or
default member; else the first matching declared rule; else the
schema's default; else `KDLITH-SCH011`. Selection reads invocation
context only, never document content.

## Annotations

`annotation NAME TYPE [required]` at the schema root declares
metadata vocabulary; node declarations carry facts as
`annotation NAME VALUE` children. The compiler checks that every
fact's name is declared, values decode as the declared type, and
every node carries each required annotation. Annotated nodes bind
exactly as unannotated ones; a generated schema crate exposes one
public constant per fact.

## Identity and references

A declaration may carry an `identity { domain NAME compose
qualified-name FIELD FIELD }` block composing its qualified symbol
from bound fields, and `reference NAME target=TYPE codec=…
qualification=explicit|explicit-or-context|imported-or-context|explicit-or-sibling
qualify-from=SLOT` declares how reference values spell and resolve.

```kdl
types {
    object Book {
        field id String
        field cites "optional<BookRef>"
    }
    codec BookName output=String {
        match "(?<id>[a-z0-9-]+)"
        capture id String
    }
}
reference BookRef target=Book codec=BookName lookup=books qualification=explicit
node book role=declaration type=Book {
    field id arg=0
    field cites property=cites
    identity {
        domain books
        compose qualified-name id
    }
}
```

The codec reads the spelling, a plain name included, and is a `codec`
type; a `string` type is none. `lookup=` is the identity domain the
name is looked up in, the target type's name when it is absent.
One no node of the target type registers in resolves nothing, and is
`KDLITH-DLC005` where no open-world arm links them; the message names the domains there are. A declaration without an identity block
registers in the domain of its type. A node with `cases` registers as the
type the matching case, or `otherwise`, selects, which need not be its own:
a reference to such a node names each type they select, the first as
`target=` and the others in `also-target=`.

A reference resolves only to a declaration of its `target=` type: a name
its lookup domain holds only as a declaration of another type is
`KDLITH-REF001`, and the message names that type. A reference type whose
lookup domain mixes declaration types opts in with `also-target="TYPE
..."`, a whitespace-separated list of further types it also resolves to
(`reference ActionRef target=Action also-target=File codec=…
lookup=actions`); the target remains the type whose identity composes the
reference's qualifiers, and a name held only as a type in neither list is
still `KDLITH-REF001` naming the types found.

A node with no role, whose value stays within the item that holds it, may
carry an identity too: a section within a section, a source within a
brief. It registers at its own site, and a reference to it resolves to
the item that holds it. `role=record` means validated data with no
identity, so an `identity` block there, or under any other role but
`declaration`, is `KDLITH-DLC005`.

`domain NAME scope=document` keeps a domain's names within the document
that declares them: two documents of one reading may both declare
`intro`, and each reference looks in its own document only. Without it a
name is unique in the whole reading (`scope=reading`).

A name that is unique within its parent composes the parent's name before its
own, taken with `from { parent FIELD }`:

```kdl
node section type=Section parent=meeting {
    field name arg=0
    field meeting {
        from {
            parent id
        }
    }
    identity {
        domain sections
        compose qualified-name meeting name
    }
}
```

Two meetings may then each have a section `opening`, in one document or in
two, and a meeting that has two of them is `KDLITH-REF002`, also when the
second is in another document that writes the same meeting. No reference type
needs to look the domain up for that. The parent needs a name of its own; for
one that has none and is alone in its document, `scope=document` says the same.

`referenced` in an identity block says that some reference resolves to
every declaration of the domain; one that none resolves to is
`KDLITH-REF007`, a warning under `referenced severity=warning`. It is
checked where links are, under complete scope, and only in a reading
without errors: a node that is refused may hold the reference. What a
declaration says of itself, in its own line or in its children, is no
reference to it.

`unless=FIELD` joins the rule with a second fact: a declaration that holds
something in the field needs no reference. `referenced severity=warning
unless=port` tells of a service that nothing depends on and that has no
port. An empty list or map is nothing, `#null` is something. A field that
is required or has a written fallback, and is no list or map, always holds
something and is `KDLITH-DLC005`, since the rule would never apply.

```kdl
node source type=Source parent=brief {
    field id arg=0
    identity {
        domain sources scope=document
        compose qualified-name id
        referenced severity=warning
    }
}
```

`acyclic` in a reference type says that its references lead no declaration
back to itself: a job that waits for a job that waits for it is
`KDLITH-REF008`, a warning under `acyclic severity=warning`.

```kdl
reference JobRef target=Job codec=JobName lookup=jobs qualification=explicit {
    acyclic
}
```

```text
error[KDLITH-REF008]: reference cycle through jobs build: build -> test -> build
  --> jobs.kdl:1:11
  note: test names build here (jobs.kdl:2:10)
  help: Remove or change one of the references
```

A reference leads from the innermost declaration of the type's targets it
is written in, by whatever field, list or text, so a step inside a job
leads from the job. Declarations that all lead to one another are reported
once, by a shortest way round through the one written first; what leads
into them is not. Where several ways round share a declaration, the next is
told when the first is gone. Each reference type is judged alone: a way
round that needs references of two types is not seen, so give such fields
one type. The rule is checked where links are, under complete scope, over
all documents of the reading, and in a reading with errors too, for the
references that resolved. The references a contribution holds are not
followed.

A secret field withholds all it holds: the nodes within it give no
identity a reference can reach, and no reference in it is linked, so one
that names nothing is not reported. A secret field typed as a reference
is `KDLITH-DLC005` for that; one in a text, or deeper within the
field's value, is not refused.
An identity is printed, so composing it of a secret field is
`KDLITH-DLC005`.

Every identity block of one domain gives it the same scope, and those of
one type the same `referenced`, with its severity and `unless`: footnotes
and sources may share a domain where only a footnote must be referenced. A domain with `referenced` is
one some reference type looks up; a schema that breaks this is
`KDLITH-DLC005`.

A text may hold references. `references REFTYPE match="…"` in a `string`
type makes every match of the pattern in a value a reference of that
type, spelled by the pattern's first group, or by the whole match when it
has none. A match the first group took no part in is no reference, which
is how a pattern passes over code spans and escapes:
``match=#"\\.|`[^`]*`|\[\^([^\]]*)\]"#``.

```kdl
string Prose {
    references SourceRef match=#"\[\^([^\]]*)\]"#
}
reference SourceRef target=Source codec=SourceName lookup=sources qualification=explicit
```

The value stays the text. Each reference is linked like a field's, and
reported at the place in the text its spelling stands, escapes and
several lines included. A text is read wherever a field ends up holding
it: written, from a fallback or a context slot (reported at the node),
as a map's key, through a codec, or typed so only by the case a node
selects. A `role=context-control` node gives no item of its own, so its
own fields' references, in a text or not, are not linked: what it sets
is read where a field takes it from the context. An object of a type a
node with `cases` may bind as is read as its slot types it, save a field
that another of the types that node may bind as types otherwise or keeps
secret; a slot typed by a declared union names the type, and loses none.
An unqualified reference takes its qualifier from the slot its reference
type or field names, as it stood where the text was written. A `value`
or `value-from-path` payload is not read. A spelling the reference
type's codec does not read is `KDLITH-BND003`; an empty one is no
reference. The reference type declares a codec, the pattern matches no
empty text, and a union with such a text among its members has no codec
and no `layout prose` text beside another member: the value would not
tell which member read it (`KDLITH-DLC005`).

The optional `qualify-from` names the context slot an unqualified
reference of that type takes its qualifier from; absent is the
`namespace` slot, and the named slot must be declared and hold only
strings. A field binding may carry its own `qualify-from=`, which
overrides the reference type's choice for that field. The identity block
pins the declaration's domain whatever a `cases` block selects: an
identity-bearing declaration registers under the block's domain even
when case dispatch retypes it, while a declaration without one
registers under the type the case selected. Data fields typed
with a declared reference type bind structured references that
linking resolves — see the `data` package's linking reference.

Under `qualification=explicit-or-sibling` the reference declaration
instead carries `qualifier <identity-field> from-field=<record-field>`
children: a bare or partly spelled reference takes its leading
identity segments, in the children's declaration order, from the
resolved identities of the references the holding record's named
fields hold. The ordered qualifiers must exactly cover the target's
leading identity fields — each names the next leading field, and
nothing is inferred beyond them — so a record naming a work in one
field may spell its parts as bare per-work slugs while the same slug
lives in several works. An explicit spelling, where the codec admits
one, must agree with what the siblings supply: a pinned segment that
disagrees is `KDLITH-REF006`, never a silent override. An unset
sibling field contributes nothing (the name stays bare), a sibling
that itself fails to resolve reports its own diagnostic beside the
dependent's, and `KDLITH-REF001`/`KDLITH-REF002` behave on the
qualified name exactly as before. Every declaration-time misuse — no
`from-field` qualifier, one under another qualification, a qualifier
naming a non-leading or unknown identity field, a `from-field` the
holding type does not declare as a reference field, or fields of one
type or node that qualify from each other, directly or through further
fields — fails schema compile with `KDLITH-DLC005`.
