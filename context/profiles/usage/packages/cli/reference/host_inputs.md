# Shared host inputs

Inputs that recur across the schema- and data-reading verbs.

## Schema and meta-schema

`--schema FILE` names the schema a data reading binds under. Without
it, the governing meta-schema reads the data. `--meta-schema FILE`
replaces the bundled meta-schema a schema is written in; its root
must be `schema schema`.

## Compiled-schema cache

`KDLITH_SCHEMA_CACHE=DIR` lets the verbs that read under a schema
(`vet`, `list`, `read`, `export`, `cache`, `fmt`) keep the definitions
they compile, the bundled meta-schema, a `--meta-schema` and the
`--schema`, in `DIR`, and read them from there on later runs. The
output is the same with and without it: an entry is used only while
every file its schema read still reads the same, and a damaged entry or
one another build of kdlith wrote is passed over and replaced. Unset or
empty, nothing is cached. `KDLITH_SCHEMA_CACHE_TRACE=1` adds one line
per load to standard error, `kdlith: schema cache: <load>: <outcome>`,
naming where the definition came from (`memory`, `disk`, `compiled`,
`stored`, `refused <why>`).

## Root and sources

`--root DIR` (also spelled `--match-root`) names the project root on
every verb that reads a schema or data: the current directory by
default. Unprefixed import paths resolve inside the root and never
leave it. `--source NAME=DIR` registers a named source tree so
`$name/path` imports resolve inside it: a duplicate, malformed, or
unresolvable one is rejected (`KDLITH-LOC005`) before any document is
read.

`--sources FILE` names a sources manifest, `--store DIR` the store its
origin sources are read from (kdlith never fetches), `--overrides FILE`
an overrides file, and `--override NAME=DIR` (repeatable) replaces a
declared source on the command line; each override is a
`KDLITH-LOC009` warning. `--warnings-as-errors` fails the run on any
warning; a note, such as an unpinned source's `KDLITH-LOC010`, never
fails it.

`--max-diagnostics N|all`, on the same verbs, says how many diagnostics
standard error shows: the first N errors and the first N warnings and
notes, counted apart so that warnings never hide an error. Without it N
is 100. A last line counts the rest by code. `0` leaves that line alone,
and `all` shows every one. Never counted and always shown are a file that
`fmt --check` or `gen --check` finds to differ (`KDLITH-FMT001`,
`KDLITH-GEN002`) and that a provisional export is to be discarded
(`KDLITH-EXP002`). A verb without the option (`fmt file`, `cache inspect`,
`cache clean`) shows everything. What goes to standard output is whole: the
item stream of `vet data`, which holds no diagnostic of linking, and what
`--diagnostics json` writes, which holds those too. The exit is decided by
every diagnostic, shown or not.

`--lock FILE` names a `kdlith.lock` (below); schema verbs otherwise read
the one beside the schema's root document. `KDLITH_WORKSPACE_DIRS` is a
colon-separated list of directories (empty entries skipped, relative
ones from the working directory) whose `REPO` checkouts a module-path
schema `use` resolves through, at the use's source path (the directory
its path names before the file, or the lock entry's `path=`), unpinned,
after the host's own `--source`s and before the store; the WASI build
never reads it.

## kdlith.lock

A `kdlith.lock` is a `kdlith-sources` document of origin sources only:
one `sources` node holding `source NAME { origin git=… rev=… path=…;
pinned "sha256:…" }` nodes, no `dir=` and no `override`
(`KDLITH-LOC005`). It pins the schemas a schema `use`s: a module-path
use `HOST/OWNER/REPO/PATH` takes the entry whose normalised `git` is
`HOST/OWNER/REPO` and whose `path` is the longest segment-wise prefix of
`PATH` (two equal matches are `KDLITH-USE001`), and its tree is read
from the store (`sha256/<hex>` when pinned, else `origin/<key>`). A
`--source` of the same name stands for the repository and is
checked against the pin at the entry's `path`, on the module-path and
the `$name/` spelling alike (`KDLITH-LOC007`). A lock found beside the schema serves only its uses,
never the data reading's imports; an explicit `--lock` joins every
reading and the `sources` verbs. A name both the lock and `--sources`
declare, or one declared twice in the lock, is `KDLITH-LOC005`. There is
one lock per root: a lock inside a used schema's tree is ignored.
`kdlith sources lock` writes the pins.

