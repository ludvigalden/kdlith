//! `kdlith.h` as Rust sees it: the structures laid out as C lays them
//! out, and the table of the library's functions, looked up once.

use std::ffi::{c_char, c_void};

use crate::load::Library;

/// The `kdlith-abi` version this runtime speaks.
pub const ABI_VERSION: u32 = 1;
/// The `kdlith-callbacks` version this runtime speaks.
pub const CALLBACKS_VERSION: u32 = 1;

#[repr(C)]
#[derive(Clone, Copy)]
pub(crate) struct KStr {
    pub(crate) ptr: *const u8,
    pub(crate) len: usize,
}

impl KStr {
    pub(crate) fn of(text: &str) -> Self {
        Self {
            ptr: text.as_ptr(),
            len: text.len(),
        }
    }

    pub(crate) const EMPTY: Self = Self {
        ptr: std::ptr::null(),
        len: 0,
    };
}

#[repr(C)]
#[derive(Clone, Copy)]
pub(crate) struct KPair {
    pub(crate) name: KStr,
    pub(crate) value: KStr,
}

/// `kdlith_answer`, opaque.
#[repr(C)]
pub(crate) struct KAnswer {
    _opaque: [u8; 0],
}

pub(crate) type HostFn =
    Option<unsafe extern "C" fn(*mut c_void, *const u8, usize, *mut KAnswer) -> i32>;

#[repr(C)]
pub(crate) struct KCallbacks {
    pub(crate) version: u32,
    pub(crate) size: u32,
    pub(crate) user: *mut c_void,
    pub(crate) members: [HostFn; 7],
}

#[repr(C)]
pub(crate) struct KSchemaOptions {
    pub(crate) abi: u32,
    pub(crate) size: u32,
    pub(crate) flags: u32,
    pub(crate) reserved: u32,
    pub(crate) name: KStr,
    pub(crate) text: KStr,
    pub(crate) imports: *const KPair,
    pub(crate) imports_len: usize,
    pub(crate) path: KStr,
    pub(crate) digest: u64,
    pub(crate) handlers: *const KStr,
    pub(crate) handlers_len: usize,
    pub(crate) resolver: KStr,
    pub(crate) cache_dir: KStr,
    pub(crate) callbacks: *const KCallbacks,
    pub(crate) entries: *const KStr,
    pub(crate) entries_len: usize,
    pub(crate) sources: *const KPair,
    pub(crate) sources_len: usize,
}

#[repr(C)]
pub(crate) struct KReadOptions {
    pub(crate) abi: u32,
    pub(crate) size: u32,
    pub(crate) wire: u32,
    pub(crate) scope: u32,
    pub(crate) flags: u32,
    pub(crate) batch_bytes: u32,
    pub(crate) profiles: *const KStr,
    pub(crate) profiles_len: usize,
    pub(crate) root: KStr,
    pub(crate) sources: *const KPair,
    pub(crate) sources_len: usize,
}

/// `kdlith_source_options`: an entry held in memory and its place.
#[repr(C)]
pub(crate) struct KSourceOptions {
    pub(crate) abi: u32,
    pub(crate) size: u32,
    pub(crate) name: KStr,
    pub(crate) text: KStr,
    pub(crate) source: KStr,
    pub(crate) dir: KStr,
}

/// `kdlith_schema` and `kdlith_reader`, opaque.
#[repr(C)]
pub(crate) struct KSchema {
    _opaque: [u8; 0],
}
#[repr(C)]
pub(crate) struct KReader {
    _opaque: [u8; 0],
}

pub(crate) type BatchFn = Option<unsafe extern "C" fn(*mut c_void, *const u8, usize) -> i32>;

