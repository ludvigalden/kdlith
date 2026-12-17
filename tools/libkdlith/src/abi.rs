//! The structures of `kdlith.h`, laid out as C lays them out, and the
//! reading of what a host passes through them.

use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::error::{ERR_ARGUMENT, ERR_CALLBACK};
use crate::host::Host;
use crate::proto::{self, Answer};

pub(crate) const ABI_VERSION: u32 = 1;
pub(crate) const CALLBACKS_VERSION: u32 = 1;

#[repr(C)]
#[derive(Clone, Copy)]
pub struct KStr {
    pub ptr: *const u8,
    pub len: usize,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct KPair {
    pub name: KStr,
    pub value: KStr,
}

/// What a synchronous callback writes its answer into.
#[derive(Default)]
pub struct KAnswer {
    pub(crate) body: Vec<u8>,
    pub(crate) set: bool,
}

pub(crate) type HostFn =
    Option<unsafe extern "C" fn(*mut c_void, *const u8, usize, *mut KAnswer) -> i32>;

#[repr(C)]
#[derive(Clone, Copy)]
pub struct KCallbacks {
    pub version: u32,
    pub size: u32,
    pub user: *mut c_void,
    pub locate: HostFn,
    pub read: HostFn,
    pub stat: HostFn,
    pub list: HostFn,
    pub handler: HostFn,
    pub value: HostFn,
    pub contributions: HostFn,
}

#[repr(C)]
pub struct KSchemaOptions {
    pub abi: u32,
    pub size: u32,
    pub flags: u32,
    pub reserved: u32,
    pub name: KStr,
    pub text: KStr,
    pub imports: *const KPair,
    pub imports_len: usize,
    pub path: KStr,
    pub digest: u64,
    pub handlers: *const KStr,
    pub handlers_len: usize,
    pub resolver: KStr,
    pub cache_dir: KStr,
    pub callbacks: *const KCallbacks,
    pub entries: *const KStr,
    pub entries_len: usize,
    pub sources: *const KPair,
    pub sources_len: usize,
}

#[repr(C)]
pub struct KReadOptions {
    pub abi: u32,
    pub size: u32,
    pub wire: u32,
    pub scope: u32,
    pub flags: u32,
    pub batch_bytes: u32,
    pub profiles: *const KStr,
    pub profiles_len: usize,
    pub root: KStr,
    pub sources: *const KPair,
    pub sources_len: usize,
}

/// An entry document held in memory, and the place it takes: a file of
/// `dir` in the named source `source`, or in the local source (the
/// reading's root, else the process's directory) when `source` is
/// empty.
#[repr(C)]
pub struct KSourceOptions {
    pub abi: u32,
    pub size: u32,
    pub name: KStr,
    pub text: KStr,
    pub source: KStr,
    pub dir: KStr,
}

/// A string the host passed, read as UTF-8; null with length 0 is
/// empty.
///
/// # Safety
/// `s.ptr` must point at `s.len` readable bytes that live for `'a`.
pub(crate) unsafe fn text<'a>(s: KStr, what: &str) -> Result<&'a str, (i32, String)> {
    if s.len == 0 {
        return Ok("");
    }
    if s.ptr.is_null() {
        return Err((ERR_ARGUMENT, format!("{what} is null with a length")));
    }
    // SAFETY: the caller promises `len` readable bytes at `ptr`.
    let bytes = unsafe { std::slice::from_raw_parts(s.ptr, s.len) };
    std::str::from_utf8(bytes).map_err(|_| (ERR_ARGUMENT, format!("{what} is not UTF-8")))
}

/// A list the host passed as a pointer and a count.
///
/// # Safety
/// `ptr` must point at `len` readable elements that live for `'a`.
pub(crate) unsafe fn list<'a, T>(
    ptr: *const T,
    len: usize,
    what: &str,
) -> Result<&'a [T], (i32, String)> {
    if len == 0 {
        return Ok(&[]);
    }
    if ptr.is_null() {
        return Err((ERR_ARGUMENT, format!("{what} is null with a length")));
    }
    // SAFETY: the caller promises `len` elements at `ptr`.
    Ok(unsafe { std::slice::from_raw_parts(ptr, len) })
}

/// The bytes at `ptr`, `len` long; null with length 0 is empty.
///
/// # Safety
/// `ptr` must point at `len` readable bytes.
pub(crate) unsafe fn bytes<'a>(ptr: *const u8, len: usize) -> &'a [u8] {
    if len == 0 || ptr.is_null() {
        return &[];
    }
    // SAFETY: the caller promises `len` readable bytes at `ptr`.
    unsafe { std::slice::from_raw_parts(ptr, len) }
}

/// The synchronous callback table, copied, as a host. Its functions run
/// on the thread that called into the core, during the call: a reading
/// with callbacks binds on one thread.
pub(crate) struct CallbackHost {
    table: KCallbacks,
    /// Set once the host stopped the reading: nothing more is asked.
    pub(crate) stopped: AtomicBool,
}

