//! The WASI command: the kdlith CLI built without code generation and
//! the threaded `fmt` path, the same front end as `tools/kdlith`.

use std::process::ExitCode;

fn main() -> ExitCode {
    kdlith_cli::run().into()
}
