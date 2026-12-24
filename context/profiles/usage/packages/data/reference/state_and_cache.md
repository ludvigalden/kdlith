# Cache and snapshot state

## cache refresh

`kdlith cache refresh --state DIR --schema S entries...` writes a
state directory holding two owned classes: cached bound results, and
one `<key>.kdlith-snapshot` per error-free entry document. The
snapshot key is the entry as spelled, its revision, and its profile
selection; the metadata line carries the schema fingerprint and the
lineage (the entry chain as spelled), both checked at restore. Past
eight entries the lineage tells the entries before its own by their
number and digest (`9 entries sha256:…`). The
snapshot indexes every record the entry's reading bound, each with
the context it bound under.

Both classes record the named sources the reading used. A cached
bound result is keyed under the source-set fingerprint as well as its
invocation identity, so one document read against two trees of one
source name keys two entries, and the refresh that follows a change
to a source removes the old one as stale. A snapshot's metadata line
lists each named source with the identity of the tree it read. A
reading that used no named source keys exactly as before.

An entry whose bytes would not change is not written again.

A reading that consulted the value resolver writes no snapshot, nor
does one that binds a record while a context slot holds a secret
field's value, so no secret reaches the store; `read data --state`
replays such a document. A document for which a secret was resolved
gets no cache entry either.

## read data --state

`read data --state DIR --schema S --entry E record.kdl` restores the
requested record from the store instead of replaying: the snapshot's
context is restored and only the record's span binds, at the node
index the scan recorded. The `--entry` document still binds as
replay does — its imports number the read document's invocation —
and the output equals replay's.

- **Miss** — no `--state`, an absent directory, a changed read
  document, a store indexing no such record (a declaration is not
  indexed), or a snapshot recording
  a named source whose tree now has another identity (its content
  changed, or an override now replaces it): the reading replays.
  So it does where a restored record has an error or a warning and the
  schema has secret fields: only the whole document tells whether the
  record stands in what may be the rest of a secret. And it does where
  the record's own text does not tell all: a field is read from the node
  it is written in (`from { parent … }`) or from its place among its
  siblings (`from { ordinal }`), or a case of the node around it admits
  it. An `--entry` document that has a record of the same identity is
  replayed too, as the first one is the one read.
- **Mismatch** — a snapshot captured under another schema or another
  entry chain is rejected before anything binds
  (`KDLITH-CTX004`, exit 1), never restored best-effort.

A read never writes the store. An owned entry the read cannot use is
`KDLITH-CAC002`.
