//! The core behind the C ABI: loading it, opening a schema, and reading
//! in either callback form.

use std::ffi::{CStr, c_void};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use kdlith_typed::wire::{Batch, Cursor, WireSchema, kind};

use crate::ffi::{
    ABI_VERSION, Api, CALLBACKS_VERSION, HostFn, KAnswer, KCallbacks, KPair, KReadOptions, KReader,
    KSchema, KSchemaOptions, KSourceOptions, KStr,
};
use crate::load::{self, Found, Library};

/// The statuses of `kdlith.h`, and this runtime's own below zero.
pub mod status {
    pub const OK: i32 = 0;
    pub const ABI: i32 = 1;
    pub const ARGUMENT: i32 = 2;
    pub const SCHEMA: i32 = 3;
    pub const DIGEST: i32 = 4;
    pub const READ: i32 = 5;
    pub const HOST: i32 = 6;
    pub const STATE: i32 = 7;
    pub const CALLBACK: i32 = 8;
    pub const CANCELLED: i32 = 9;
    pub const INTERNAL: i32 = 10;
    pub const UNSUPPORTED: i32 = 11;
    /// The library could not be found, loaded, or speaks another ABI.
    pub const LOAD: i32 = -1;
    /// A batch the core gave could not be typed.
    pub const DECODE: i32 = -2;
}

/// The request kinds of `kdlith-callbacks/1`.
pub mod request {
    pub const LOCATE: u32 = 1;
    pub const READ: u32 = 2;
    pub const STAT: u32 = 3;
    pub const LIST: u32 = 4;
    pub const HANDLER: u32 = 5;
    pub const VALUE: u32 = 6;
    pub const CONTRIBUTIONS: u32 = 7;
}

/// The answer statuses of `kdlith-callbacks/1`.
pub mod answer {
    pub const OK: i32 = 0;
    pub const NOT_FOUND: i32 = 1;
    pub const ERROR: i32 = 2;
    /// A host whose files have a root of their own: a link leads out of
    /// it (LOCATE, READ, STAT, LIST); the reading refuses the path as
    /// leaving its tree.
    pub const OUTSIDE: i32 = 3;
}

/// Why a call into the core failed: its status, its message and, for a
/// schema that did not compile, its diagnostics as one wire batch.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Error {
    pub status: i32,
    pub message: String,
    pub diagnostics: Vec<u8>,
}

impl Error {
    pub(crate) fn new(status: i32, message: impl Into<String>) -> Self {
        Self {
            status,
            message: message.into(),
            diagnostics: Vec::new(),
        }
    }

    /// The diagnostics' JSON records, in order.
    pub fn records(&self) -> Vec<serde_json::Value> {
        diagnostics_of(&self.diagnostics)
    }
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for Error {}

/// Every diagnostic item of `bytes`, batches of any digest, as the JSON
/// records they carry.
pub fn diagnostics_of(bytes: &[u8]) -> Vec<serde_json::Value> {
    let mut records = Vec::new();
    let mut rest = bytes;
    while let Ok((batch, tail)) = Batch::split(rest) {
        for (item, body) in batch.items().flatten() {
            if item == kind::DIAGNOSTIC
                && let Ok(text) = Cursor::new(body).str()
                && let Ok(record) = serde_json::from_str(text)
            {
                records.push(record);
            }
        }
        if tail.is_empty() {
            break;
        }
        rest = tail;
    }
    records
}

/// libkdlith, loaded, its ABI version checked.
#[derive(Clone, Copy)]
pub struct Core {
    api: Api,
    library: Library,
}

static LOADED: OnceLock<Result<Core, Error>> = OnceLock::new();

impl Core {
    /// The core this process reads through, loaded once: the library
    /// `KDLITH_CORE` names, else the one beside the executable, else the
    /// one the platform loader finds by name (see [`crate::LIBRARY`]).
    pub fn load() -> Result<&'static Core, Error> {
        LOADED
            .get_or_init(|| match load::find() {
                Found::File(path) => Self::load_file(&path),
                Found::Loader => Self::open_named(),
            })
            .as_ref()
            .map_err(Clone::clone)
    }

