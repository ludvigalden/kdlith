//! Finding and loading libkdlith: the platform's dynamic loader, called
//! directly (`dlopen` and `dlsym`, `LoadLibraryW` and `GetProcAddress`),
//! so the runtime carries no loader crate.
//!
//! A library, once loaded, stays loaded for the life of the process: a
//! pause/resume reading the host freed may still be running out on the
//! core's thread, and unloading under it would pull its code away.

use std::ffi::c_void;
use std::path::{Path, PathBuf};

/// The library's file name on this platform.
#[cfg(target_os = "macos")]
pub const LIBRARY: &str = "libkdlith.dylib";
/// The library's file name on this platform.
#[cfg(windows)]
pub const LIBRARY: &str = "kdlith.dll";
/// The library's file name on this platform.
#[cfg(not(any(target_os = "macos", windows)))]
pub const LIBRARY: &str = "libkdlith.so";

/// The environment variable naming the library file to load, before any
/// other place is looked in.
pub const CORE_ENV: &str = "KDLITH_CORE";

/// A loaded library: its handle, never closed.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Library(*mut c_void);

// SAFETY: a loader handle is a process-wide token, valid on any thread.
unsafe impl Send for Library {}
// SAFETY: as above; looking a symbol up through it is thread-safe.
unsafe impl Sync for Library {}

/// Where a library was found, or why none was.
pub(crate) enum Found {
    /// A file this order names, to load by its path.
    File(PathBuf),
    /// No file: the platform loader looks the name up on its own path.
    Loader,
}

/// The order a library is looked for in: the file `KDLITH_CORE` names
/// when it is set (and nothing else then), else the library beside the
/// running executable (its links resolved), else the name alone, which
/// the platform loader looks up on its own search path
/// (`LD_LIBRARY_PATH`, the executable's run path and the system
/// directories; `DYLD_LIBRARY_PATH` and the like on macOS; `PATH` on
/// Windows).
pub(crate) fn find() -> Found {
    if let Some(path) = std::env::var_os(CORE_ENV).filter(|path| !path.is_empty()) {
        return Found::File(PathBuf::from(path));
    }
    if let Some(beside) = beside_executable()
        && beside.is_file()
    {
        return Found::File(beside);
    }
    Found::Loader
}

/// The library's path beside the running executable, its links resolved.
pub fn beside_executable() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let exe = std::fs::canonicalize(&exe).unwrap_or(exe);
    Some(exe.parent()?.join(LIBRARY))
}

impl Library {
    /// Load the library at `path`, or by name through the platform
    /// loader's own search when `path` is `None`.
    pub(crate) fn open(path: Option<&Path>) -> Result<Self, String> {
        let name = path.map_or_else(|| PathBuf::from(LIBRARY), Path::to_path_buf);
        sys::open(&name).map(Self)
    }

    /// The address of the exported function `name`.
    pub(crate) fn symbol(self, name: &str) -> Result<*const c_void, String> {
        sys::symbol(self.0, name)
    }
}

/// The file the loader took the library holding `probe` from, where it
/// says.
pub(crate) fn file_of(probe: *const c_void) -> Option<PathBuf> {
    sys::file(probe)
}

#[cfg(unix)]
mod sys {
    use std::ffi::{CStr, CString, c_char, c_int, c_void};
    use std::os::unix::ffi::OsStrExt;
    use std::path::{Path, PathBuf};

    const RTLD_NOW: c_int = 2;

    #[repr(C)]
    struct DlInfo {
        fname: *const c_char,
        fbase: *mut c_void,
        sname: *const c_char,
        saddr: *mut c_void,
    }

    unsafe extern "C" {
        fn dlopen(filename: *const c_char, flag: c_int) -> *mut c_void;
        fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
        fn dlerror() -> *const c_char;
        fn dladdr(addr: *const c_void, info: *mut DlInfo) -> c_int;
    }

    fn last_error() -> String {
        // SAFETY: dlerror returns null or a NUL-terminated string valid
        // until the next loader call on this thread; it is copied here.
        let error = unsafe { dlerror() };
        if error.is_null() {
            "the dynamic loader gave no reason".to_owned()
        } else {
            // SAFETY: not null, NUL-terminated.
            unsafe { CStr::from_ptr(error) }
                .to_string_lossy()
                .into_owned()
        }
    }

