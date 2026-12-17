# The host's side of a reading: `kdlith-callbacks/1`

A reading asks its host for what the core does not have: the files it
reads when the host owns them, the effects of a context handler the
host implements, an absent computed default, the settled value of a
contribution the host's resolver decides. `kdlith-callbacks/1` is those
requests and their answers, as bytes, and the two forms a host answers
them in. The functions that carry them are `kdlith-abi/1`'s
(`48_core_abi.md`, `tools/libkdlith/include/kdlith.h`); the encodings
are `tools/libkdlith/src/proto.rs`.

## Two forms, one protocol

- **Synchronous** (`kdlith_read`): the reading runs on the calling
  thread; each request calls the matching member of the host's
  `kdlith_callbacks` table, which writes its answer with
  `kdlith_answer_bytes` and returns an answer status; each batch is
  handed to the host's `kdlith_batch_fn`, borrowed for the call. A
  host that can call back into its own code from a C frame (Rust, C,
  C++, Zig, the WebAssembly host's imports) uses it: nothing is
  queued and nothing crosses a thread.
- **Pause/resume** (`kdlith_step`, `kdlith_reader_answer`): the host
  calls `kdlith_step` and gets the reading's next step, `BATCH` (the
  bytes are one batch), `NEED` (the bytes are a request: its kind as a
  varint, then its payload; the host answers with
  `kdlith_reader_answer` and steps again), `DONE` (the reading ended)
  or `ERROR` (the bytes are the message). A host that cannot be
  called from C on an arbitrary frame (Go, whose cgo callbacks are
  costly and must not block the scheduler; a JavaScript host with
  promises) uses it: the core never calls the host. The Go host is
  built without cgo (`CGO_ENABLED=0`): it loads libkdlith at run time
  through a purego-style `dlopen` and calls only `kdlith_step`,
  `kdlith_reader_answer` and the plain functions around them, never
  the callback table.

A request's payload and an answer's bytes are the same in both forms,
so a host can implement the protocol once and serve either.

## Pause/resume without replay

Natively the reading does not restart from the beginning to resume.
The first `kdlith_step` starts the same reading `kdlith_read` runs
(`reader::run`) on a thread the core owns (`kdlith-reading`), with a
host whose every request is a message on a channel:

- the reading's thread sends each event (`Batch`, `Need`, `Done`,
  `Error`) on a bounded channel of two, so it binds the next batch
  while the host decodes this one, and blocks when the host falls two
  batches behind;
- a `Need` blocks the reading's thread on the answer channel until
  `kdlith_reader_answer` delivers the host's answer, and the reading
  goes on from where it asked, its parser, binder and context frames
  as they were;
- the batch buffers go back to the reading's thread on a third channel
  once the host's next step has taken the following event, so a
  stepped reading allocates no more than a synchronous one;
- `kdlith_step` with a request still unanswered, and an answer with
  none pending, are `KDLITH_ERR_STATE`.

The reading's state lives on its thread's stack, so nothing of it is
serialized and nothing is replayed: a step costs a channel hand-off.

### Freeing a reading midway

`kdlith_reader_free` may be called at any step. Dropping the reader
closes its channels: a request the reading's thread waits on is
answered with an error, a batch it would send next finds no receiver,
and the thread runs out on its own, detached, ending its reading as an
error nobody reads; it holds the schema alive until it has. The
`abi/free` scenario frees a reading after its first batch and while a
request waits.

### In WebAssembly

The reactor has no threads, so the pause/resume form is not built
there: `kdlith_step` answers `KDLITH_STEP_ERROR` with
`KDLITH_ERR_UNSUPPORTED`, and a WebAssembly host reads in the
synchronous form, its callbacks the module's imports
(`kdlith_host.request`, `kdlith_host.batch`; `48_core_abi.md`). A
pause/resume form there would need the reading's frames kept across
calls without a thread: asyncify-style stack switching, or a
resumable binder. A JavaScript host that answers asynchronously needs
neither: `@kdlith/core` suspends the module on a promised answer with
JavaScript Promise Integration, or replays the reading until every
answer is at hand where the engine has none, each at the synchronous
form's speed (`52_ts_package_contract.md`, "The host forms").

## Requests

