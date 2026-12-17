//! libkdlith: kdlith's reading core behind a stable C ABI
//! (`kdlith-abi/1`, declared by `include/kdlith.h`), built as a shared
//! library for native hosts and as a WebAssembly reactor
//! (`kdlith-core.wasm`) for JavaScript hosts. A host opens a schema,
//! reads entry documents under it, and takes the items as
//! `kdlith-wire/1` batches; what the core cannot do itself (read a file
//! the host holds, run a context handler, resolve a value or a
//! contribution) it asks the host through `kdlith-callbacks/1`, either
//! synchronously through a table of functions or, natively, by pausing
//! the reading and resuming it with the host's answer.
//!
//! Every exported function catches a panic and reports it as
//! `KDLITH_ERR_INTERNAL`; none unwinds into the host.

#![allow(clippy::missing_safety_doc)]

mod abi;
mod error;
mod host;
mod proto;
mod reader;
mod schema;

use std::ffi::{c_char, c_void};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::Ordering;

use kdlith_core::engine::{NormPath, Source, SourceHome};

use crate::abi::{
    ABI_VERSION, KAnswer, KCallbacks, KReadOptions, KSchemaOptions, KSourceOptions, bytes, list,
    text,
};
use crate::error::{ERR_ABI, ERR_ARGUMENT, ERR_INTERNAL, ERR_STATE, OK, clear, fail, fail_with};
use crate::host::{Host, HostBacking};
use crate::reader::Plan;
use crate::schema::Schema;

/// `kdlith_schema`: a compiled schema, shared by the readers made from
/// it.
pub struct KSchema(Arc<Schema>);

/// Where a reader is in its life.
enum State {
    /// Entries may still be added.
    Ready,
    /// Stepping: the reading runs on its own thread.
    #[cfg(not(target_family = "wasm"))]
    Stepping(reader::stepping::Stepper),
    /// The reading ended; `failed` says whether any error diagnostic
    /// was among its items.
    Ended { failed: bool },
    /// The reading did not end (an error, or the host stopped it).
    Broken,
}

/// `kdlith_reader`: one reading under a schema.
pub struct KReader {
    schema: Arc<Schema>,
    plan: Plan,
    state: State,
    /// The bytes the last step returned, borrowed by the host until its
    /// next call on the reader.
    #[cfg_attr(target_family = "wasm", allow(dead_code))]
    step: Vec<u8>,
}

/// `kdlith_answer`: see [`KAnswer`].
type Answer = KAnswer;

/// Run `body`, catching a panic as an internal error.
fn guarded(body: impl FnOnce() -> i32) -> i32 {
    clear();
    match catch_unwind(AssertUnwindSafe(body)) {
        Ok(status) => status,
        Err(panic) => {
            let message = panic
                .downcast_ref::<&str>()
                .map(|s| (*s).to_owned())
                .or_else(|| panic.downcast_ref::<String>().cloned())
                .unwrap_or_else(|| "the core panicked".to_owned());
            fail(ERR_INTERNAL, format!("internal error: {message}"))
        }
    }
}

fn refuse((status, message): (i32, String)) -> i32 {
    fail(status, message)
}

/// The ABI version a structure states, checked.
fn check_abi(abi: u32, size: u32, wanted: usize, what: &str) -> Result<(), (i32, String)> {
    if abi != ABI_VERSION {
        return Err((
            ERR_ABI,
            format!("the {what} are kdlith-abi/{abi}, the core speaks kdlith-abi/{ABI_VERSION}"),
        ));
    }
    if (size as usize) < wanted {
        return Err((
            ERR_ABI,
            format!(
                "the {what} are {size} bytes, smaller than kdlith-abi/{ABI_VERSION}'s {wanted}"
            ),
        ));
    }
    Ok(())
}