    pub(super) fn open(path: &Path) -> Result<*mut c_void, String> {
        let name = CString::new(path.as_os_str().as_bytes())
            .map_err(|_| format!("{}: the path holds a NUL byte", path.display()))?;
        // SAFETY: a NUL-terminated path; dlopen runs the library's
        // initialisers, which libkdlith keeps to Rust's own.
        let handle = unsafe { dlopen(name.as_ptr(), RTLD_NOW) };
        if handle.is_null() {
            return Err(last_error());
        }
        Ok(handle)
    }

    pub(super) fn symbol(handle: *mut c_void, name: &str) -> Result<*const c_void, String> {
        let symbol = CString::new(name).map_err(|_| format!("{name}: holds a NUL byte"))?;
        // SAFETY: a handle dlopen returned and a NUL-terminated name.
        let address = unsafe { dlsym(handle, symbol.as_ptr()) };
        if address.is_null() {
            return Err(format!("the library exports no {name}: {}", last_error()));
        }
        Ok(address.cast_const())
    }

    pub(super) fn file(probe: *const c_void) -> Option<PathBuf> {
        let mut info = DlInfo {
            fname: std::ptr::null(),
            fbase: std::ptr::null_mut(),
            sname: std::ptr::null(),
            saddr: std::ptr::null_mut(),
        };
        // SAFETY: `probe` is an address inside a loaded library; dladdr
        // fills `info` and returns nonzero when it found one.
        if unsafe { dladdr(probe, &mut info) } == 0 || info.fname.is_null() {
            return None;
        }
        // SAFETY: not null, NUL-terminated, valid while the library is
        // loaded (for good).
        let name = unsafe { CStr::from_ptr(info.fname) };
        Some(PathBuf::from(std::ffi::OsStr::from_bytes(name.to_bytes())))
    }
}

#[cfg(windows)]
mod sys {
    use std::ffi::{CString, c_void};
    use std::os::windows::ffi::{OsStrExt, OsStringExt};
    use std::path::{Path, PathBuf};

    const GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS: u32 = 0x4;
    const GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT: u32 = 0x2;

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn LoadLibraryW(name: *const u16) -> *mut c_void;
        fn GetProcAddress(module: *mut c_void, name: *const u8) -> *mut c_void;
        fn GetLastError() -> u32;
        fn GetModuleHandleExW(flags: u32, address: *const c_void, module: *mut *mut c_void) -> i32;
        fn GetModuleFileNameW(module: *mut c_void, name: *mut u16, size: u32) -> u32;
    }

    pub(super) fn open(path: &Path) -> Result<*mut c_void, String> {
        let wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
        // SAFETY: a NUL-terminated wide path.
        let handle = unsafe { LoadLibraryW(wide.as_ptr()) };
        if handle.is_null() {
            // SAFETY: reads the calling thread's last error.
            return Err(format!("LoadLibraryW failed with error {}", unsafe {
                GetLastError()
            }));
        }
        Ok(handle)
    }

    pub(super) fn symbol(handle: *mut c_void, name: &str) -> Result<*const c_void, String> {
        let symbol = CString::new(name).map_err(|_| format!("{name}: holds a NUL byte"))?;
        // SAFETY: a module LoadLibraryW returned and a NUL-terminated name.
        let address = unsafe { GetProcAddress(handle, symbol.as_ptr().cast()) };
        if address.is_null() {
            return Err(format!("the library exports no {name}"));
        }
        Ok(address.cast_const())
    }

    pub(super) fn file(probe: *const c_void) -> Option<PathBuf> {
        let mut module = std::ptr::null_mut();
        let flags =
            GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT;
        // SAFETY: `probe` is an address inside a loaded module.
        if unsafe { GetModuleHandleExW(flags, probe, &mut module) } == 0 {
            return None;
        }
        let mut name = vec![0u16; 32 * 1024];
        // SAFETY: the buffer holds `len` wide characters.
        let len = unsafe { GetModuleFileNameW(module, name.as_mut_ptr(), name.len() as u32) };
        if len == 0 {
            return None;
        }
        name.truncate(len as usize);
        Some(PathBuf::from(std::ffi::OsString::from_wide(&name)))
    }
}

/// A target without a dynamic loader (WebAssembly): nothing loads.
#[cfg(not(any(unix, windows)))]
mod sys {
    use std::ffi::c_void;
    use std::path::{Path, PathBuf};

    pub(super) fn open(path: &Path) -> Result<*mut c_void, String> {
        Err(format!(
            "{}: this target has no dynamic loader",
            path.display()
        ))
    }

    pub(super) fn symbol(_: *mut c_void, name: &str) -> Result<*const c_void, String> {
        Err(format!("{name}: this target has no dynamic loader"))
    }

    pub(super) fn file(_: *const c_void) -> Option<PathBuf> {
        None
    }
}
