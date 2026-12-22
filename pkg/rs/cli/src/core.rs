//! `kdlith core path`: where the reading core library (libkdlith) this
//! kdlith was shipped with lives. A crate generated for the shared
//! backend loads the library at run time; a packager or a host asks
//! this verb where it is. The library is the one beside the running
//! binary, its links resolved, and it is reported only once it loads
//! and speaks this kdlith's `kdlith-abi` version.

use kdlith_diagnostic::registry::{lookup, render};
use kdlith_diagnostic::{DiagnosticRecord, ExitStatus};
use kdlith_shared::{ABI_VERSION, Core, LIBRARY, beside_executable};

use crate::report::{report, say};

const UNAVAILABLE: &str = "KDLITH-CLI005";

/// Print the library's absolute path on stdout.
pub(crate) fn path() -> ExitStatus {
    let Some(path) = beside_executable() else {
        return unavailable(LIBRARY, "the running executable has no path");
    };
    let shown = path.display().to_string();
    if !path.is_file() {
        return unavailable(&shown, "no such file beside the kdlith binary");
    }
    let core = match Core::open(&path) {
        Ok(core) => core,
        Err(error) => return unavailable(&shown, &error.message),
    };
    let abi = core.abi_version();
    if abi != ABI_VERSION {
        return unavailable(
            &shown,
            &format!("it speaks kdlith-abi/{abi}, this kdlith kdlith-abi/{ABI_VERSION}"),
        );
    }
    say!("{shown}");
    ExitStatus::Success
}

fn unavailable(path: &str, reason: &str) -> ExitStatus {
    let definition = lookup(UNAVAILABLE).expect("the core code is registered");
    let record = DiagnosticRecord::from_code(UNAVAILABLE)
        .expect("the core code is live")
        .with_message(render(definition.message_template, &[path, reason]));
    report(&record)
}
