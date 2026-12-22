/*
 * kdlith.h: the C ABI of libkdlith, kdlith's reading core as a shared
 * library (libkdlith.so, libkdlith.dylib) and as a WebAssembly reactor
 * (kdlith-core.wasm).
 *
 * Contracts: kdlith-abi/1 (this header's functions and structures) and
 * kdlith-callbacks/1 (the host requests and their answers). The design
 * notes are context.internal/reference/48_core_abi.md and
 * 49_core_callbacks.md in the kdlith repository; the items a reading
 * yields are kdlith-wire/1 batches (47_wire_contract.md).
 *
 * Conventions
 *   - Every string is UTF-8, passed as a pointer and a byte length, and
 *     needs no terminating NUL. A null pointer with length 0 is empty.
 *   - Every function that can fail returns a status (KDLITH_OK or a
 *     KDLITH_ERR_* code); kdlith_last_error then gives the message of the
 *     last failure on the calling thread.
 *   - Handles are opaque and owned by the host until it frees them.
 *     Bytes the core hands out (a batch, a request, a layout, an error)
 *     are owned by the core: borrowed until the next call on the same
 *     handle (a reader's batch or request), while the handle lives (a
 *     schema's layout), or until the next call on the same thread (the
 *     last error). Copy what must outlive that.
 *   - A schema handle may be shared by readers on several threads; a
 *     reader handle is used by one thread at a time.
 */
#ifndef KDLITH_H
#define KDLITH_H

#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

/* The ABI version this header describes; every options structure
 * carries it, and the core refuses another (KDLITH_ERR_ABI). */
#define KDLITH_ABI_VERSION 1u
/* The version of the host requests and answers. */
#define KDLITH_CALLBACKS_VERSION 1u

/* ---- statuses ----------------------------------------------------- */

#define KDLITH_OK 0
/* The host was built against another kdlith-abi version, or passed an
 * options structure smaller than this version's. */
#define KDLITH_ERR_ABI 1
/* A null handle or pointer, or a string that is not UTF-8. */
#define KDLITH_ERR_ARGUMENT 2
/* The schema did not compile: kdlith_last_diagnostics holds why. */
#define KDLITH_ERR_SCHEMA 3
/* The schema compiled to another digest than the host expected. */
#define KDLITH_ERR_DIGEST 4
/* The reading could not run to its end (a refused entry, an I/O
 * failure); diagnostics already given stay valid. */
#define KDLITH_ERR_READ 5
/* A host answer the reading cannot go on past: a malformed answer, or
 * a context handler that answered an error. */
#define KDLITH_ERR_HOST 6
/* The call does not fit the handle's state: an answer without a
 * pending request, a step while a request waits, a second reading. */
#define KDLITH_ERR_STATE 7
/* The callback table is missing a function the reading needs, or has
 * another version. */
#define KDLITH_ERR_CALLBACK 8
/* The host stopped the reading (its batch function returned nonzero). */
#define KDLITH_ERR_CANCELLED 9
/* The core failed internally (a bug); the handle should be freed. */
#define KDLITH_ERR_INTERNAL 10
/* The build cannot do this: the WebAssembly core has no pause/resume
 * form (kdlith_step). */
#define KDLITH_ERR_UNSUPPORTED 11

/* ---- what a step yields (kdlith_step's return) -------------------- */

/* A kdlith-wire/1 batch is ready: the bytes are one whole batch. */
#define KDLITH_STEP_BATCH 1
/* The reading needs the host: the bytes are a request (its kind as a
 * varint, then its payload); answer it with kdlith_reader_answer. */
#define KDLITH_STEP_NEED 2
/* The reading ended; kdlith_reader_failed says whether any error
 * diagnostic was among its items. */
#define KDLITH_STEP_DONE 3
/* The reading failed; the bytes are the message, and the step's status
 * is in kdlith_last_error too. */
#define KDLITH_STEP_ERROR 4

/* ---- options ------------------------------------------------------- */

/* kdlith_read_options.wire: what each batch carries. */
#define KDLITH_WIRE_SITES (1u << 0)   /* field values wrapped in their sites */
#define KDLITH_WIRE_ORIGINS (1u << 1) /* field blocks end with origins */
#define KDLITH_WIRE_TEXTS (1u << 3)   /* document items end with the text (FLAG_TEXTS);
                                       * a core that predates it sets no FLAG_TEXTS */
#define KDLITH_WIRE_VALUE_SITES (1u << 4) /* the values within a value wrapped too;
                                           * asks for KDLITH_WIRE_SITES as well */