## Standard input

An entry `-` on the data verbs (`vet data`, `inspect data`, `read data`,
`list items`, `cache refresh`, `export`) is the document on standard
input, read once and bounded as a file is (`KDLITH-SRC003` past 16 MiB,
`KDLITH-SRC002` when it is not UTF-8). It is anchored at the project
root: `--stdin-name NAME` (default `-`, the spelling `fmt` shows it
under) is the path it is shown as, and the place a file of that name
has in the root, so its relative, `/`-rooted, and `$name/` imports
resolve as from that file, a cycle back to the file is `KDLITH-IMP002`,
and `NAME`'s directory must exist (`KDLITH-LOC012`). The digest derives
from the text. `--stdin-unanchored` leaves it belonging to no source:
only `$name/` imports resolve, and any other fails closed
(`KDLITH-LOC001`). A file that is itself named `-` is spelled `./-`.
A `--stdin-name` that ends in `/`, `/.` or `/..` names a directory and is
`KDLITH-CLI001`. `read data --state` restores the stdin document's record
under the key and lineage `cache refresh` with the same stdin and name
wrote.

Under WASI a relative path is read from the launcher's directory: the
launcher must set `PWD` to the directory it preopens (or to one below a
preopen of `/`). Without it relative host paths read from the declared
`--root` when that is absolute, which can differ from the native run, and
from wasi-libc's emulated `/` otherwise.

## Profiles and scope

`--profiles NAME[,NAME...]` names a profile set; `--profile NAME`
names one profile explicitly. `--scope local|complete` (default
`complete`) on `vet data` and `inspect data` gates whether link
diagnostics fail the run: every view renders first, and the scope
decides only the exit. On `read data` the same flag instead selects the
partition the lookup consults and also admits a scope name (see the
verbs reference).

## Limits, threads, and resolvers

`--max-invocations N` bounds one reading's entries plus import
instantiations (default 1024, `KDLITH-SRC003`). `--threads N` binds a
data reading on N threads in place of one: the documents an import
fans out to are bound ahead of their turn and their items given in
the same order, so the output never depends on the count (see the
data package's `reference/large_trees.md` for when it pays off).
`--resolve-from FILE`
registers the file-based value resolver on every data verb: a KDL
document of `value KEY VALUE` nodes supplying computed-default
values. Nothing else is ever read for values.

## Context handlers

`--handler NAME` (repeatable) installs a built-in context handler
that an effects group's `handler NAME` effect may name. The data verbs
take it, and so does `gen schema`, so that a generated crate admits
the handlers its schema names. The catalog holds three handlers, each
keyed by the names of the calling node's fields: `copy-fields` sets
the context slot each field names, from that field's value;
`remove-fields` unsets each slot the field names name; and
`clear-namespace` clears the context namespace each string field
names (a field that is not a string names no namespace). A field that
names no declared slot or namespace fails closed at the effect point
(`KDLITH-CTX005`), and a name outside the catalog is a usage error
(`KDLITH-CLI001`).

## Output policy

`export` takes an `--emit roots|TYPE` selection, `--format ndjson`,
and the sensitivity policy: a `secret` field is emitted only when the
policy explicitly says emit, and is redacted otherwise. `--lazy`
binds only the nodes the emitted type can come from (see the data
package's `reference/export.md`).
`vet data --diagnostics json` writes each diagnostic as a `diagnostic`
item on standard output after every other item, so a host reads the
verdict without parsing stderr text.