    /// The core in the library file at `path`. A library once loaded
    /// stays loaded for the life of the process.
    pub fn open(path: &Path) -> Result<&'static Core, Error> {
        Self::load_file(path).map(|core| &*Box::leak(Box::new(core)))
    }

    fn load_file(path: &Path) -> Result<Core, Error> {
        let library = Library::open(Some(path))
            .map_err(|reason| Error::new(status::LOAD, format!("{}: {reason}", path.display())))?;
        Self::check(library)
    }

    fn open_named() -> Result<Core, Error> {
        let library = Library::open(None).map_err(|reason| {
            Error::new(
                status::LOAD,
                format!(
                    "{} was not found: set {} to its path, or put it beside the executable ({reason})",
                    load::LIBRARY,
                    load::CORE_ENV
                ),
            )
        })?;
        Self::check(library)
    }

    fn check(library: Library) -> Result<Core, Error> {
        let api = Api::resolve(library).map_err(|reason| Error::new(status::LOAD, reason))?;
        // SAFETY: a function the library exports, taking nothing.
        let abi = unsafe { (api.abi_version)() };
        if abi != ABI_VERSION {
            return Err(Error::new(
                status::ABI,
                format!("the core speaks kdlith-abi/{abi}, this runtime kdlith-abi/{ABI_VERSION}"),
            ));
        }
        Ok(Core { api, library })
    }

    /// The address of the library's export `name`, for a host that
    /// calls one this runtime does not wrap (a test of the ABI itself).
    #[doc(hidden)]
    pub fn symbol(&self, name: &str) -> Option<*const c_void> {
        self.library.symbol(name).ok()
    }

    /// The `kdlith-abi` version the library implements.
    pub fn abi_version(&self) -> u32 {
        // SAFETY: a function the library exports, taking nothing.
        unsafe { (self.api.abi_version)() }
    }

    /// The library's kdlith version.
    pub fn version(&self) -> String {
        // SAFETY: a static NUL-terminated string.
        unsafe { CStr::from_ptr((self.api.version)()) }
            .to_string_lossy()
            .into_owned()
    }

    /// The file the library was loaded from, as the platform loader
    /// reports it.
    pub fn path(&self) -> Option<PathBuf> {
        load::file_of(self.api.abi_version as *const c_void)
    }

    /// The last failure on this thread, as the core holds it.
    fn last(&self) -> Error {
        let mut message: *const u8 = std::ptr::null();
        let mut len = 0usize;
        let mut batch: *const u8 = std::ptr::null();
        let mut batch_len = 0usize;
        // SAFETY: writable out pointers; the bytes are borrowed until the
        // next call on this thread and copied at once.
        unsafe {
            let status = (self.api.last_error)(&mut message, &mut len);
            (self.api.last_diagnostics)(&mut batch, &mut batch_len);
            Error {
                status,
                message: String::from_utf8_lossy(slice(message, len)).into_owned(),
                diagnostics: slice(batch, batch_len).to_vec(),
            }
        }
    }

    /// `status`, read: `Ok` or the last failure.
    fn checked(&self, status: i32) -> Result<(), Error> {
        if status == status::OK {
            Ok(())
        } else {
            let mut error = self.last();
            error.status = status;
            Err(error)
        }
    }

    /// Open a schema: compile it under the canonical meta-schema, or
    /// take it from the cache.
    pub fn schema(&'static self, source: &SchemaSource<'_>) -> Result<Schema, Error> {
        let imports: Vec<KPair> = source
            .imports
            .iter()
            .map(|(name, text)| KPair {
                name: KStr::of(name),
                value: KStr::of(text),
            })
            .collect();
        let handlers: Vec<KStr> = source.handlers.iter().map(|name| KStr::of(name)).collect();
        let entries: Vec<KStr> = source.entries.iter().map(|name| KStr::of(name)).collect();
        let dirs: Vec<String> = source
            .sources
            .iter()
            .map(|(_, dir)| path_text(dir))
            .collect::<Result<_, _>>()?;
        let sources: Vec<KPair> = source
            .sources
            .iter()
            .zip(&dirs)
            .map(|((name, _), dir)| KPair {
                name: KStr::of(name),
                value: KStr::of(dir),
            })
            .collect();
        let path = source.path.map(path_text).transpose()?;
        let cache = source.cache_dir.map(path_text).transpose()?;
        let options = KSchemaOptions {
            abi: ABI_VERSION,
            size: size_of::<KSchemaOptions>() as u32,
            flags: u32::from(source.digest.is_some()),
            reserved: 0,
            name: KStr::of(source.name),
            text: KStr::of(source.text),
            imports: imports.as_ptr(),
            imports_len: imports.len(),
            path: path.as_deref().map_or(KStr::EMPTY, KStr::of),
            digest: source.digest.unwrap_or(0),
            handlers: handlers.as_ptr(),
            handlers_len: handlers.len(),
            resolver: source.resolver.map_or(KStr::EMPTY, KStr::of),
            cache_dir: cache.as_deref().map_or(KStr::EMPTY, KStr::of),
            callbacks: std::ptr::null(),
            entries: entries.as_ptr(),
            entries_len: entries.len(),
            sources: sources.as_ptr(),
            sources_len: sources.len(),
        };
        let mut handle: *mut KSchema = std::ptr::null_mut();
        // SAFETY: the options and everything they point at live for the
        // call; the out pointer is writable.
        self.checked(unsafe { (self.api.schema_open)(&options, &mut handle) })?;
        let mut layout: *const u8 = std::ptr::null();
        let mut len = 0usize;
        // SAFETY: a live handle; the layout lives while it does.
        let status = unsafe { (self.api.schema_layout)(handle, &mut layout, &mut len) };
        let mut schema = Schema {
            core: self,
            handle,
            digest: 0,
            wire: WireSchema::from_parts(0, Vec::new(), Vec::new()),
        };
        self.checked(status)?;
        // SAFETY: borrowed while the handle lives, read at once.
        let bytes = unsafe { slice(layout, len) };
        let wire = WireSchema::from_layout(bytes)
            .map_err(|error| Error::new(status::DECODE, format!("the schema's layout: {error}")))?;
        // SAFETY: a live handle.
        let digest = unsafe { (self.api.schema_digest)(handle) };
        if digest != wire.digest() {
            return Err(Error::new(
                status::DECODE,
                format!(
                    "the schema's layout is for digest {:016x}, the schema's is {digest:016x}",
                    wire.digest()
                ),
            ));
        }
        schema.digest = digest;
        schema.wire = wire;
        Ok(schema)
    }
}

