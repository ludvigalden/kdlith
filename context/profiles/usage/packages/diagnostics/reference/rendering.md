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

A secret written without quotes may go on in what follows it on the line, so
an unbound property there is reported as `(name withheld)`, with the names
the node takes where they are few. One that is near a name the node takes is
shown, unless it is of three letters or fewer: then only the name it is near
is. An argument in quotes later in the node, not one behind `/-`, is taken
as the secret, and the names before it are shown. A secret that is refused is
never shown, nor which of its rules it breaks.

Argument faults (`KDLITH-CLI001` through
`CLI004`) print before any record exists and carry no help line.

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
