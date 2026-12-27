# Linking

`vet data`, `inspect data`, and `export` take `--scope local|complete`
(default `complete`). Under complete scope the reading is linked
after it streams: every reference held by a field typed with a
declared reference type — including each key of a map whose key type
is one, and each reference a text of a `references` type holds — is
looked up among the reading's declarations under that
reference type's qualification policy. An unqualified reference's
missing qualifier is filled at bind time from the context slot its
field chose: the field binding's `qualify-from=`, else its reference
type's, else the `namespace` slot. A reference whose type declares
`qualification=explicit-or-sibling` instead takes its leading identity
segments, in the declaration order of its `qualifier … from-field=`
children, from the resolved identities of the references the holding
record's named fields hold; the contribution exactly covers the
target's leading identity fields, an unset sibling contributes
nothing, and a sibling that itself fails to resolve reports its own
diagnostic beside the dependent's.

## Link codes

| Code            | Failure                                                                                                                    |
| --------------- | -------------------------------------------------------------------------------------------------------------------------- |
| `KDLITH-REF001` | no declaration matches; the message names the holding `node.field` site, and the alias namespace when gating hid the match |
| `KDLITH-REF002` | two declarations compose one identity in one domain and namespace                                                          |
| `KDLITH-REF003` | the policy derives more than one candidate (ambiguous)                                                                     |
| `KDLITH-REF004` | the one candidate fails a required qualifier                                                                               |
| `KDLITH-REF005` | a pending payload does not fit the declaration its reference resolved to                                                   |
| `KDLITH-REF006` | a spelling pins an identity segment a resolved sibling qualifier supplies otherwise (one per disagreeing window)           |
| `KDLITH-REF007` | nothing outside a declaration references it, where its identity block says `referenced`; a warning under `severity=warning` |
| `KDLITH-REF008` | references of a type that says `acyclic` lead a declaration back to itself, told by one shortest way round; a warning under `severity=warning` |

Aliased imports gate visibility: a document imported `as=NAME`
resolves its own declarations unqualified, while every other document
reaches them only under the alias. The duplicate rule is scoped the same
way: two declarations collide only when their domain, namespace, and
composed identity all agree, so a declaration repeated across two
documents of one reading is a duplicate while the same declarations
loaded under two different aliases are not. A domain of
`scope=document` is narrower still: its names are unique, and looked up,
within one document.

A nested node's identity links to the item that holds it: the link's
declaration is that item, its site the nested node's own.

## Scope behavior

The scope gates the exit only — every view renders first. Linking
runs after the whole reading has streamed, so every item, and on
`inspect data` every view, prints before the link diagnostics decide
the exit on standard error. Under local scope the `references` view
still links and prints the same report, but link diagnostics do not
decide the exit.

`export` links whatever the scope: under complete scope a link
error fails the run (atomic delivery publishes nothing;
provisional delivery keeps what it wrote with an `KDLITH-EXP002`
warning), and under local scope every selected item exports with its
references as written.

## JSON diagnostics

`vet data --diagnostics json` writes each link diagnostic to
standard output as a `diagnostic` item, after every other item and in
the order standard error lists them, so a host reads the verdict from
the stream without parsing text. Binding diagnostics already stream
in place.