#define KDLITH_WIRE_LINKS (1u << 8)   /* the reading's links follow its items */

/* kdlith_read_options.scope: whether references are checked. */
#define KDLITH_SCOPE_LOCAL 0u    /* no link check */
#define KDLITH_SCOPE_COMPLETE 1u /* failed links follow the items as diagnostics */

/* kdlith_read_options.flags */
/* Every file the reading reads goes through the host (requests
 * LOCATE, READ, STAT and LIST) instead of the core's own filesystem. */
#define KDLITH_READ_HOST_FS (1u << 0)
/* An absent computed default is asked of the host (request VALUE). */
#define KDLITH_READ_HOST_VALUES (1u << 1)
/* The values of sensitivity=secret fields are handed over; without it
 * each reads as the string "[redacted]". A library that predates the flag
 * ignores it. */
#define KDLITH_READ_SECRETS (1u << 2)

/* kdlith_schema_options.flags */
/* Check the compiled schema's digest against .digest. */
#define KDLITH_SCHEMA_CHECK_DIGEST (1u << 0)

/* ---- host requests (kdlith-callbacks/1) ---------------------------- */

/* Request kinds: the first varint of a NEED request, and the callback
 * table member that answers it in the synchronous form. */
#define KDLITH_REQUEST_LOCATE 1u
#define KDLITH_REQUEST_READ 2u
#define KDLITH_REQUEST_STAT 3u
#define KDLITH_REQUEST_LIST 4u
#define KDLITH_REQUEST_HANDLER 5u
#define KDLITH_REQUEST_VALUE 6u
#define KDLITH_REQUEST_CONTRIBUTIONS 7u

/* Answer statuses: what a callback returns, or kdlith_reader_answer's status. */
#define KDLITH_ANSWER_OK 0
/* The path names nothing (LOCATE, READ, STAT, LIST). */
#define KDLITH_ANSWER_NOT_FOUND 1
/* The host failed: the answer's bytes are the reason, as UTF-8. */
#define KDLITH_ANSWER_ERROR 2
/* A link leads out of the host's files, which have a root of their own
 * (LOCATE, READ, STAT, LIST): the reading refuses the path as leaving
 * its tree (KDLITH-LOC002). The answer's bytes are the reason. */
#define KDLITH_ANSWER_OUTSIDE 3

/* ---- types --------------------------------------------------------- */

typedef struct kdlith_schema kdlith_schema;
typedef struct kdlith_reader kdlith_reader;
typedef struct kdlith_answer kdlith_answer;

/* A UTF-8 string: a pointer and a byte length. */
typedef struct kdlith_str {
    const char *ptr;
    size_t len;
} kdlith_str;

/* A named text: a document's name and its text, or a named source's
 * name and its directory. */
typedef struct kdlith_pair {
    kdlith_str name;
    kdlith_str value;
} kdlith_pair;

/* One synchronous host function: answer the request's payload (its
 * encoding is kdlith-callbacks/1, by the member's kind) by writing the
 * answer's bytes with kdlith_answer_bytes and returning a
 * KDLITH_ANSWER_* status. It runs on the thread that called kdlith_read
 * or kdlith_schema_open, during that call. */
typedef int32_t (*kdlith_host_fn)(void *user, const uint8_t *payload, size_t len,
                                  kdlith_answer *answer);

/* The synchronous form of kdlith-callbacks/1: one function per request
 * kind and the user pointer each receives. LOCATE answers the real path
 * of the path it is given (absolute, its links resolved), as the native
 * host locates one; a null LOCATE keeps the path as given, and a
 * document read under a relative one then carries no place. The core
 * LOCATEs each path under a tree (the project root, a named source)
 * before it reads it, and refuses one whose real path is not under the
 * tree's real root (KDLITH-LOC002): it then reads, states and lists
 * by the real path. A host whose files have a root of their own
 * answers a link out of it with KDLITH_ANSWER_OUTSIDE. READ, STAT
 * and LIST are needed only with KDLITH_READ_HOST_FS or a schema read
 * through the host, and fail when null; HANDLER, VALUE and
 * CONTRIBUTIONS are needed when the schema or the options name them. */
typedef struct kdlith_callbacks {
    uint32_t version; /* KDLITH_CALLBACKS_VERSION */
    uint32_t size;    /* sizeof(kdlith_callbacks) */
    void *user;
    kdlith_host_fn locate;
    kdlith_host_fn read;
    kdlith_host_fn stat;
    kdlith_host_fn list;
    kdlith_host_fn handler;
    kdlith_host_fn value;
    kdlith_host_fn contributions;
} kdlith_callbacks;

