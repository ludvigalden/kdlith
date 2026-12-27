# One code per rejected construct

A definition document is a data document of the meta-schema. A
construct the meta-schema's declarations reject therefore gets one diagnostic code
on every reading path: when a processor binds it (the item stream
`inspect` shows) and when the engine compiles it (`vet`, and
`inspect` after its item stream).

| Rejected construct                                                                                  | Code            |
| --------------------------------------------------------------------------------------------------- | --------------- |
| A node no binding accepts in its position, including a missing or extra root                        | `KDLITH-BND001` |
| A child that occurs more or fewer times than its rule allows, including the first-node rule         | `KDLITH-BND002` |
| A value that does not decode as its declared type                                                   | `KDLITH-BND003` |
| A required field or argument that is absent                                                         | `KDLITH-BND004` |
| An argument, property, or type annotation that no binding consumes, or an empty children block on a node that admits no child | `KDLITH-BND005` |
| A repeated key of a keyed collection                                                                | `KDLITH-BND006` |
| A value that names no member of its enum                                                            | `KDLITH-BND008` |
| A value-resolution decline at an absent computed-default field                                      | `KDLITH-BND009` |
| A map key its key type decodes to a value no map key holds                                          | `KDLITH-BND010` |
| A node breaking a `requires` or `all-or-none` constraint of a type it binds as                      | `KDLITH-BND011` |
| A number outside the range of a `bound`, or a list outside its `length`                                                | `KDLITH-BND012` |
| A text a `text-length`, `matches` or `excludes` constraint does not take                            | `KDLITH-BND017` |
| A value a list holds twice against a `distinct` constraint                                          | `KDLITH-BND018` |
| A node breaking an `at-most-one`, `exactly-one-field` or `at-least-one-field` list                                     | `KDLITH-BND013` |
| A node holding a field the object type its case selects does not declare                            | `KDLITH-BND014` |
| A type expression that breaks the type-expression grammar                                           | `KDLITH-DLC007` |
| Two fields bound to the same argument, property, or rest arguments                                  | `KDLITH-SCH003` |
| An import that projects a slot the meta-schema does not declare, or any undeclared reference        | `KDLITH-SCH006` |
| An expansion or generic-instantiation cycle                                                         | `KDLITH-SCH009` |
| Variant prefixes of one union where one is a prefix of another                                      | `KDLITH-SCH010` |
| A schema that declares profiles while its invocation selects none, or names or lists an unknown one | `KDLITH-SCH011` |
| A profile whose `extends` chain returns to a profile already on it                                  | `KDLITH-SCH012` |
| A second profile of one schema marked `default`                                                     | `KDLITH-SCH013` |
| A node group declared with zero members                                                             | `KDLITH-SCH015` |
| A `when` condition gating on a property that is not a scalar or an enum                             | `KDLITH-SCH016` |
| Two `when` branches of one children rule not provably disjoint                                      | `KDLITH-SCH017` |
| A `when-all` or `when-any` combinator with no member conditions                                     | `KDLITH-SCH018` |
| A children rule carrying `when` branches without bounds of its own                                  | `KDLITH-SCH019` |
| A schema named `schema` that is not the bundled meta-schema and declares no `schema` node           | `KDLITH-SCH024` |

Distinctness rules: a bad type expression (`KDLITH-DLC007`) and an
unknown enum value (`KDLITH-BND008`) are distinct from a plain
value-type mismatch (`KDLITH-BND003`). A codec string failing its
match, a capture failing its declared type, and a value-bound union
matching no variant prefix are decode failures (`KDLITH-BND003`); a
node matching no case with no `otherwise` is unbound
(`KDLITH-BND001`). Every definition root states `version`; a root
without one is `KDLITH-BND004` on both reading paths. The remaining
definition codes (`SCH001`, `SCH002`, `SCH004`, `SCH005`, `SCH007`,
`SCH008`, `DLC005`, `DLC006`) come from linking, plan building, and
extension checks only the compiler runs.

## Rendering detail