fn path_text(path: &Path) -> Result<String, Error> {
    path.to_str()
        .map(str::to_owned)
        .ok_or_else(|| Error::new(status::ARGUMENT, format!("{}: not UTF-8", path.display())))
}

/// # Safety
/// `ptr` must point at `len` readable bytes, or `len` be 0.
unsafe fn slice<'a>(ptr: *const u8, len: usize) -> &'a [u8] {
    if ptr.is_null() || len == 0 {
        &[]
    } else {
        // SAFETY: as the caller promises.
        unsafe { std::slice::from_raw_parts(ptr, len) }
    }
}

/// What a schema is opened from: its texts (the main one and the others,
/// by the relative names its imports spell, `$NAME/PATH` for a document
/// of the named source NAME) or an entry path, the entry documents after
/// the main one, and the digest the host was generated against.
#[derive(Clone, Copy, Debug, Default)]
pub struct SchemaSource<'a> {
    pub name: &'a str,
    pub text: &'a str,
    pub imports: &'a [(&'a str, &'a str)],
    pub path: Option<&'a Path>,
    /// The entry documents after the main one, in order: with texts,
    /// each by its name among `imports`; with a path, each a path.
    pub entries: &'a [&'a str],
    /// With a path: the named sources `$NAME/` import locations
    /// address, each a name and its directory.
    pub sources: &'a [(&'a str, &'a Path)],
    pub digest: Option<u64>,
    pub handlers: &'a [&'a str],
    pub resolver: Option<&'a str>,
    pub cache_dir: Option<&'a Path>,
}