/// Write `value` through `out` when it is not null.
///
/// # Safety
/// `out`, when not null, must be writable.
unsafe fn put<T>(out: *mut T, value: T) {
    if !out.is_null() {
        // SAFETY: not null; the caller promises it is writable.
        unsafe { out.write(value) };
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn kdlith_abi_version() -> u32 {
    ABI_VERSION
}

#[unsafe(no_mangle)]
pub extern "C" fn kdlith_version() -> *const c_char {
    concat!(env!("CARGO_PKG_VERSION"), "\0").as_ptr().cast()
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn kdlith_last_error(message: *mut *const u8, len: *mut usize) -> i32 {
    let (status, ptr, n) = error::message();
    // SAFETY: the host passes writable pointers or null.
    unsafe {
        put(message, ptr);
        put(len, n);
    }
    status
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn kdlith_last_diagnostics(batch: *mut *const u8, len: *mut usize) -> i32 {
    let (status, ptr, n) = error::diagnostics();
    // SAFETY: the host passes writable pointers or null.
    unsafe {
        put(batch, ptr);
        put(len, n);
    }
    status
}

/// Bit of `kdlith_schema_options.flags`: refuse a schema whose digest
/// is not `digest`.
const SCHEMA_CHECK_DIGEST: u32 = 1;

#[unsafe(no_mangle)]
pub unsafe extern "C" fn kdlith_schema_open(
    options: *const KSchemaOptions,
    out: *mut *mut KSchema,
) -> i32 {
    guarded(|| {
        if options.is_null() || out.is_null() {
            return fail(
                ERR_ARGUMENT,
                "kdlith_schema_open needs options and an out pointer",
            );
        }
        // SAFETY: not null; the first two words say how much follows.
        let head = unsafe { std::ptr::read_unaligned(options.cast::<[u32; 2]>()) };
        if let Err(refused) = check_abi(
            head[0],
            head[1],
            size_of::<KSchemaOptions>(),
            "schema options",
        ) {
            return refuse(refused);
        }
        // SAFETY: the stated size covers the structure.
        let options = unsafe { &*options };
        // SAFETY: every string and list is the host's, valid for the call.
        let request = unsafe { schema_request(options) };
        let request = match request {
            Ok(request) => request,
            Err(refused) => return refuse(refused),
        };
        match schema::open(request) {
            Ok(schema) => {
                let handle = Box::into_raw(Box::new(KSchema(Arc::new(schema))));
                // SAFETY: checked not null above.
                unsafe { out.write(handle) };
                OK
            }
            Err((status, message, records)) => fail_with(status, message, &records),
        }
    })
}

/// The open request `options` describes.
///
/// # Safety
/// Every string, list and the callback table must be valid for `'a`.
unsafe fn schema_request<'a>(
    options: &'a KSchemaOptions,
) -> Result<schema::Open<'a>, (i32, String)> {
    // SAFETY: as the caller promises, for each field.
    unsafe {
        let mut imports = Vec::new();
        for pair in list(options.imports, options.imports_len, "imports")? {
            imports.push((
                text(pair.name, "an import's name")?,
                text(pair.value, "an import's text")?,
            ));
        }
        let mut entries = Vec::new();
        for name in list(options.entries, options.entries_len, "entries")? {
            entries.push(text(*name, "an entry's name")?);
        }
        let mut sources = Vec::new();
        for pair in list(options.sources, options.sources_len, "sources")? {
            sources.push((
                text(pair.name, "a source's name")?,
                text(pair.value, "a source's directory")?,
            ));
        }
        let mut handlers = Vec::new();
        for name in list(options.handlers, options.handlers_len, "handlers")? {
            handlers.push(text(*name, "a handler's name")?.to_owned());
        }
        let resolver = text(options.resolver, "the resolver's name")?;
        let callbacks = abi::CallbackHost::new(options.callbacks)?;
        let backing = callbacks.map(|host| HostBacking::new(Arc::new(host) as Arc<dyn Host>));
        let request = schema::Open {
            name: text(options.name, "the schema's name")?,
            text: text(options.text, "the schema's text")?,
            imports,
            path: text(options.path, "the schema's path")?,
            entries,
            sources,
            digest: (options.flags & SCHEMA_CHECK_DIGEST != 0).then_some(options.digest),
            handlers,
            resolver: (!resolver.is_empty()).then(|| resolver.to_owned()),
            cache_dir: text(options.cache_dir, "the cache directory")?,
            backing,
        };
        if request.text.is_empty() && request.path.is_empty() {
            return Err((ERR_ARGUMENT, "a schema needs a text or a path".to_owned()));
        }
        Ok(request)
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn kdlith_schema_digest(schema: *const KSchema) -> u64 {
    if schema.is_null() {
        return 0;
    }
    // SAFETY: a handle kdlith_schema_open made, not yet freed.
    unsafe { &*schema }.0.digest
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn kdlith_schema_layout(
    schema: *const KSchema,
    layout: *mut *const u8,
    len: *mut usize,
) -> i32 {
    guarded(|| {
        if schema.is_null() {
            return fail(ERR_ARGUMENT, "kdlith_schema_layout needs a schema");
        }
        // SAFETY: a live handle; the layout lives as long as it.
        let bytes = &unsafe { &*schema }.0.layout;
        // SAFETY: the host passes writable pointers or null.
        unsafe {
            put(layout, bytes.as_ptr());
            put(len, bytes.len());
        }
        OK
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn kdlith_schema_free(schema: *mut KSchema) {
    if !schema.is_null() {
        // SAFETY: a handle kdlith_schema_open made, freed once.
        drop(unsafe { Box::from_raw(schema) });
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn kdlith_reader_new(
    schema: *const KSchema,
    options: *const KReadOptions,
    out: *mut *mut KReader,
) -> i32 {
    guarded(|| {
        if schema.is_null() || out.is_null() {
            return fail(
                ERR_ARGUMENT,
                "kdlith_reader_new needs a schema and an out pointer",
            );
        }
        // SAFETY: a live handle.
        let schema = Arc::clone(&unsafe { &*schema }.0);
        let mut plan = Plan::default();
        if !options.is_null() {
            // SAFETY: not null; the first two words say how much follows.
            let head = unsafe { std::ptr::read_unaligned(options.cast::<[u32; 2]>()) };
            if let Err(refused) =
                check_abi(head[0], head[1], size_of::<KReadOptions>(), "read options")
            {
                return refuse(refused);
            }
            // SAFETY: the stated size covers it; its strings are valid for
            // the call.
            match unsafe { read_plan(&*options) } {
                Ok(read) => plan = read,
                Err(refused) => return refuse(refused),
            }
        }
        let handle = Box::into_raw(Box::new(KReader {
            schema,
            plan,
            state: State::Ready,
            step: Vec::new(),
        }));
        // SAFETY: checked not null above.
        unsafe { out.write(handle) };
        OK
    })
}

/// The plan `options` describes.
///
/// # Safety
/// Every string and list must be valid for the call.
unsafe fn read_plan(options: &KReadOptions) -> Result<Plan, (i32, String)> {
    let mut plan = Plan {
        wire: options.wire,
        scope: options.scope,
        flags: options.flags,
        batch_bytes: options.batch_bytes as usize,
        ..Plan::default()
    };
    if options.scope > reader::SCOPE_COMPLETE {
        return Err((
            ERR_ARGUMENT,
            format!("scope {} is not a KDLITH_SCOPE_*", options.scope),
        ));
    }
    // SAFETY: as the caller promises, for each field.
    unsafe {
        for profile in list(options.profiles, options.profiles_len, "profiles")? {
            plan.profiles.push(text(*profile, "a profile")?.to_owned());
        }
        let root = text(options.root, "the root")?;
        if !root.is_empty() {
            plan.root = Some(PathBuf::from(root));
        }
        for pair in list(options.sources, options.sources_len, "sources")? {
            plan.sources.push((
                text(pair.name, "a source's name")?.to_owned(),
                PathBuf::from(text(pair.value, "a source's directory")?),
            ));
        }
    }
    Ok(plan)
}

/// The reader `reader` points at, ready for entries.
///
/// # Safety
/// `reader` must be a live handle or null.
unsafe fn ready<'a>(reader: *mut KReader) -> Result<&'a mut KReader, (i32, String)> {
    if reader.is_null() {
        return Err((ERR_ARGUMENT, "no reader".to_owned()));
    }
    // SAFETY: a live handle, used by one thread at a time.
    let reader = unsafe { &mut *reader };
    match reader.state {
        State::Ready => Ok(reader),
        _ => Err((ERR_STATE, "the reader has started reading".to_owned())),
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn kdlith_reader_add_path(
    reader: *mut KReader,
    path: *const c_char,
    len: usize,
) -> i32 {
    guarded(|| {
        // SAFETY: the host's handle and string, valid for the call.
        let added = unsafe {
            ready(reader).and_then(|reader| {
                let path = text(
                    abi::KStr {
                        ptr: path.cast(),
                        len,
                    },
                    "the path",
                )?;
                if !reader.plan.texts.is_empty() {
                    return Err((
                        ERR_STATE,
                        "the reader reads sources held in memory, not paths".to_owned(),
                    ));
                }
                if path.is_empty() {
                    return Err((ERR_ARGUMENT, "the path is empty".to_owned()));
                }
                reader.plan.paths.push(PathBuf::from(path));
                Ok(())
            })
        };
        added.map_or_else(refuse, |()| OK)
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn kdlith_reader_add_source(
    reader: *mut KReader,
    name: *const c_char,
    name_len: usize,
    source: *const c_char,
    source_len: usize,
) -> i32 {
    guarded(|| {
        // SAFETY: the host's handle and strings, valid for the call.
        let added = unsafe {
            ready(reader).and_then(|reader| {
                let name = text(
                    abi::KStr {
                        ptr: name.cast(),
                        len: name_len,
                    },
                    "the name",
                )?;
                let body = text(
                    abi::KStr {
                        ptr: source.cast(),
                        len: source_len,
                    },
                    "the text",
                )?;
                if !reader.plan.paths.is_empty() {
                    return Err((
                        ERR_STATE,
                        "the reader reads paths, not sources held in memory".to_owned(),
                    ));
                }
                if name.is_empty() {
                    return Err((ERR_ARGUMENT, "the name is empty".to_owned()));
                }
                reader.plan.texts.push(Source::new(name, body));
                Ok(())
            })
        };
        added.map_or_else(refuse, |()| OK)
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn kdlith_reader_add_source_in(
    reader: *mut KReader,
    options: *const KSourceOptions,
) -> i32 {
    guarded(|| {
        if options.is_null() {
            return fail(
                ERR_ARGUMENT,
                "kdlith_reader_add_source_in needs the source's options",
            );
        }
        // SAFETY: the host's handle and options, valid for the call; the
        // options' first two words say how much follows.
        let added = unsafe {
            let head = std::ptr::read_unaligned(options.cast::<[u32; 2]>());
            check_abi(head[0], head[1], size_of::<KSourceOptions>(), "source options")
                .and_then(|()| ready(reader))
                .and_then(|reader| {
                    let options = &*options;
                    let name = text(options.name, "the name")?;
                    let body = text(options.text, "the text")?;
                    let source = text(options.source, "the source")?;
                    let dir = text(options.dir, "the directory")?;
                    if !reader.plan.paths.is_empty() {
                        return Err((
                            ERR_STATE,
                            "the reader reads paths, not sources held in memory".to_owned(),
                        ));
                    }
                    if name.is_empty() {
                        return Err((ERR_ARGUMENT, "the name is empty".to_owned()));
                    }
                    let dir = NormPath::parse(dir).map_err(|error| {
                        (
                            ERR_ARGUMENT,
                            format!("the directory {dir:?} is not a relative path inside its source: {error}"),
                        )
                    })?;
                    let home = if source.is_empty() {
                        SourceHome::LocalAt { dir }
                    } else {
                        SourceHome::Named {
                            source: source.to_owned(),
                            dir,
                        }
                    };
                    reader.plan.texts.push(Source::new(name, body).at(home));
                    Ok(())
                })
        };
        added.map_or_else(refuse, |()| OK)
    })
}

type BatchFn = Option<unsafe extern "C" fn(*mut c_void, *const u8, usize) -> i32>;

#[unsafe(no_mangle)]
pub unsafe extern "C" fn kdlith_read(
    reader: *mut KReader,
    callbacks: *const KCallbacks,
    each: BatchFn,
    user: *mut c_void,
) -> i32 {
    guarded(|| {
        // SAFETY: the host's handle, valid for the call.
        let reader = match unsafe { ready(reader) } {
            Ok(reader) => reader,
            Err(refused) => return refuse(refused),
        };
        // SAFETY: the host's table, valid for the call.
        let table = match unsafe { abi::CallbackHost::new(callbacks) } {
            Ok(table) => table.map(Arc::new),
            Err(refused) => return refuse(refused),
        };
        reader.state = State::Broken;
        let host: Option<Arc<dyn Host>> = match &table {
            Some(table) => Some(Arc::clone(table) as Arc<dyn Host>),
            None => imported_host(user),
        };
        let mut give = |batch: &[u8]| -> bool {
            let go = match each {
                // SAFETY: the host's function; the batch lives for the call.
                Some(each) => unsafe { each(user, batch.as_ptr(), batch.len()) == 0 },
                None => imported_batch(user, batch),
            };
            if !go && let Some(table) = &table {
                table.stopped.store(true, Ordering::Relaxed);
            }
            go
        };
        match reader::run(&reader.schema, &reader.plan, host, &mut give) {
            Ok(failed) => {
                reader.state = State::Ended { failed };
                OK
            }
            Err(failure) => refuse(failure),
        }
    })
}

#[cfg(target_family = "wasm")]
fn imported_host(user: *mut c_void) -> Option<Arc<dyn Host>> {
    Some(Arc::new(abi::imported::ImportHost { user }))
}

#[cfg(not(target_family = "wasm"))]
fn imported_host(_: *mut c_void) -> Option<Arc<dyn Host>> {
    None
}

#[cfg(target_family = "wasm")]
fn imported_batch(user: *mut c_void, batch: &[u8]) -> bool {
    abi::imported::give(user, batch)
}

/// Without a batch function a native reading's batches go nowhere.
#[cfg(not(target_family = "wasm"))]
fn imported_batch(_: *mut c_void, _: &[u8]) -> bool {
    true
}

#[cfg_attr(target_family = "wasm", allow(dead_code))]
const STEP_BATCH: i32 = 1;
#[cfg_attr(target_family = "wasm", allow(dead_code))]
const STEP_NEED: i32 = 2;
#[cfg_attr(target_family = "wasm", allow(dead_code))]
const STEP_DONE: i32 = 3;
const STEP_ERROR: i32 = 4;

#[cfg(not(target_family = "wasm"))]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn kdlith_step(
    reader: *mut KReader,
    bytes: *mut *const u8,
    len: *mut usize,
) -> i32 {
    use reader::stepping::{Event, Stepper};
    let mut step = STEP_ERROR;
    let status = guarded(|| {
        if reader.is_null() {
            return fail(ERR_ARGUMENT, "no reader");
        }
        // SAFETY: a live handle, used by one thread at a time.
        let reader = unsafe { &mut *reader };
        if let State::Ready = reader.state {
            match Stepper::start(Arc::clone(&reader.schema), std::mem::take(&mut reader.plan)) {
                Ok(stepper) => reader.state = State::Stepping(stepper),
                Err(failure) => {
                    reader.state = State::Broken;
                    return refuse(failure);
                }
            }
        }
        let State::Stepping(stepper) = &mut reader.state else {
            return fail(ERR_STATE, "the reading has ended");
        };
        if stepper.waiting {
            return fail(
                ERR_STATE,
                "the last step's request waits for kdlith_reader_answer",
            );
        }
        let spent = std::mem::take(&mut reader.step);
        let status = match stepper.next(spent) {
            Event::Batch(batch) => {
                reader.step = batch;
                step = STEP_BATCH;
                OK
            }
            Event::Need(request) => {
                reader.step = request;
                step = STEP_NEED;
                OK
            }
            Event::Done(failed) => {
                reader.state = State::Ended { failed };
                step = STEP_DONE;
                OK
            }
            Event::Error(failure) => {
                reader.state = State::Broken;
                refuse(failure)
            }
        };
        // SAFETY: the host passes writable pointers or null; the bytes
        // live until its next call on the reader.
        unsafe {
            put(bytes, reader.step.as_ptr());
            put(
                len,
                if step == STEP_DONE {
                    0
                } else {
                    reader.step.len()
                },
            );
        }
        status
    });
    if status == OK { step } else { STEP_ERROR }
}

/// The pause/resume form needs a thread the WebAssembly reactor does
/// not have: a WebAssembly host answers synchronously, through its
/// imports.
#[cfg(target_family = "wasm")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn kdlith_step(
    _reader: *mut KReader,
    _bytes: *mut *const u8,
    _len: *mut usize,
) -> i32 {
    clear();
    fail(
        error::ERR_UNSUPPORTED,
        "the WebAssembly core reads in the synchronous form only",
    );
    STEP_ERROR
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn kdlith_reader_answer(
    reader: *mut KReader,
    status: i32,
    bytes_ptr: *const u8,
    len: usize,
) -> i32 {
    guarded(|| {
        if reader.is_null() {
            return fail(ERR_ARGUMENT, "no reader");
        }
        // SAFETY: a live handle, used by one thread at a time.
        let _reader = unsafe { &mut *reader };
        // SAFETY: the host's bytes, valid for the call.
        let _body = unsafe { bytes(bytes_ptr, len) };
        let _ = status;
        #[cfg(not(target_family = "wasm"))]
        if let State::Stepping(stepper) = &mut _reader.state
            && stepper.waiting
        {
            let answer = proto::Answer {
                status,
                body: _body.to_vec(),
            };
            if stepper.answer(answer) {
                return OK;
            }
            _reader.state = State::Broken;
            return fail(error::ERR_CANCELLED, "the reading ended before the answer");
        }
        fail(ERR_STATE, "no request waits for an answer")
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn kdlith_reader_failed(reader: *const KReader) -> i32 {
    if reader.is_null() {
        return -1;
    }
    // SAFETY: a live handle.
    match &unsafe { &*reader }.state {
        State::Ended { failed } => i32::from(*failed),
        _ => -1,
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn kdlith_reader_free(reader: *mut KReader) {
    if !reader.is_null() {
        // SAFETY: a handle kdlith_reader_new made, freed once. Dropping a
        // stepper closes its channels: the reading's pending request is
        // answered with an error and its thread runs out on its own.
        drop(unsafe { Box::from_raw(reader) });
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn kdlith_answer_bytes(
    answer: *mut Answer,
    bytes_ptr: *const u8,
    len: usize,
) -> i32 {
    guarded(|| {
        if answer.is_null() {
            return fail(ERR_ARGUMENT, "no answer");
        }
        // SAFETY: the answer the core passed to the host function now
        // running; the bytes are the host's, valid for the call.
        let answer = unsafe { &mut *answer };
        if answer.set {
            return fail(ERR_STATE, "the answer is already set");
        }
        // SAFETY: as above.
        answer.body = unsafe { bytes(bytes_ptr, len) }.to_vec();
        answer.set = true;
        OK
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn kdlith_alloc(len: usize) -> *mut u8 {
    let mut buf = Vec::<u8>::with_capacity(len.max(1));
    let ptr = buf.as_mut_ptr();
    std::mem::forget(buf);
    ptr
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn kdlith_dealloc(ptr: *mut u8, len: usize) {
    if !ptr.is_null() {
        // SAFETY: a buffer kdlith_alloc made with this length.
        drop(unsafe { Vec::from_raw_parts(ptr, 0, len.max(1)) });
    }
}
