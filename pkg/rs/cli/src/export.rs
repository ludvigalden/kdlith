//! `kdlith export`: thin orchestration over the engine's export. Data
//! goes to the `--format` stream; diagnostics and the completion
//! summary go to stderr only. Inputs come from the shared
//! [`DataOptions`].

use crate::report::tell;
use std::path::{Path, PathBuf};

use kdlith_diagnostic::ExitStatus;
use kdlith_engine::{Delivery, Emit, OutputPolicy, export_plain, export_read};

use crate::report::{mirror_diagnostics_as_json, print_notes, report_all, warnings_fail};
use crate::vet::{DataOptions, scope_of};
use crate::{DeliveryArg, DiagnosticsArg, ExportArgs, SensitiveArg};

/// Run a parsed `export` argument set.
pub(crate) fn run(args: ExportArgs) -> ExitStatus {
    mirror_diagnostics_as_json(args.diagnostics.is_some_and(DiagnosticsArg::json));
    let emit = if args.emit == "roots" {
        Emit::Roots
    } else {
        Emit::Type(args.emit.clone())
    };
    let delivery = match args.delivery {
        DeliveryArg::Atomic => Delivery::Atomic,
        DeliveryArg::Provisional => Delivery::Provisional,
    };
    let policy = args.sensitive.map(|sensitive| match sensitive {
        SensitiveArg::Emit => OutputPolicy::Emit,
        SensitiveArg::Omit => OutputPolicy::Omit,
        SensitiveArg::Redact => OutputPolicy::Redact,
    });
    // A lazy export binds what one type can come from and links nothing:
    // it has a type to follow and no reference to resolve.
    if args.lazy && (args.emit == "roots" || !matches!(args.scope, crate::ScopeArg::Local)) {
        return crate::usage::report_invalid_argument(
            "the argument '--lazy' requires '--emit <TYPE>' and '--scope local'",
        );
    }
    let lazy = args.lazy;
    let options = match args
        .profiles
        .data_options(args.locations, args.handlers)
        .map(|options| {
            options
                .with_scope(scope_of(args.scope))
                .with_meta_schema(args.meta_schema)
        }) {
        Ok(options) => options,
        Err(status) => return status,
    };
    export_with(
        &args.schema,
        &paths(&args.files),
        &emit,
        (delivery, policy),
        args.output.as_deref(),
        (&options, lazy, args.plain),
    )
}

fn paths(files: &[PathBuf]) -> Vec<&Path> {
    files.iter().map(PathBuf::as_path).collect()
}

/// Export the data documents under the schema: load the governing
/// meta-schema (the bundled one, or the one the data options name) and the
/// schema with complete checking under the data options' extensions, run the engine's export through a reader carrying the
/// options' handlers, under the options' root, sources, and profile, the
/// delivery, and the explicit output policy (`None` keeps the
/// fail-closed sensitivity defaults), and report. The reading is linked
/// under the options' scope: under complete scope (the default) a link
/// diagnostic fails the run like any processing error, discarding the
/// stream; under local scope the link diagnostics still reach stderr
/// but never decide the exit. A failed run's diagnostics decide the
/// exit; a successful run writes its summary to stderr so the data
/// stream stays pure.
pub fn export(
    schema: &Path,
    entries: &[&Path],
    emit: &Emit,
    delivery: (Delivery, Option<OutputPolicy>),
    output: Option<&Path>,
    options: &DataOptions,
) -> ExitStatus {
    export_with(
        schema,
        entries,
        emit,
        delivery,
        output,
        (options, false, false),
    )
}

/// [`export`], lazily when `lazy`: the reading demands the emitted type
/// alone, binding only the nodes it can come from and linking nothing;
/// with `plain`, each line the plain JSON of what an item holds.
fn export_with(
    schema: &Path,
    entries: &[&Path],
    emit: &Emit,
    (delivery, policy): (Delivery, Option<OutputPolicy>),
    output: Option<&Path>,
    (options, lazy, plain): (&DataOptions, bool, bool),
) -> ExitStatus {
    let extensions = options.extensions();
    let definition = match options.load_schema(schema, &extensions) {
        Ok(definition) => definition,
        Err(records) => return report_all(&records),
    };
    let mut read_options = match options.read_options_for(entries) {
        Ok(read_options) => read_options,
        Err(status) => return status,
    };
    read_options = read_options.failing_on_warnings(warnings_fail());
    if let Some(policy) = policy {
        read_options = read_options.with_output_policy(policy);
    }
    if let (true, Emit::Type(name)) = (lazy, emit) {
        read_options = read_options.with_demand([name.clone()]);
    }
    let reader = options.reader(&definition);
    let write = if plain { export_plain } else { export_read };
    let outcome = write(
        &reader,
        entries,
        emit,
        delivery,
        output,
        &read_options,
        options.scope(),
    );
    let status = report_all(&outcome.records);
    print_notes(&outcome.ungated);
    if outcome.rejected.is_some() || outcome.closed {
        return ExitStatus::Failure;
    }
    if let Some(broken) = &outcome.broken {
        tell!("kdlith: {broken}");
        return ExitStatus::Failure;
    }
    if status == ExitStatus::Success {
        let dest = output
            .map(|path| path.display().to_string())
            .unwrap_or_else(|| "stdout".to_owned());
        tell!("kdlith: exported {} items to {dest}", outcome.emitted);
        if let (Emit::Type(name), [_, ..]) = (emit, &*outcome.cased) {
            tell!(
                "  note: nodes of type {name} that a case binds as another type are not among \
                 them; name that type with --emit: {}",
                outcome.cased.join(", ")
            );
        } else if outcome.emitted == 0 {
            tell!("  note: {}", nothing(emit));
        }
    }
    status
}

/// Why an export that succeeded may hold nothing.
fn nothing(emit: &Emit) -> String {
    match emit {
        Emit::Type(name) => format!(
            "no node here gives a record or a declaration of type {name}; \
             `kdlith list items` lists what the documents give"
        ),
        _ => "no top-level node here gives a record or a declaration, as a \
              role=container node does not; name the type of the nodes within with --emit TYPE"
            .to_owned(),
    }
}