// SAFETY: the table's functions and user pointer are only ever called
// on the thread that passed them, during its own call into the core
// (the reading runs on that thread, on one thread); the host promises
// they are valid for that call.
unsafe impl Send for CallbackHost {}
// SAFETY: as above; no two threads call through the table at once.
unsafe impl Sync for CallbackHost {}

impl CallbackHost {
    /// The table `table` points at, checked.
    ///
    /// # Safety
    /// `table`, when not null, must point at a `kdlith_callbacks` of at
    /// least the size it states.
    pub(crate) unsafe fn new(table: *const KCallbacks) -> Result<Option<Self>, (i32, String)> {
        if table.is_null() {
            return Ok(None);
        }
        // SAFETY: not null; the caller promises a readable table. The
        // version and size are read first, then the table only when the
        // size covers it.
        let head = unsafe { std::ptr::read_unaligned(table.cast::<[u32; 2]>()) };
        if head[0] != CALLBACKS_VERSION {
            return Err((
                ERR_CALLBACK,
                format!(
                    "the callback table is kdlith-callbacks/{}, the core speaks kdlith-callbacks/{CALLBACKS_VERSION}",
                    head[0]
                ),
            ));
        }
        if (head[1] as usize) < std::mem::size_of::<KCallbacks>() {
            return Err((
                ERR_CALLBACK,
                "the callback table is smaller than kdlith_callbacks".to_owned(),
            ));
        }
        // SAFETY: the stated size covers the whole table.
        let table = unsafe { *table };
        Ok(Some(Self {
            table,
            stopped: AtomicBool::new(false),
        }))
    }

    fn function(&self, kind: u32) -> HostFn {
        match kind {
            proto::LOCATE => self.table.locate,
            proto::READ => self.table.read,
            proto::STAT => self.table.stat,
            proto::LIST => self.table.list,
            proto::HANDLER => self.table.handler,
            proto::VALUE => self.table.value,
            proto::CONTRIBUTIONS => self.table.contributions,
            _ => None,
        }
    }
}

impl Host for CallbackHost {
    fn ask(&self, kind: u32, payload: &[u8]) -> Answer {
        if self.stopped.load(Ordering::Relaxed) {
            return Answer::error("the reading was stopped");
        }
        let Some(function) = self.function(kind) else {
            if kind == proto::LOCATE {
                // No LOCATE: the path as it was given.
                return Answer {
                    status: proto::ANSWER_OK,
                    body: payload.to_vec(),
                };
            }
            return Answer::error(format!(
                "the callback table has no function for request {kind}"
            ));
        };
        let mut answer = KAnswer::default();
        // SAFETY: the host gave this function for this request kind;
        // the payload and the answer live for the call.
        let status = unsafe {
            function(
                self.table.user,
                payload.as_ptr(),
                payload.len(),
                &mut answer,
            )
        };
        Answer {
            status,
            body: answer.body,
        }
    }
}

/// The WebAssembly host's imports: `kdlith_host.request` answers every
/// request, `kdlith_host.batch` receives every batch, when the host
/// passes no callback table and no batch function.
#[cfg(target_family = "wasm")]
pub(crate) mod imported {
    use std::ffi::c_void;

    use super::KAnswer;
    use crate::host::Host;
    use crate::proto::Answer;

    // The answer is opaque to the host: it only passes the pointer back
    // to `kdlith_answer_bytes`.
    #[allow(improper_ctypes)]
    #[link(wasm_import_module = "kdlith_host")]
    unsafe extern "C" {
        fn request(
            user: *mut c_void,
            kind: u32,
            payload: *const u8,
            len: usize,
            answer: *mut KAnswer,
        ) -> i32;
        fn batch(user: *mut c_void, bytes: *const u8, len: usize) -> i32;
    }

    pub(crate) struct ImportHost {
        pub(crate) user: *mut c_void,
    }

    // SAFETY: a WebAssembly reactor without threads has one thread.
    unsafe impl Send for ImportHost {}
    // SAFETY: as above.
    unsafe impl Sync for ImportHost {}

    impl Host for ImportHost {
        fn ask(&self, kind: u32, payload: &[u8]) -> Answer {
            let mut answer = KAnswer::default();
            // SAFETY: the import is the host's; the payload and the
            // answer live for the call.
            let status = unsafe {
                request(
                    self.user,
                    kind,
                    payload.as_ptr(),
                    payload.len(),
                    &mut answer,
                )
            };
            Answer {
                status,
                body: answer.body,
            }
        }
    }

    /// Hand a batch to the host's import; `false` stops the reading.
    pub(crate) fn give(user: *mut c_void, bytes: &[u8]) -> bool {
        // SAFETY: the import is the host's; the bytes live for the call.
        unsafe { batch(user, bytes.as_ptr(), bytes.len()) == 0 }
    }
}