/// A compiled schema in the core, freed on drop.
pub struct Schema {
    core: &'static Core,
    handle: *mut KSchema,
    digest: u64,
    wire: WireSchema,
}

// SAFETY: kdlith.h: a schema handle may be shared by readers on several
// threads; its layout is read-only.
unsafe impl Send for Schema {}
// SAFETY: as above.
unsafe impl Sync for Schema {}

impl Drop for Schema {
    fn drop(&mut self) {
        if !self.handle.is_null() {
            // SAFETY: a live handle, freed once.
            unsafe { (self.core.api.schema_free)(self.handle) };
        }
    }
}

impl Schema {
    pub fn digest(&self) -> u64 {
        self.digest
    }

    /// The schema's wire tables, read from its layout.
    pub fn wire(&self) -> &WireSchema {
        &self.wire
    }

    pub fn core(&self) -> &'static Core {
        self.core
    }

    /// A reader under the schema.
    pub fn reader(&self, options: &ReadOptions) -> Result<Reader<'_>, Error> {
        let api = &self.core.api;
        let profiles: Vec<KStr> = options.profiles.iter().map(|p| KStr::of(p)).collect();
        let root = options.root.as_deref().map(path_text).transpose()?;
        let mut sources = Vec::with_capacity(options.sources.len());
        for (name, dir) in &options.sources {
            sources.push((name.as_str(), path_text(dir)?));
        }
        let pairs: Vec<KPair> = sources
            .iter()
            .map(|(name, dir)| KPair {
                name: KStr::of(name),
                value: KStr::of(dir),
            })
            .collect();
        let raw = KReadOptions {
            abi: ABI_VERSION,
            size: size_of::<KReadOptions>() as u32,
            wire: options.wire,
            scope: options.scope,
            flags: options.flags,
            batch_bytes: options.batch_bytes,
            profiles: profiles.as_ptr(),
            profiles_len: profiles.len(),
            root: root.as_deref().map_or(KStr::EMPTY, KStr::of),
            sources: pairs.as_ptr(),
            sources_len: pairs.len(),
        };
        let mut handle: *mut KReader = std::ptr::null_mut();
        // SAFETY: a live schema; the options live for the call.
        self.core
            .checked(unsafe { (api.reader_new)(self.handle, &raw, &mut handle) })?;
        Ok(Reader {
            schema: self,
            handle,
        })
    }
}

/// How a reading writes its batches and what it asks the host.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ReadOptions {
    /// `KDLITH_WIRE_*`: [`ReadOptions::SITES`], [`ReadOptions::ORIGINS`],
    /// [`ReadOptions::LINKS`], [`ReadOptions::TEXTS`],
    /// [`ReadOptions::VALUE_SITES`].
    pub wire: u32,
    /// `KDLITH_SCOPE_*`: `0` local, `1` complete.
    pub scope: u32,
    /// `KDLITH_READ_*`: [`ReadOptions::HOST_FS`],
    /// [`ReadOptions::HOST_VALUES`], [`ReadOptions::SECRETS`].
    pub flags: u32,
    /// A batch's size before it is handed over; `0` for the core's.
    pub batch_bytes: u32,
    pub profiles: Vec<String>,
    pub root: Option<PathBuf>,
    pub sources: Vec<(String, PathBuf)>,
}

impl ReadOptions {
    pub const SITES: u32 = 1;
    pub const ORIGINS: u32 = 1 << 1;
    pub const LINKS: u32 = 1 << 8;
    /// Each document item ends with the document's text; decode one with
    /// [`crate::wire::document`] and the batch's flags.
    pub const TEXTS: u32 = 1 << 3;
    /// The values within a value carry their sites too; asks for
    /// [`ReadOptions::SITES`] as well.
    pub const VALUE_SITES: u32 = 1 << 4;
    pub const LOCAL: u32 = 0;
    pub const COMPLETE: u32 = 1;
    pub const HOST_FS: u32 = 1;
    pub const HOST_VALUES: u32 = 1 << 1;
    /// Hand over the values of secret fields; a core that predates it
    /// withholds them.
    pub const SECRETS: u32 = 1 << 2;
}