/// Every function of `kdlith.h`.
#[derive(Clone, Copy)]
#[allow(clippy::type_complexity)]
pub(crate) struct Api {
    pub(crate) abi_version: unsafe extern "C" fn() -> u32,
    pub(crate) version: unsafe extern "C" fn() -> *const c_char,
    pub(crate) last_error: unsafe extern "C" fn(*mut *const u8, *mut usize) -> i32,
    pub(crate) last_diagnostics: unsafe extern "C" fn(*mut *const u8, *mut usize) -> i32,
    pub(crate) schema_open: unsafe extern "C" fn(*const KSchemaOptions, *mut *mut KSchema) -> i32,
    pub(crate) schema_digest: unsafe extern "C" fn(*const KSchema) -> u64,
    pub(crate) schema_layout:
        unsafe extern "C" fn(*const KSchema, *mut *const u8, *mut usize) -> i32,
    pub(crate) schema_free: unsafe extern "C" fn(*mut KSchema),
    pub(crate) reader_new:
        unsafe extern "C" fn(*const KSchema, *const KReadOptions, *mut *mut KReader) -> i32,
    pub(crate) reader_add_path: unsafe extern "C" fn(*mut KReader, *const c_char, usize) -> i32,
    pub(crate) reader_add_source:
        unsafe extern "C" fn(*mut KReader, *const c_char, usize, *const c_char, usize) -> i32,
    /// `kdlith_reader_add_source_in`, which a library before it lacks.
    pub(crate) reader_add_source_in:
        Option<unsafe extern "C" fn(*mut KReader, *const KSourceOptions) -> i32>,
    pub(crate) read:
        unsafe extern "C" fn(*mut KReader, *const KCallbacks, BatchFn, *mut c_void) -> i32,
    pub(crate) step: unsafe extern "C" fn(*mut KReader, *mut *const u8, *mut usize) -> i32,
    pub(crate) answer: unsafe extern "C" fn(*mut KReader, i32, *const u8, usize) -> i32,
    pub(crate) reader_failed: unsafe extern "C" fn(*const KReader) -> i32,
    pub(crate) reader_free: unsafe extern "C" fn(*mut KReader),
    pub(crate) answer_bytes: unsafe extern "C" fn(*mut KAnswer, *const u8, usize) -> i32,
}

macro_rules! resolve {
    ($library:expr, optional { $($optional:ident = $optional_name:literal),* $(,)? },
     $($field:ident = $name:literal),* $(,)?) => {
        Api {
            $($field: {
                let address = $library.symbol($name)?;
                // SAFETY: the library exports `$name` with the signature
                // kdlith.h declares, which the field's type spells.
                unsafe { function(address) }
            },)*
            $($optional: match $library.symbol($optional_name) {
                // SAFETY: as above, for a function a library may lack.
                Ok(address) => Some(unsafe { function(address) }),
                Err(_) => None,
            },)*
        }
    };
}

/// The function at `address`, as the type `F` spells it.
///
/// # Safety
/// `F` must be a function pointer type matching the function's
/// signature.
unsafe fn function<F: Copy>(address: *const c_void) -> F {
    assert_eq!(size_of::<F>(), size_of::<*const c_void>());
    // SAFETY: as the caller promises; the sizes match.
    unsafe { std::mem::transmute_copy(&address) }
}

impl Api {
    /// The library's functions, every one of them required but those
    /// a later minor addition brought.
    pub(crate) fn resolve(library: Library) -> Result<Self, String> {
        Ok(resolve!(
            library,
            optional {
                reader_add_source_in = "kdlith_reader_add_source_in",
            },
            abi_version = "kdlith_abi_version",
            version = "kdlith_version",
            last_error = "kdlith_last_error",
            last_diagnostics = "kdlith_last_diagnostics",
            schema_open = "kdlith_schema_open",
            schema_digest = "kdlith_schema_digest",
            schema_layout = "kdlith_schema_layout",
            schema_free = "kdlith_schema_free",
            reader_new = "kdlith_reader_new",
            reader_add_path = "kdlith_reader_add_path",
            reader_add_source = "kdlith_reader_add_source",
            read = "kdlith_read",
            step = "kdlith_step",
            answer = "kdlith_reader_answer",
            reader_failed = "kdlith_reader_failed",
            reader_free = "kdlith_reader_free",
            answer_bytes = "kdlith_answer_bytes",
        ))
    }
}