Integers are unsigned LEB128 varints, strings are their byte length
and their UTF-8 bytes, an optional string is a presence byte (`0`,
`1`) then the string, and a value is a `kdlith-wire/1` value written
by its own kind (`47_wire_contract.md`, "Values"; a reference and a
location as an item's are). A map is a count and its `(name, value)`
pairs.

| Kind | Request          | When                                                                                            | Payload                                                                                                                                                                                                                                 | Answer (`KDLITH_ANSWER_OK`)                                                                                                     |
| ---- | ---------------- | ----------------------------------------------------------------------------------------------- | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------- |
| 1    | `LOCATE`         | an entry, a tree's root or a path under it is made real (`KDLITH_READ_HOST_FS`, or a schema read through the host) | the path                                                                                                                                                                                                                                | the real path (absolute, its links resolved), as a string                                                                       |
| 2    | `READ`           | a file is read                                                                                  | the path, then at most how many bytes (`0`: all)                                                                                                                                                                                        | the file's bytes                                                                                                                 |
| 3    | `STAT`           | a file's kind or size is needed                                                                 | the path                                                                                                                                                                                                                                | the kind (`1` file, `2` directory, `3` other) as a byte, then the size plus one (`0`: unknown)                                   |
| 4    | `LIST`           | a directory is listed (a match, an expansion)                                                   | the path                                                                                                                                                                                                                                | the count, then each entry's name and kind byte (`1` file, `2` directory, `3` link, `4` other)                                   |
| 5    | `HANDLER`        | a context control names a handler the host answers (`.handlers`)                                | the handler's name, the node's, the target (`0` following siblings, `1` children), the node's fields and its incoming context as maps                                                                                                  | the count of effects, then each: `0` set (slot, value), `1` remove (slot), `2` clear (namespace)                                |
| 6    | `VALUE`          | an absent computed default (`KDLITH_READ_HOST_VALUES`)                                          | the document, the node's location, the node, the field, the field's type, its sensitivity (`0` none, `1` secret, `2` reference), the dependencies, the providers they name (id, optional ttl, command), the incoming context as a map | one value                                                                                                                        |
| 7    | `CONTRIBUTIONS`  | contributions are settled by the host's resolver (`.resolver`)                                  | the resolver's name; the policy (layers, selection, duplicate and missing-target treatments, per-field merges, object shapes); the records (target, value, optional layer, optional scope, origin)                                     | the count, then each settled target as a resolution item's payload (target, value, layers, optional scope)                     |

`KDLITH_ANSWER_NOT_FOUND` says the path names nothing (LOCATE, READ,
STAT, LIST): the reading reports it as a missing file, the diagnostic
a native reading gives. `KDLITH_ANSWER_OUTSIDE` (3) says a link leads
out of the host's files (below, "Confinement"): the reading refuses the
path as leaving its tree, `KDLITH-LOC002`. `KDLITH_ANSWER_ERROR` says the host failed, its
bytes the reason as UTF-8: a file request becomes the reading's I/O
failure, a handler, value or contribution request ends the reading
with `KDLITH_ERR_HOST` and the reason. Malformed answer bytes are
`KDLITH_ERR_HOST` too. A LOCATE member left null keeps the path as
given (lexically), and a document read under a relative path then
carries no place: the place is the real path, as a native reading
gives it.

## Confinement

A native reading confines every location to its tree: a `..` that
leaves the root is refused lexically, and a link inside the tree whose
target lies outside it is refused by the backing, which compares real
paths (`KDLITH-LOC002`). A reading through the host's files confines
them the same way. Each directory the reading treats as a tree (the
project root, a named source) is LOCATEd once, and each path under it
is LOCATEd too before it is stated, read or listed: the answer is its
real path, which must lie under the tree's real root, or the path
leaves the tree through a link and is refused. The file is then
stated, read and identified by that real path, as a native reading
identifies it, so two spellings of one file through a link inside the
tree are one document. A path's real path is asked once per reading.

A host whose files have a root of their own, which no real path can
leave (an `fs.FS`, files held in memory), cannot say where a link out
of it leads: it answers `KDLITH_ANSWER_OUTSIDE` for such a path, the
same refusal. A host without links needs neither: its LOCATE answers
the path as given, and a null LOCATE member does the same.

This stays `kdlith-callbacks/1`: no request, payload or answer
encoding changed. LOCATE already answered "the real path, its links
resolved" for whatever path it was given; the core now also asks it
for the paths under a tree. The one addition, the `OUTSIDE` status, is
one only a host that knows of it answers, and a core that does not
know it reads it as a host's error, which refuses the path too: a
host and a core of either age never read through a link out of the
tree. The scenarios `abi/link-escape`, `go/link-escape` and
`ts/link-escape` read an import through a link planted out of the tree
in every form, from the core's own files and through each host's
(the operating system's, an `fs.FS`, `node:fs`, at once and as
promises), each refused with `KDLITH-LOC002`.

## Speed

On the cloud session's 4-core x86-64 Linux host, 16 December 2026,
release builds, reading the 100 000-record, 3.4 MB document of the
reading benchmark (one record node with a context fallback, best of
five):

| Reading                                                   | Time      |
| --------------------------------------------------------- | --------- |
| Static crate, in process (`TypedReader::read`)            | 177 ms    |
| libkdlith, batches only, synchronous                      | 181 ms    |
| libkdlith, batches only, pause/resume                     | 185 ms    |
| Shared crate, typed, pause/resume (`TypedReader::read`)   | 179 ms    |
| Shared crate, typed, synchronous (`Form::Synchronous`)    | 204 ms    |
| Go package, typed, pause/resume (`TypedReader.Read`)      | 183 ms    |

The Go row was measured in a later run, in which the static crate read
in 188 ms; typing the batches in Go costs 34 ms on its own
(`51_go_package_contract.md`), overlapped with the binding as the
shared crate's is. Read through `kdlith-core.wasm` under Node, a
TypeScript module reads the same document in 217 to 226 ms in each of
its forms, synchronous, suspended with JSPI or replayed
(`52_ts_package_contract.md`, "Measurements").

Binding dominates every row; writing the batches costs what encoding
costs (`47_wire_contract.md`), and typing them by position about 25 ms
more when it runs on the reading's thread. The pause/resume form is
not slower: its reading thread binds the next batch while the host
types this one, so the typing overlaps the binding, and its 79 steps
cost a channel hand-off each. That is why the shared crate's
`TypedReader` reads through `step` and `answer` by default, answering
each NEED from its `Host` (or as `default_answer` does, when none is
given or it serves no such request), and keeps the synchronous form
behind `with_form(Form::Synchronous)`; a core that has no
pause/resume (the WebAssembly reactor) refuses the first step, and the
reader falls back to the synchronous form.