/* How a schema is opened: from its texts (.text and .imports), or
 * from its entry document's path (.path), read through .callbacks when
 * given, else through the core's filesystem. A schema of several entry
 * documents names the others in .entries. */
typedef struct kdlith_schema_options {
    uint32_t abi;  /* KDLITH_ABI_VERSION */
    uint32_t size; /* sizeof(kdlith_schema_options) */
    uint32_t flags; /* KDLITH_SCHEMA_* */
    uint32_t reserved;
    /* The main document's name, as diagnostics show it ("schema.kdl"
     * when empty), and its text. */
    kdlith_str name;
    kdlith_str text;
    /* The other documents of the schema, each by the path an import
     * names relative to the main document; a name "$NAME/PATH" is the
     * document PATH of the named source NAME, which a "$NAME/" import
     * location addresses. */
    const kdlith_pair *imports;
    size_t imports_len;
    /* Instead of .text: the entry document's path. */
    kdlith_str path;
    /* With KDLITH_SCHEMA_CHECK_DIGEST: the digest the host was
     * generated against (the 16 hex digits `kdlith vet schema` prints,
     * as a number). */
    uint64_t digest;
    /* The context handlers the host answers (HANDLER requests): a
     * schema may name only these. */
    const kdlith_str *handlers;
    size_t handlers_len;
    /* The contribution resolver the host answers (CONTRIBUTIONS
     * requests); empty: the core's own `layered`. */
    kdlith_str resolver;
    /* A directory the compiled schema is cached in across processes;
     * empty: in memory for the process only. */
    kdlith_str cache_dir;
    /* Reads .path and its imports through the host; may be null. */
    const kdlith_callbacks *callbacks;
    /* The entry documents after the main one, compiled beside it in
     * this order: with .text, each by its name among .imports; with
     * .path, each a path. */
    const kdlith_str *entries;
    size_t entries_len;
    /* With .path: the named sources "$NAME/" import locations address,
     * each a name and its directory. */
    const kdlith_pair *sources;
    size_t sources_len;
} kdlith_schema_options;

/* How a reader reads. */
typedef struct kdlith_read_options {
    uint32_t abi;   /* KDLITH_ABI_VERSION */
    uint32_t size;  /* sizeof(kdlith_read_options) */
    uint32_t wire;  /* KDLITH_WIRE_* */
    uint32_t scope; /* KDLITH_SCOPE_* */
    uint32_t flags; /* KDLITH_READ_* */
    /* The bytes a batch gathers before it is handed on; 0: 64 KiB. */
    uint32_t batch_bytes;
    /* The profile set every entry binds under; empty: each entry's own. */
    const kdlith_str *profiles;
    size_t profiles_len;
    /* The project root; empty: none. */
    kdlith_str root;
    /* Named sources, each a name and its directory. */
    const kdlith_pair *sources;
    size_t sources_len;
} kdlith_read_options;

/* An entry document held in memory, and the place it takes: a file of
 * `dir` (a relative path; empty: the source's root) in the named source
 * `source`, or, when `source` is empty, in the local source (the
 * reading's root, else the process's directory). Its relative imports
 * resolve there, as a file of its name in that directory would; the
 * file need not exist. Added after kdlith 0.8.0, under kdlith-abi/1: a host
 * looks kdlith_reader_add_source_in up as optional, and a library
 * without it places no source in memory. */
typedef struct kdlith_source_options {
    uint32_t abi;  /* KDLITH_ABI_VERSION */
    uint32_t size; /* sizeof(kdlith_source_options) */
    kdlith_str name;
    kdlith_str text;
    kdlith_str source;
    kdlith_str dir;
} kdlith_source_options;

/* ---- the library ----------------------------------------------------- */

/* The kdlith-abi version the library implements (KDLITH_ABI_VERSION). */
uint32_t kdlith_abi_version(void);

/* The library's kdlith version, as a NUL-terminated static string. */
const char *kdlith_version(void);

/* The message of the last failure on the calling thread, and its
 * status; KDLITH_OK and an empty message when the last call succeeded.
 * Borrowed until the next kdlith call on the thread. */
int32_t kdlith_last_error(const uint8_t **message, size_t *len);

/* The diagnostics of the last failure on the calling thread as one
 * kdlith-wire/1 batch of diagnostic items (a schema that did not
 * compile: digest 0); empty when it had none. Borrowed as above. */
int32_t kdlith_last_diagnostics(const uint8_t **batch, size_t *len);

/* ---- schemas ------------------------------------------------------- */

/* Compile a schema (or take it from the cache) under the canonical
 * meta-schema. *out is set only on KDLITH_OK. */
