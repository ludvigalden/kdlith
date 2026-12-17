/* Header check: kdlith.h compiles as C99 and as C++ with every warning
 * an error, and each function has the type this file spells. Compiled
 * with -fsyntax-only: nothing is linked. */
#include "../../../tools/libkdlith/include/kdlith.h"

#ifdef __cplusplus
#define KDLITH_STATIC_ASSERT(e, m) static_assert(e, m)
#else
#define KDLITH_STATIC_ASSERT(e, m) _Static_assert(e, m)
#endif

KDLITH_STATIC_ASSERT(KDLITH_ABI_VERSION == 1u, "kdlith-abi/1");
KDLITH_STATIC_ASSERT(KDLITH_CALLBACKS_VERSION == 1u, "kdlith-callbacks/1");
KDLITH_STATIC_ASSERT(sizeof(kdlith_str) == 2 * sizeof(void *), "a string is a pointer and a length");
KDLITH_STATIC_ASSERT(sizeof(kdlith_source_options) == 8 + 4 * sizeof(kdlith_str),
                     "the source options are their head and four strings");

static int32_t answer_nothing(void *user, const uint8_t *payload, size_t len,
                              kdlith_answer *answer) {
    (void)user;
    (void)payload;
    (void)len;
    (void)answer;
    return KDLITH_ANSWER_NOT_FOUND;
}

static int32_t take_batch(void *user, const uint8_t *batch, size_t len) {
    (void)user;
    (void)batch;
    (void)len;
    return 0;
}

uint32_t (*abi_version)(void) = kdlith_abi_version;
const char *(*version)(void) = kdlith_version;
int32_t (*last_error)(const uint8_t **, size_t *) = kdlith_last_error;
int32_t (*last_diagnostics)(const uint8_t **, size_t *) = kdlith_last_diagnostics;
int32_t (*schema_open)(const kdlith_schema_options *, kdlith_schema **) = kdlith_schema_open;
uint64_t (*schema_digest)(const kdlith_schema *) = kdlith_schema_digest;
int32_t (*schema_layout)(const kdlith_schema *, const uint8_t **, size_t *) =
    kdlith_schema_layout;
void (*schema_free)(kdlith_schema *) = kdlith_schema_free;
int32_t (*reader_new)(const kdlith_schema *, const kdlith_read_options *,
                            kdlith_reader **) = kdlith_reader_new;
int32_t (*reader_add_path)(kdlith_reader *, const char *, size_t) = kdlith_reader_add_path;
int32_t (*reader_add_source)(kdlith_reader *, const char *, size_t, const char *, size_t) =
    kdlith_reader_add_source;
int32_t (*reader_add_source_in)(kdlith_reader *, const kdlith_source_options *) =
    kdlith_reader_add_source_in;
int32_t (*read)(kdlith_reader *, const kdlith_callbacks *, kdlith_batch_fn, void *) =
    kdlith_read;
int32_t (*step)(kdlith_reader *, const uint8_t **, size_t *) = kdlith_step;
int32_t (*reader_answer)(kdlith_reader *, int32_t, const uint8_t *, size_t) =
    kdlith_reader_answer;
int32_t (*reader_failed)(const kdlith_reader *) = kdlith_reader_failed;
void (*reader_free)(kdlith_reader *) = kdlith_reader_free;
int32_t (*answer_bytes)(kdlith_answer *, const uint8_t *, size_t) = kdlith_answer_bytes;
uint8_t *(*alloc)(size_t) = kdlith_alloc;
void (*dealloc)(uint8_t *, size_t) = kdlith_dealloc;

/* A table and options as a host fills them. */
int fill(void);
int fill(void) {
    kdlith_callbacks callbacks;
    kdlith_read_options options;
    callbacks.version = KDLITH_CALLBACKS_VERSION;
    callbacks.size = (uint32_t)sizeof(kdlith_callbacks);
    callbacks.user = 0;
    callbacks.locate = answer_nothing;
    callbacks.read = answer_nothing;
    callbacks.stat = answer_nothing;
    callbacks.list = answer_nothing;
    callbacks.handler = answer_nothing;
    callbacks.value = answer_nothing;
    callbacks.contributions = answer_nothing;
    options.abi = KDLITH_ABI_VERSION;
    options.size = (uint32_t)sizeof(kdlith_read_options);
    options.wire = KDLITH_WIRE_SITES | KDLITH_WIRE_LINKS;
    options.scope = KDLITH_SCOPE_COMPLETE;
    options.flags = KDLITH_READ_HOST_FS;
    options.batch_bytes = 0;
    options.profiles = 0;
    options.profiles_len = 0;
    options.root.ptr = 0;
    options.root.len = 0;
    options.sources = 0;
    options.sources_len = 0;
    kdlith_batch_fn each = take_batch;
    (void)each;
    return (int)(callbacks.size + options.size) + KDLITH_STEP_NEED + KDLITH_ERR_UNSUPPORTED;
}
