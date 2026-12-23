//! `kdlith export schema`: the JSON Schema of one declared type, as one
//! pretty-printed document on stdout. The schema loads as every schema
//! verb loads it; the projection itself is the engine's.

use std::ffi::OsString;
use std::io::Write as _;

use clap::Parser;
use kdlith_diagnostic::ExitStatus;
use kdlith_engine::SourceTree;

use crate::report::{fail_on_warnings, report, show_at_most};
use crate::vet::{DataOptions, definition_extensions};
use crate::{ExportSchemaArgs, usage};

/// Run `export schema` over the arguments after its name, with the
/// host's sources registered after the command line's own.
pub(crate) fn run(args: &[OsString], sources: Vec<(String, SourceTree)>) -> ExitStatus {
    let parsed = ExportSchemaArgs::try_parse_from(
        std::iter::once(OsString::from("kdlith export schema")).chain(args.iter().cloned()),
    );
    let mut args = match parsed {
        Ok(args) => args,
        Err(error) => return usage::report_parse_error(&error),
    };
    args.locations.hosted = sources;
    fail_on_warnings(args.locations.warnings_as_errors);
    show_at_most(args.locations.max_diagnostics);
    let options = args
        .locations
        .apply(DataOptions::new(None, Vec::new()))
        .with_meta_schema(args.meta_schema.clone());
    let definition = match crate::list::load(&args.schema, &options, &definition_extensions()) {
        Ok(definition) => definition,
        Err(status) => return status,
    };
    match definition.json_schema(&args.type_name) {
        Ok(schema) => {
            let mut out = crate::vet::stdout();
            let written = serde_json::to_writer_pretty(&mut out, &schema)
                .map_err(std::io::Error::from)
                .and_then(|()| out.write_all(b"\n"))
                .and_then(|()| out.flush());
            if written.is_ok() {
                ExitStatus::Success
            } else {
                ExitStatus::Failure
            }
        }
        Err(record) => report(&record),
    }
}
