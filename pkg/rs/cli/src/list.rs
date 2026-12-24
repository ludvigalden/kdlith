//! `kdlith list`: thin orchestration over the engine's enumeration.
//! One stdout line per entry in sorted order; diagnostics on stderr.

use crate::report::tell;
use std::fmt::Display;
use std::io::Write as _;
use std::path::{Path, PathBuf};

use kdlith_diagnostic::ExitStatus;
use kdlith_engine::{Definition, Extensions, index_items, list_nodes, list_profiles, list_types};

use crate::report::report_all;
use crate::vet::{DataOptions, definition_extensions};
use crate::{ListCommand, ListItemsArgs, ListSchemaArgs};

/// Run a parsed `list` subcommand.
pub(crate) fn run(command: ListCommand) -> ExitStatus {
    match command {
        ListCommand::Types(args) => match load_listed(&args) {
            Ok(def) => print_lines(&list_types(&def)),
            Err(status) => status,
        },
        ListCommand::Nodes(args) => match load_listed(&args) {
            Ok(def) => print_lines(&list_nodes(&def)),
            Err(status) => status,
        },
        ListCommand::Profiles(args) => match load_listed(&args) {
            Ok(def) => print_lines(&list_profiles(&def)),
            Err(status) => status,
        },
        ListCommand::Items(args) => items(args),
    }
}

/// The schema a declaration listing names, under the definition
/// extensions, the governing meta-schema, and the root and sources it names.
fn load_listed(args: &ListSchemaArgs) -> Result<Definition, ExitStatus> {
    let options = args
        .locations
        .apply(DataOptions::new(None, Vec::new()))
        .with_meta_schema(args.meta_schema.clone());
    load(&args.schema, &options, &definition_extensions())
}

/// The schema loaded under the options' governing meta-schema with complete
/// checking, its import locations resolved under the options' root and
/// sources; a failed load is reported and decides the exit.
pub(crate) fn load(
    schema: &Path,
    options: &DataOptions,
    extensions: &Extensions,
) -> Result<Definition, ExitStatus> {
    let def = options
        .load_schema(schema, extensions)
        .map_err(|records| report_all(&records))?;
    match report_all(&def.notes) {
        ExitStatus::Success => Ok(def),
        failed => Err(failed),
    }
}

/// Index the data documents through the schema and print one line per
/// indexed item. The reading runs to its end, so a diagnostic anywhere
/// in the documents fails the listing after the index is printed.
fn items(args: ListItemsArgs) -> ExitStatus {
    let options = match args.profiles.data_options(args.locations, args.handlers) {
        Ok(options) => options.with_meta_schema(args.meta_schema),
        Err(status) => return status,
    };
    let def = match load(&args.schema, &options, &options.extensions()) {
        Ok(def) => def,
        Err(status) => return status,
    };
    let entries: Vec<&Path> = args.files.iter().map(PathBuf::as_path).collect();
    let reader = options.reader(&def);
    let read_options = match options.read_options_for(&entries) {
        Ok(read_options) => read_options,
        Err(status) => return status,
    };
    match index_items(&reader, &entries, &read_options) {
        Ok(index) => {
            let printed = print_lines(&index.entries);
            let reported = report_all(&index.records);
            if printed == ExitStatus::Success {
                reported
            } else {
                printed
            }
        }
        Err(error) => {
            tell!("kdlith: {error}");
            ExitStatus::Failure
        }
    }
}

/// Print each entry as one stdout line; a failed write fails the run.
fn print_lines<T: Display>(entries: &[T]) -> ExitStatus {
    let mut out = crate::vet::stdout();
    for entry in entries {
        if writeln!(out, "{entry}").is_err() {
            return ExitStatus::Failure;
        }
    }
    if out.flush().is_err() {
        return ExitStatus::Failure;
    }
    ExitStatus::Success
}