/// What the host answers a request with.
#[derive(Clone, PartialEq, Eq)]
pub struct Answer {
    /// An [`answer`] status.
    pub status: i32,
    pub body: Vec<u8>,
}

/// The body may hold a secret, so its length is printed.
impl std::fmt::Debug for Answer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Answer")
            .field("status", &self.status)
            .field("body", &format_args!("[{} bytes]", self.body.len()))
            .finish()
    }
}

impl Answer {
    pub fn ok(body: Vec<u8>) -> Self {
        Self {
            status: answer::OK,
            body,
        }
    }

    pub fn not_found() -> Self {
        Self {
            status: answer::NOT_FOUND,
            body: Vec::new(),
        }
    }

    /// A link leads out of the host's files; the reason as UTF-8 text.
    pub fn outside(reason: &str) -> Self {
        Self {
            status: answer::OUTSIDE,
            body: reason.as_bytes().to_vec(),
        }
    }

    /// An error and its reason, as UTF-8 text.
    pub fn error(reason: &str) -> Self {
        Self {
            status: answer::ERROR,
            body: reason.as_bytes().to_vec(),
        }
    }
}

/// What the core does with a request no host serves, as an answer: a
/// LOCATE keeps the path as it was given (`kdlith.h`, a null LOCATE
/// member), anything else fails with its kind named.
pub fn default_answer(kind: u32, payload: &[u8]) -> Answer {
    if kind == request::LOCATE {
        // The payload is the path as a string; so is the answer.
        Answer::ok(payload.to_vec())
    } else {
        Answer::error(&format!("the host answers no request {kind}"))
    }
}

/// The host's side of a reading, in either form: answer each request.
pub trait Host {
    /// Whether the host answers requests of `kind`; the core treats one
    /// it does not as `kdlith.h` says for a null member.
    fn serves(&self, kind: u32) -> bool {
        let _ = kind;
        true
    }

    /// The answer to the request of `kind` whose payload is `payload`.
    fn answer(&mut self, kind: u32, payload: &[u8]) -> Answer;
}

/// What a step of a pause/resume reading yields.
///
/// Its debug form prints a payload, which may hold a secret, as its length.
#[derive(PartialEq, Eq)]
pub enum Step<'r> {
    /// A whole `kdlith-wire/1` batch.
    Batch(&'r [u8]),
    /// A request: answer it with [`Reader::answer`] before the next step.
    Need { kind: u32, payload: &'r [u8] },
    /// The reading ended; `failed` when an error diagnostic was among
    /// its items.
    Done { failed: bool },
}

impl std::fmt::Debug for Step<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Step::Batch(held) => f
                .debug_tuple("Batch")
                .field(&format_args!("[{} bytes]", held.len()))
                .finish(),
            Step::Need { kind, payload } => f
                .debug_struct("Need")
                .field("kind", kind)
                .field("payload", &format_args!("[{} bytes]", payload.len()))
                .finish(),
            Step::Done { failed } => f.debug_struct("Done").field("failed", failed).finish(),
        }
    }
}

/// One reading under a schema, freed on drop (also mid-reading).
pub struct Reader<'s> {
    schema: &'s Schema,
    handle: *mut KReader,
}

// SAFETY: kdlith.h: a reader is used by one thread at a time; moving it
// to another is allowed.
unsafe impl Send for Reader<'_> {}

impl Drop for Reader<'_> {
    fn drop(&mut self) {
        // SAFETY: a live handle, freed once.
        unsafe { (self.schema.core.api.reader_free)(self.handle) };
    }
}

struct Context<'h, 'e> {
    host: Option<&'h mut dyn Host>,
    each: &'e mut dyn FnMut(&[u8]) -> bool,
    answer_bytes: unsafe extern "C" fn(*mut KAnswer, *const u8, usize) -> i32,
}