int32_t kdlith_schema_open(const kdlith_schema_options *options, kdlith_schema **out);

/* The compiled schema's digest. */
uint64_t kdlith_schema_digest(const kdlith_schema *schema);

/* The schema's kdlith-wire/1 index tables as bytes (the layout
 * encoding of 48_core_abi.md), borrowed while the schema lives. */
int32_t kdlith_schema_layout(const kdlith_schema *schema, const uint8_t **layout,
                             size_t *len);

/* Free a schema; readers made from it keep it alive until freed. */
void kdlith_schema_free(kdlith_schema *schema);

/* ---- readers --------------------------------------------------------- */

/* A reader of documents under `schema`; *out is set only on KDLITH_OK. */
int32_t kdlith_reader_new(const kdlith_schema *schema, const kdlith_read_options *options,
                          kdlith_reader **out);

/* Add an entry document by its path; entries are read in the order
 * added. A reader reads either paths or in-memory sources. */
int32_t kdlith_reader_add_path(kdlith_reader *reader, const char *path, size_t len);

/* Add an entry document held in memory, shown as `name`. It belongs to
 * no source: only its $NAME/ locations resolve, and any other import
 * inside it fails closed (KDLITH-LOC001). */
int32_t kdlith_reader_add_source(kdlith_reader *reader, const char *name, size_t name_len,
                                 const char *text, size_t text_len);

/* Add an entry document held in memory at the place `options` names
 * (kdlith_source_options), shown as its name. */
int32_t kdlith_reader_add_source_in(kdlith_reader *reader, const kdlith_source_options *options);

/* Called with each batch, borrowed for the call; return 0 to go on,
 * nonzero to stop the reading (KDLITH_ERR_CANCELLED). */
typedef int32_t (*kdlith_batch_fn)(void *user, const uint8_t *batch, size_t len);

/* The synchronous form: read every entry on the calling thread, each
 * batch given to `each`, each host request answered by `callbacks`
 * (may be null when the reading needs none). A reader reads once.
 *
 * In the WebAssembly core, a null `callbacks` and a null `each` stand
 * for the module's imports from "kdlith_host":
 *   int32_t request(void *user, uint32_t kind, const uint8_t *payload,
 *                   size_t len, kdlith_answer *answer);
 *   int32_t batch(void *user, const uint8_t *batch, size_t len);
 * which answer as a callback member and a kdlith_batch_fn do, `user`
 * passed through. */
int32_t kdlith_read(kdlith_reader *reader, const kdlith_callbacks *callbacks,
                    kdlith_batch_fn each, void *user);

/* The pause/resume form: run the reading to its next step and return
 * it (KDLITH_STEP_*), with its bytes in *bytes and *len, borrowed until
 * the next call on the reader. After NEED, call kdlith_reader_answer before
 * the next step. The host's functions are never called in this form:
 * the reading runs on a thread the core owns, which waits for each
 * answer, so a step never replays. The WebAssembly core has no such
 * thread: there kdlith_step fails with KDLITH_ERR_UNSUPPORTED. */
int32_t kdlith_step(kdlith_reader *reader, const uint8_t **bytes, size_t *len);

/* Answer the request the last step returned: a KDLITH_ANSWER_* status
 * and the answer's bytes (copied). */
int32_t kdlith_reader_answer(kdlith_reader *reader, int32_t status, const uint8_t *bytes,
                             size_t len);

/* 1 when any error diagnostic was among the reading's items, 0 when
 * none was, -1 before the reading ended. */
int32_t kdlith_reader_failed(const kdlith_reader *reader);

/* Free a reader, also in the middle of a reading. A pause/resume
 * reading runs on a thread the core owns: freeing it answers its
 * waiting request with an error and drops every batch it writes after,
 * and the thread ends on its own once the engine returns (it may read
 * on briefly; nothing more reaches the host). */
void kdlith_reader_free(kdlith_reader *reader);

/* ---- answering a synchronous request -------------------------------- */

/* Set the answer's bytes (copied); call at most once per request. */
int32_t kdlith_answer_bytes(kdlith_answer *answer, const uint8_t *bytes, size_t len);

/* ---- memory ---------------------------------------------------------- */

/* A buffer of `len` bytes the core owns, for a host that cannot pass
 * its own memory (a WebAssembly host writes requests' answers and
 * strings there); free it with kdlith_dealloc and the same length. */
uint8_t *kdlith_alloc(size_t len);
void kdlith_dealloc(uint8_t *ptr, size_t len);

#ifdef __cplusplus
}
#endif

#endif /* KDLITH_H */