`KDLITH-BND004` renders from one template, `<node> is missing
required <field>`, with child and compact spellings named in the
message (`expected child title VALUE`, `expected property title=VALUE
or child title VALUE`); a valueless child supplying nothing yields
both records, the child's first. An unbound node (`BND001`) carries a
note when it looks like a child written without braces: its
immediately preceding sibling was bound, that sibling's binding
admits the name as a child, and the node starts at a strictly greater
column; KDL indentation is not structure. Unknown nodes
(`BND001`), unbound properties (`BND005`), and unknown enum values
(`BND008`) carry a `did you mean` note for candidates within an edit
distance of 2 that is shorter than the name (Unicode scalars; distance, then name — deterministic),
as does an unbound property (`BND005`) that begins with the name of the
one property the node takes that does, or begins it, in at least three
letters. When the node ends, each unknown name stands for the nearest of
those near ones that is still missing (`Binder::settle_misspelt`): a
property for a property, a child for a child, counted toward its
`min-occurs`, that of a `when` branch and a group it is a member of. What it stands for is not reported missing beside it. What a
compile compares is bounded, 100,000 names in one definition
(`Diagnostics::nearest`), as thousands of undeclared names would each be
compared with thousands of declared ones. What follows a secret written
without quotes may be the rest of it, however it reads, and one rule decides
that, not the form it has. `Binder::taint` asks of each entry whether it is
or may be part of a withheld value without quotes: one a withheld field is
read from, one named like such a field here or elsewhere in the schema, or an
unbound one in a node that still lacks a withheld value. What nothing reads
counts as one: a node passed over, under a demand too, a node or an entry
commented out (`passes_over_withheld`), and a raw text that is or may hold a
secret. From there on the rest of the line
(`withheld_to`) and of the node (`BindFrame::tainted`) are masked
(`Binder::masked`), what the node reports when it ends included
(`BindFrame::mixed`), and every message quotes through `is_untold`,
`unquotable` or `quoted`, which ask it. The binder also keeps the place and
the words of every masked name and value in one set, `Untold`, which the
reading's documents carry (`SourceDocument::untold`), so it is whole where a
document ends in an error too. Every record no binder makes (of an import, an
asset, a reference, a contribution, a raw text under a used schema) passes
through `diag::screened`, which withholds each word of its message that is
one of those, or shares four letters or more with one, and leaves out a note
that has one; a name of the schema and the words the messages are written
with (`diag::PHRASES`) are told, and a record whose own place may not be
told, such as the path of an import, says what its template says and no value. A new kind of record must pass there. A
record restored from a snapshot knows nothing of what stands before it, so
one that reports anything under a schema with secrets is a miss, and its
documents are read whole. A context slot holds
the mark with its value (`SlotValue::is_untold`). Two names are told all the same: one the schema
has, and one near a name taken there. Before a secret argument is read, the
rest of the node is parsed ahead once (`arguments_ahead`), and the names
before it are shown only where the next argument, which is the secret, is in
quotes and the node has no place for one more (`Binder::settled`). A text a
codec reads a secret from counts as one (`Binder::spells_withheld`). And an unbound property whose name the node admits as a child first
carries a note saying to write it as that child. Every record-rendered
diagnostic ends with a `help:` line carrying its code's registered
correction; argument faults (`CLI001`–`CLI004`) precede any record
and carry none. Text on stderr is the only text presentation; the
machine-readable form is the JSON `diagnostic` item.

## Show, then fail

`inspect schema` streams every item the reader
yields, then hands the same documents to the compiler exactly as `vet`
does, under complete checking, rendering the reader's diagnostics
followed by the compiler's; any error exits nonzero after the items
are shown, warnings alone exit 0. When the reader itself reports an
error the compile stage does not run — it would stop on the same
errors. A node-level check such as an overlapping binding sits at the
same span on both paths; the reader-path binder check fires first.

## Registry history