unsafe extern "C" fn member<const KIND: u32>(
    user: *mut c_void,
    payload: *const u8,
    len: usize,
    answer: *mut KAnswer,
) -> i32 {
    // SAFETY: `user` is the context `read` passed, alive for its call.
    let context = unsafe { &mut *user.cast::<Context<'_, '_>>() };
    // SAFETY: the core's payload, valid for the call.
    let payload = unsafe { slice(payload, len) };
    let given = catch_unwind(AssertUnwindSafe(|| match context.host.as_mut() {
        Some(host) => host.answer(KIND, payload),
        None => Answer::error("no host"),
    }))
    .unwrap_or_else(|_| Answer::error("the host panicked"));
    // SAFETY: the answer the core passed; the body lives for the call.
    unsafe { (context.answer_bytes)(answer, given.body.as_ptr(), given.body.len()) };
    given.status
}

unsafe extern "C" fn batch(user: *mut c_void, bytes: *const u8, len: usize) -> i32 {
    // SAFETY: `user` is the context `read` passed, alive for its call.
    let context = unsafe { &mut *user.cast::<Context<'_, '_>>() };
    // SAFETY: the core's batch, valid for the call.
    let bytes = unsafe { slice(bytes, len) };
    match catch_unwind(AssertUnwindSafe(|| (context.each)(bytes))) {
        Ok(true) => 0,
        _ => 1,
    }
}

const MEMBERS: [unsafe extern "C" fn(*mut c_void, *const u8, usize, *mut KAnswer) -> i32; 7] = [
    member::<{ request::LOCATE }>,
    member::<{ request::READ }>,
    member::<{ request::STAT }>,
    member::<{ request::LIST }>,
    member::<{ request::HANDLER }>,
    member::<{ request::VALUE }>,
    member::<{ request::CONTRIBUTIONS }>,
];

