# Rendering

## Standard error

Text on standard error is the diagnostic presentation the CLI
offers. A diagnostic rendered from a record is one
`error[CODE]: message` line, the location (`--> path:line:column`),
optional indented `note:` lines carrying labels, and a `help:` line
carrying the code's registered correction:

```text
error[KDLITH-BND001]: unknown node crad under deck
 --> input.kdl:2:5
 note: did you mean card? (input.kdl:2:5)
 help: Remove the node or use one the schema binds here
```

Notes name the nearest admitted names when one lies within an edit
distance of 2 and shorter than the name (deterministic: distance,
then name; for unresolved references, up to 100,000 declared names are
compared in one reading), point at a child
meant to nest under its sibling, or name the property/child spelling
a required field accepts. Where nothing is near, an unknown node's note
names the nodes it goes inside, else the nodes admitted there
when they are at most 12; a rejected string's note gives the format,
pattern or length it breaks, naming the type where the pattern is too
long to show, with the field's description where the schema has one, and a
broken order's the whole sequence. A value of another kind is told how
the kind asked for is written (`443` without quotes, `#true`), a text a
codec matches which of its parts is of another type, and a property that
spells out or shortens the name of one the node takes that name
(`argument` for `arg`). A name that is near a required one stands for it,
a property for a property and a child for a child, one for each that is
missing: what it left out is no second error. Where a property is near
that one name alone, the note says that the node requires it.

A block nobody closes, a node whose block was never opened and a brace too
many are reported where the indentation stops matching, with a note at the
brace the parser stopped at, or at the one left open. Where the indentation
does not settle it, the error stands at the brace and the note at the line
that differs. The nodes after that get no errors of their own, as they were
read in the wrong place.

A secret written without quotes may go on in what follows it, so no message
tells a name or a value from there to the end of the line, nor in the rest
of the node: a name is `(name withheld)`, with the names taken there where
they are few, and a value is `a withheld sensitive value`, in quotes or not,
in a public field, a reference and an import too. An error about another
place that would repeat such a word, such as a missing file of that name,
withholds it as well. The same holds after an
unbound value that may be the secret the node lacks, and after a secret
commented out with `/-`. Two things are still
told: a name the schema has, and one near a name that is taken there, unless
it is of three letters or fewer; then only the name it is near is. A secret
written whole in quotes ends itself: the properties after it are named, and
a node after `;` is not. Before the secret argument the names are shown where
that argument is in quotes and the node has no room for another. A secret
that is refused is never shown, nor which of its rules it breaks. An item
holds its public fields as they are bound, wherever they stand: only
messages withhold them.

Argument faults (`KDLITH-CLI001` through
`CLI004`) print before any record exists and carry no help line.

A run with many diagnostics shows the first 100 errors and the first 100
warnings and notes, and counts the rest by code on its last line:

```
kdlith: 4312 more diagnostics are not shown: 4300 KDLITH-BND005, 12 KDLITH-REF001 (--max-diagnostics all shows them)
```

`--max-diagnostics N` shows more or fewer; what is shown whatever it says
is in the `cli` package's `reference/host_inputs.md`. The JSON forms below
are never cut.

Every node is checked in one run, but some checks wait until an error is
gone, and a line at the end of `vet data` counts them:

```
kdlith: not checked yet: the constraints of 3 refused nodes and the references of 2; what 1 node passed over holds
```

- A refused node: what the type its case selects asks of it (the case), its
  type's constraints, its references, and the raw text another schema reads.
- A node that is not known, or not taken where it stands, is passed over with
  what it holds.
- The document a refused import names is not read, nor is anything after an
  error in the syntax. A property given twice (`KDLITH-SYN003`) ends no
  reading.
- Which declarations nothing refers to (`referenced`) is judged of a reading
  without an error.

One thing is not counted: a refused declaration may turn out to share its
name with another (`KDLITH-REF002`).

A definition is checked in stages, each judging what the one before found no
error in. `vet schema` ends with such a line too, unless the errors are of
the last stage or the file is no definition.

## JSON form

The machine-readable form is the data path's JSON item stream on
standard output, whose `diagnostic` items carry the whole record:
code, severity, source path, span, line and column, labels with
their positions, related records, the correction, and, when the code
documents them, `facts`: named values a consumer reads without parsing
the message (`KDLITH-LOC009` carries `source`, `layer`, `declared`,
`directory`, and `shadowed`; `KDLITH-LOC010` carries `source`, `kind`,
and `digest`). `vet data --diagnostics json` also writes link
diagnostics there after every other item.

## Exit strata

Warnings and notes alone exit 0; under `--warnings-as-errors` a
warning exits 1, a note never does. Errors exit 1. Argument faults exit 2. Views
keep show-then-fail: everything printable is written first.