`KDLITH-SCH011` joined with the profile model; `KDLITH-DLC003` was
retired with the deferral marker. The location area (`LOC001`–
`LOC005`) retired `IMP001`, `IMP004`–`IMP008` (spent numbers in the
registry); `IMP002` (cycle) and `IMP003` (repeat) keep import-graph
semantics. `LOC008` joins with the `asset` type kind; `LOC006`, `LOC007`,
`LOC009` (warning), and `LOC010` (note) join with sources manifests,
the store, and overrides; `LOC012` joins with in-memory documents
anchored in a source. `KDLITH-CTX006` subsumed the retired `CTX003`; the slot
malformed constructs stay `DLC005` (a layer name the slot does not
list is `SCH006`, or `DLC008` in the meta-schema). `BND009`
joins with the value-resolution hook; `BND010` with reference-keyed
maps (its link failure names the map field); `BND011`–`BND014` with
constraints, bounds, exclusivity, and case shapes, and `BND017` with
constraints on text and `BND018` with `distinct`; `SCH016`–`SCH019`
with conditional bounds (minted once per offending rule at compile).
`REF006` joins with the sibling-field reference qualifier (one
diagnostic per disagreeing qualifier window); its declaration-time
misuses reuse `DLC005`.
`REF007` joins with `referenced` in an identity block: a declaration no
reference from outside it resolves to, which `unless=FIELD` excuses where it
holds something in the field. A reading that reported an error reports none, as
the reference may stand in a node it refused.
`REF008` joins with `acyclic` in a reference type: declarations its resolved
references lead round, one diagnostic for all that reach one another. A
reading with errors reports it too: a reference missing hides a cycle and
never makes one.
Three warnings tell of a document or schema that is accepted and likely
means something else, each a code of its own as nothing is refused:
`SYN004` a comment that cuts a word, `BND016` a secret written as the text
a withheld one is shown as, and `SCH025` a field a type requires that some
cases binding the type do not bind.

A code's severity is what its breach reports unless the schema says
otherwise: `severity=warning` on an object constraint (`BND011` to
`BND013`, `BND017`, `BND018`), on `exactly-one` and `at-least-one` (`BND002`), and on
`referenced` (`REF007`) and `acyclic` (`REF008`) reports the same code as a warning. The code
names the rule broken, which is the same rule either way; a second code
per rule would say nothing the severity does not. Whatever no schema
sets keeps the severity the registry gives it.

The shipped resolver adds `DLC010` (a resolver refusal), leaving
`DLC006` the not-installed and no-policy cases.
The `FMT` area joins with `kdlith fmt`: `FMT001` an unformatted
document under `--check`, `FMT002` a layout the formatter's own
read-back check refused (a formatter defect, reported instead of
written), `FMT003` a failed replacement. The `layout` rules mint no
code of their own: an unknown order or text layout is `BND008` and a
second rule `BND002`, where the meta-schema binds them.
The `USE` area joins with schema uses: `USE001`–`USE004` and `USE006`
(errors) and `USE005` (the `--check-use` drift warning, a code of its
own because its severity is not the schema author's to set); the `use` node's malformed
forms reuse `BND003`/`BND004`, an unknown namespace or foreign name
`SCH001`, a use path leaving its tree `LOC002` (on both spellings: one
code for one rejected construct), and the lock's refusals
`LOC005`–`LOC007`. `GEN010`–`GEN015` join
them for the codegen side: an extern crate recording another definition
than the used schema resolves to, or another definition for one of that
schema's own typed uses (`GEN010`), an extern crate found nowhere
(`GEN011`), a typed use no `--extern` names (`GEN012`), a reused type
among an inline union's members (`GEN013`), a reused type whose own
name another type of the crate has (`GEN014`), and extern crates that
disagree (`GEN015`: one crate located two ways, which the CLI refuses
first as `CLI001`, or an `--extern` for a used schema's own use naming
a crate the used schema's crate does not depend on). Unlike `GEN004`
and `GEN005`, which keep the one-line codegen refusal, `GEN013`–`GEN015`
print as rejected-definition records, like the other extern refusals.
`EXP004` joins with `export schema`: a generic declaration named as the
type to project, which has no JSON Schema until an instantiation fixes
its parameters. An unknown `--type` reuses `SCH001`, whose trigger now covers it (its printed correction is unchanged).
The `WIR` area joins with `kdlith-wire/1` (`47_wire_contract.md`):
`WIR001` bytes that are not whole batches (a wrong magic or version, a
length past the end, an item that does not decode) and `WIR002` a
batch written under another definition's digest, refused before any of
its items. `--include` without `--format wire` reuses `CLI001`.
The `RAW` area joins with raw subtrees:
`RAW001` (a raw-bound declaration that also binds or constrains its
children), `RAW002` (a raw binding naming no use), `RAW003` (a used
schema `vet data` cannot have) and `RAW004` (the same under
`--allow-unvalidated-raw`, a note and so a code of its own). The type of
a raw field and `raw-kdl` used anywhere else reuse `SCH020`, a profile
the used schema lacks `SCH006`; a subtree that does not conform reports
the used schema's own codes at host positions.