impl Reader<'_> {
    /// Add an entry document by its path.
    pub fn add_path(&mut self, path: &Path) -> Result<(), Error> {
        let text = path_text(path)?;
        // SAFETY: a live reader; the path lives for the call.
        let status = unsafe {
            (self.schema.core.api.reader_add_path)(self.handle, text.as_ptr().cast(), text.len())
        };
        self.schema.core.checked(status)
    }

    /// Add an entry document held in memory, shown as `name`.
    pub fn add_source(&mut self, name: &str, text: &str) -> Result<(), Error> {
        // SAFETY: a live reader; the strings live for the call.
        let status = unsafe {
            (self.schema.core.api.reader_add_source)(
                self.handle,
                name.as_ptr().cast(),
                name.len(),
                text.as_ptr().cast(),
                text.len(),
            )
        };
        self.schema.core.checked(status)
    }

    /// Add an entry document held in memory, shown as `name`, as a file
    /// of `dir` (a relative path; empty for the root) of the named
    /// source `source`, or of the local source (the reading's root, else
    /// the process's directory) when `source` is empty: its relative
    /// imports resolve there. A library without
    /// `kdlith_reader_add_source_in` refuses it
    /// (`status::UNSUPPORTED`).
    pub fn add_source_in(
        &mut self,
        name: &str,
        text: &str,
        source: &str,
        dir: &str,
    ) -> Result<(), Error> {
        let Some(add) = self.schema.core.api.reader_add_source_in else {
            return Err(Error::new(
                status::UNSUPPORTED,
                "the core places no source held in memory: it predates \
                 kdlith_reader_add_source_in",
            ));
        };
        let options = KSourceOptions {
            abi: ABI_VERSION,
            size: u32::try_from(size_of::<KSourceOptions>()).unwrap_or(u32::MAX),
            name: KStr::of(name),
            text: KStr::of(text),
            source: KStr::of(source),
            dir: KStr::of(dir),
        };
        // SAFETY: a live reader; the options and their strings live for
        // the call.
        let status = unsafe { add(self.handle, &options) };
        self.schema.core.checked(status)
    }

    /// The synchronous form: read on this thread, each batch given to
    /// `each` (`false` stops the reading), each request to `host`.
    /// `Ok(true)` when an error diagnostic was among the items.
    pub fn read(
        &mut self,
        host: Option<&mut dyn Host>,
        each: &mut dyn FnMut(&[u8]) -> bool,
    ) -> Result<bool, Error> {
        let api = &self.schema.core.api;
        let mut members: [HostFn; 7] = [None; 7];
        if let Some(host) = &host {
            for (at, slot) in members.iter_mut().enumerate() {
                if host.serves(at as u32 + 1) {
                    *slot = Some(MEMBERS[at]);
                }
            }
        }
        let served = host.is_some();
        let mut context = Context {
            host,
            each,
            answer_bytes: api.answer_bytes,
        };
        let user: *mut c_void = (&raw mut context).cast();
        let table = KCallbacks {
            version: CALLBACKS_VERSION,
            size: size_of::<KCallbacks>() as u32,
            user,
            members,
        };
        let table_ptr = if served {
            &raw const table
        } else {
            std::ptr::null()
        };
        // SAFETY: a live reader; the table and the context live for the
        // call, which runs every callback on this thread.
        let status = unsafe { (api.read)(self.handle, table_ptr, Some(batch), user) };
        self.schema.core.checked(status)?;
        Ok(self.failed() == Some(true))
    }

    /// Read in the pause/resume form, natively the faster: the core
    /// binds the next batch on its own thread while `each` takes this
    /// one. Each request is answered by `host` where it serves the
    /// request's kind, else by [`default_answer`]. A core that has no
    /// pause/resume form (`status::UNSUPPORTED`) is read in the
    /// synchronous form instead. `Ok(true)` when an error diagnostic was
    /// among the items.
    pub fn read_stepping(
        &mut self,
        mut host: Option<&mut dyn Host>,
        each: &mut dyn FnMut(&[u8]) -> bool,
    ) -> Result<bool, Error> {
        let mut first = true;
        loop {
            let need = match self.step() {
                Ok(Step::Batch(batch)) => {
                    if !each(batch) {
                        return Err(Error::new(
                            status::CANCELLED,
                            "the host stopped the reading",
                        ));
                    }
                    None
                }
                Ok(Step::Need { kind, payload }) => Some(match host.as_deref_mut() {
                    Some(host) if host.serves(kind) => host.answer(kind, payload),
                    _ => default_answer(kind, payload),
                }),
                Ok(Step::Done { failed }) => return Ok(failed),
                Err(error) if first && error.status == status::UNSUPPORTED => {
                    return self.read(host, each);
                }
                Err(error) => return Err(error),
            };
            first = false;
            if let Some(answer) = need {
                self.answer(&answer)?;
            }
        }
    }

    /// The pause/resume form: run the reading to its next step.
    pub fn step(&mut self) -> Result<Step<'_>, Error> {
        let mut bytes: *const u8 = std::ptr::null();
        let mut len = 0usize;
        // SAFETY: a live reader; the bytes are borrowed until the next
        // call on it, which `&mut self` holds off.
        let step = unsafe { (self.schema.core.api.step)(self.handle, &mut bytes, &mut len) };
        // SAFETY: as above.
        let bytes = unsafe { slice(bytes, len) };
        match step {
            1 => Ok(Step::Batch(bytes)),
            2 => {
                let mut cursor = Cursor::new(bytes);
                let kind = cursor
                    .u32()
                    .map_err(|error| Error::new(status::DECODE, error.to_string()))?;
                Ok(Step::Need {
                    kind,
                    payload: cursor.rest(),
                })
            }
            3 => Ok(Step::Done {
                failed: self.failed() == Some(true),
            }),
            _ => Err(self.schema.core.last()),
        }
    }

    /// Answer the request the last step returned.
    pub fn answer(&mut self, answer: &Answer) -> Result<(), Error> {
        // SAFETY: a live reader; the body lives for the call (copied).
        let status = unsafe {
            (self.schema.core.api.answer)(
                self.handle,
                answer.status,
                answer.body.as_ptr(),
                answer.body.len(),
            )
        };
        self.schema.core.checked(status)
    }

    /// Whether an error diagnostic was among the items; `None` before
    /// the reading ended.
    pub fn failed(&self) -> Option<bool> {
        // SAFETY: a live reader.
        match unsafe { (self.schema.core.api.reader_failed)(self.handle) } {
            0 => Some(false),
            1 => Some(true),
            _ => None,
        }
    }

    pub fn schema(&self) -> &Schema {
        self.schema
    }
}
