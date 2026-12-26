# Code areas

Diagnostic codes carry a four-letter area. The registry holds the
full census; these are the areas a consumer most often meets.

## BND — binding

`KDLITH-BND001` an unbound node in its position; `BND002` an
occurrence count outside its rule; `BND003` a value that does not
decode as its type; `BND004` a missing required field or argument;
`BND005` an argument, property, or annotation no binding consumes, or
an empty children block on a node that admits no child;
`BND006` a repeated key; `BND008` an unknown enum value; `BND009` a
declined value resolution; `BND010` a map key of unusable type;
`BND011`–`BND014` broken object constraints, numeric bounds, field
exclusivity, and case-selected shapes; `BND015` a path-typed payload with
no field to type it; `BND016` (warning) a secret written as `[redacted]`,
the text a withheld value is shown as; `BND017` a text a `text-length`,
`matches` or `excludes` constraint judges; `BND018` a value a list
holds twice against a `distinct` constraint.

## SCH and DLC — schema and meta-schema compile

`SCH001` an unknown type; `SCH003` overlapping bindings; `SCH004` a
duplicate root declaration; `SCH006` an undeclared reference;
`SCH009` an expansion or generic cycle; `SCH010` conflicting union
prefixes; `SCH011` profile selection failure; `SCH012`–`SCH013`
profile inheritance faults; `SCH015`–`SCH019` group and `when`-branch
faults; `SCH020` an invalid field child binding; `SCH021` an invalid
open-world arm; `SCH022` a `qualify-from` naming no declared string
slot; `SCH023` a case-level binding naming what its node binds in
common; `SCH024` a schema taking the name `schema`, reserved for the
meta-schema; `SCH025` (warning) a field the node's type requires, or gives
a fallback, that only some of the cases binding that type bind. `DLC005` names a malformed construct, `DLC006` an uninstalled
extension, `DLC007` a broken type expression, `DLC008` a meta-schema
linking fault, `DLC010` a resolver refusal.

## USE — schema uses

`USE001` a module-path `use` no layer resolves (the message lists what
each layer tried); `USE002` a used schema whose root version differs
from the use's `version=`; `USE003` a bare type name only a used schema
declares (name it `NAMESPACE.TypeName`); `USE004` schemas that use each
other, or a use chain deeper than 32; `USE005` (warning, `vet schema
--check-use`) a used tree that digests other than its `kdlith.lock`
pin; `USE006` a foreign type typed reuse cannot carry: one a foreign
node binds, one whose texts hold the foreign schema's references, a
generic one, or a `ref<>` to one.

## RAW — raw subtrees

`RAW001` a declaration that keeps its children as raw text but also
binds or constrains them; `RAW002` a raw binding naming a namespace no
use declares; `RAW003` a raw subtree `vet data` cannot validate because
its used schema does not resolve (the resolution's message, its codes
related); `RAW004` (note) the same under `--allow-unvalidated-raw`. A
subtree that does not conform reports the used schema's own codes at
host positions.

## LOC and IMP — locations and imports

`LOC001` a location naming no document; `LOC002` a location leaving
its source; `LOC003` an unregistered `$name`; `LOC004` inadmissible
location syntax; `LOC005` an invalid root, source, manifest, or
override; `LOC006` an origin the store does not hold; `LOC007` a tree
that does not match its pin; `LOC008` an asset of the wrong kind or
extension; `LOC009` an overridden source (warning); `LOC010` an
unpinned origin source (note); `LOC012` an in-memory document anchored at
a directory its source does not hold. `IMP002` an
import cycle; `IMP003` a repeat; `IMP006`–`IMP008` data-import
confinement and alias faults.

## REF — linking

`REF001` unresolved (naming the holding `node.field` site, and the
alias namespace when gating hid the match); `REF002` duplicate
identity; `REF003` ambiguous; `REF004`
unmet required qualifier; `REF005` a pending payload that does not
fit its declaration; `REF007` a declaration nothing references where its
identity block says `referenced`; `REF008` references of an `acyclic`
type that lead a declaration back to itself.

A schema may set `severity=warning` on an object constraint
(`BND011`-`BND013`, `BND017`, `BND018`), on a `children` rule, `exactly-one` and `at-least-one` (`BND002`) and
on `referenced` (`REF007`) and `acyclic` (`REF008`): the code stays, the run passes. A constraint,
such a rule or group and a string type's `pattern`, `format` and lengths may also carry the author's own
`message`, which stands in place of the code's usual text and correction.

## CTX, SRC, CAC, GEN, CLI, SYN, EXP, CHG, FMT, WIR — the rest

Context faults (`CTX004` snapshot mismatch, `CTX005` an effect on an
undeclared slot or namespace, `CTX006` a slot duplicate under
`reject`); source faults (`SRC001`–`SRC003`, including the
invocation bound); cache faults (`CAC002` an unusable owned entry);
generation faults (`GEN001` unowned overwrite, `GEN002` drift,
`GEN006` a workspace dependency missing, different, or local, `GEN007`
a source that cannot pin the kdlith crates, `GEN008` a default
sibling packaging that resolves to no kdlith crate beside the output,
`GEN009` the warning for a `.cargo/config.toml` an earlier kdlith
wrote, `GEN010` an extern crate whose manifest records another
definition than the used schema resolves to, `GEN011` an extern crate
found nowhere, `GEN012` a schema whose types reuse a used schema's with
no `--extern` naming its crate, `GEN013` a used schema's type among an
inline union's members, `GEN014` a reused type whose own name another
type of the crate also has, `GEN015` extern crates that disagree: one
crate located two ways, or an `--extern` for a used schema's own use
naming a crate the used schema's crate does not depend on);
argument faults (`CLI001`–`CLI004`, exit 2, before any document is
read); the core fault (`CLI005`, exit 1: the core library `core path`
finds beside the binary is missing, does not load, or speaks another
ABI version); syntax faults (`SYN…` from the KDL parser), and `SYN004` (warning) a
comment that begins right after a word written without quotes and so cuts
it: `url=https://example.org` is `https:`; export faults
(`EXP002` provisional delivery, `EXP004` a generic type named for a JSON Schema); changelog faults (`CHG001` a binary
built without changelog data); formatting faults (`FMT001` a document
`fmt --check` finds unformatted, `FMT002` a layout that would not read
back as its document, so nothing was written, `FMT003` a formatted
document that could not be written, `FMT004` an argument of `fmt auto`
that is neither a document nor `--schema=FILE`, exit 2); wire faults
(`WIR001` bytes `inspect wire` reads that are not whole
`kdlith-wire/1` batches, `WIR002` a batch written under another
schema's digest than the one `inspect wire` reads it under).
