//! `kdlith gen schema|workspace`: the invocation surface over
//! the codegen library, which owns emission, the workspace checks,
//! and the ownership guards.

use std::path::{Path, PathBuf};

use kdlith_codegen as codegen;
use kdlith_codegen::{Backend, CrateVersion, Extern, Packaging, Settings, WriteError};
use kdlith_diagnostic::{DiagnosticRecord, ExitStatus, Severity};
use kdlith_engine::{DeclaredSource, Extensions, ReadOptions};

use crate::handlers::registry;
use crate::report::report_all;
use crate::usage;
use crate::vet::definition_extensions;
use crate::{GenCommand, GenWorkspaceArgs};

/// Run a parsed `gen` subcommand.
pub(crate) fn run(command: GenCommand) -> ExitStatus {
    match command {
        GenCommand::Workspace(args) => workspace(&args),
        // Generation admits the named handlers' names and never runs
        // them: the generated processor installs its own.
        GenCommand::Schema(args) => {
            let args = *args;
            let entries = paths(&args.form.files);
            let target = match crate::vet::definition_target(&entries, None) {
                Ok(crate::vet::VetTarget::MetaSchema) => GenTarget::MetaSchema,
                Ok(_) if args.lang == crate::LangArg::Go => GenTarget::GoSchema,
                Ok(_) if args.lang == crate::LangArg::Ts => GenTarget::TsSchema,
                Ok(_) => GenTarget::Schema,
                Err(status) => return status,
            };
            if let Err(message) = lang_flags(&args, target) {
                return usage::report_invalid_argument(&message);
            }
            let unit_name = match target {
                GenTarget::GoSchema => args.go_package.as_deref(),
                _ => args.form.crate_name.as_deref(),
            };
            let settings = match settings_of(&args, target) {
                Ok(settings) => settings,
                Err(message) => return usage::report_invalid_argument(&message),
            };
            let ts = codegen::TsOptions {
                runtime: args
                    .ts_runtime
                    .clone()
                    .unwrap_or_else(|| codegen::TS_RUNTIME.to_owned()),
                bigint: args.ts_integers == Some(crate::TsIntegersArg::Bigint),
            };
            generate(
                target,
                &entries,
                (unit_name, &args.form.out),
                mode_of(args.form.dry_run, args.form.check),
                args.locations.read_options(),
                &definition_extensions().with_installed_handlers(&registry(&args.handlers)),
                (
                    packaging_of(
                        args.form.kdlith_path,
                        args.form.kdlith_version,
                        args.form.kdlith_workspace,
                    ),
                    &settings,
                    &ts,
                ),
            )
        }
    }
}

fn paths(files: &[PathBuf]) -> Vec<&Path> {
    files.iter().map(PathBuf::as_path).collect()
}

/// The packaging flags decide how the manifest names the kdlith
/// crates; clap has already refused any two together.
fn packaging_of(path: Option<String>, version: Option<String>, workspace: bool) -> Packaging {
    match (path, version) {
        (Some(root), _) => Packaging::Path(root),
        (None, Some(version)) => Packaging::Registry(version),
        (None, None) if workspace => Packaging::Workspace,
        (None, None) => Packaging::Sibling,
    }
}

/// Refuse the flags the language does not take: the Rust packaging and
/// crate flags under --lang go and --lang ts, each language's own flags
/// under the others, and the meta-schema in Go or TypeScript.
fn lang_flags(args: &crate::GenSchemaArgs, target: GenTarget) -> Result<(), String> {
    let lang = args.lang;
    if args.go_package.is_some() && lang != crate::LangArg::Go {
        return Err("--go-package applies only with --lang go".to_owned());
    }
    let ts_only = [
        ("--ts-runtime", args.ts_runtime.is_some()),
        ("--ts-integers", args.ts_integers.is_some()),
    ];
    if lang != crate::LangArg::Ts
        && let Some((flag, _)) = ts_only.iter().find(|(_, given)| *given)
    {
        return Err(format!("{flag} applies only with --lang ts"));
    }
    let (name, takes) = match lang {
        crate::LangArg::Rust => return Ok(()),
        crate::LangArg::Go => ("go", "--go-package and --out"),
        crate::LangArg::Ts => ("ts", "--ts-runtime, --ts-integers and --out"),
    };
    if target == GenTarget::MetaSchema {
        return Err(format!(
            "--lang {name} generates a schema's reader; the meta-schema generates only Rust"
        ));
    }
    if let Some(runtime) = &args.ts_runtime
        && runtime.trim().is_empty()
    {
        return Err("--ts-runtime names no module specifier".to_owned());
    }
    let form = &args.form;
    let rust_only = [
        ("--crate", form.crate_name.is_some()),
        ("--kdlith-path", form.kdlith_path.is_some()),
        ("--kdlith-version", form.kdlith_version.is_some()),
        ("--kdlith-workspace", form.kdlith_workspace),
        ("--crate-version", form.crate_version.is_some()),
        ("--record-digest", form.record_digest),
        ("--extern", !args.externs.is_empty()),
        ("--extern-path", !args.extern_paths.is_empty()),
        ("--backend", args.backend.is_some()),
    ];
    match rust_only.iter().find(|(_, given)| *given) {
        Some((flag, _)) => Err(format!(
            "{flag} applies to a Rust crate; --lang {name} takes {takes}"
        )),
        None => Ok(()),
    }
}

/// What the flags add to the generation: the crate version, the digest
/// record, and the extern crates, each `--extern-path` paired with the
/// `--extern` that names its namespace.
fn settings_of(args: &crate::GenSchemaArgs, target: GenTarget) -> Result<Settings, String> {
    if target == GenTarget::MetaSchema && !args.externs.is_empty() {
        return Err(
            "--extern applies to a schema, and the meta-schema reuses no used schema".to_owned(),
        );
    }
    let mut externs: Vec<Extern> = Vec::new();
    for (namespace, crate_name) in &args.externs {
        if externs.iter().any(|e| &e.namespace == namespace) {
            return Err(format!("--extern names the namespace {namespace} twice"));
        }
        externs.push(Extern::new(namespace, crate_name));
    }
    for (namespace, path) in &args.extern_paths {
        let Some(found) = externs.iter_mut().find(|e| &e.namespace == namespace) else {
            return Err(format!(
                "--extern-path {namespace}={path} has no --extern {namespace}=CRATE"
            ));
        };
        if found.path.is_some() {
            return Err(format!(
                "--extern-path names the namespace {namespace} twice"
            ));
        }
        found.path = Some(path.clone());
    }
    // One crate is one dependency: every namespace naming it must
    // locate it the same way.
    for (at, one) in externs.iter().enumerate() {
        if let Some(other) = externs[..at]
            .iter()
            .find(|other| other.crate_name == one.crate_name && other.path != one.path)
        {
            return Err(format!(
                "--extern {}={} and --extern {}={} name one crate and locate it differently \
                 (--extern-path); give both the same --extern-path, or neither",
                other.namespace, other.crate_name, one.namespace, one.crate_name
            ));
        }
    }
    let mut settings = Settings::new(&args.form.out);
    settings.crate_version = args
        .form
        .crate_version
        .as_deref()
        .map(CrateVersion::parse)
        .transpose()?;
    if settings.crate_version == Some(CrateVersion::Workspace) && !args.form.kdlith_workspace {
        return Err(
            "--crate-version workspace inherits the workspace's version, which only \
             --kdlith-workspace names"
                .to_owned(),
        );
    }
    settings.record_digest = args.form.record_digest;
    settings.externs = externs;
    settings.backend = match args.backend {
        Some(crate::BackendArg::Shared) => Backend::Shared,
        _ => Backend::Static,
    };
    settings.handlers = args.handlers.clone();
    Ok(settings)
}

/// `gen workspace`: check the root manifest's kdlith dependencies
/// against the named source (`KDLITH-GEN006`, never written), and
/// write, plan, or check the owned opt-in patch file, and warn on a
/// `.cargo/config.toml` an earlier kdlith wrote (`KDLITH-GEN009`).
fn workspace(args: &GenWorkspaceArgs) -> ExitStatus {
    if args.locations.manifest.is_none() {
        return usage::report_invalid_argument("gen workspace needs --sources FILE");
    }
    let name = args.kdlith_source.as_str();
    let options = args.locations.read_options();
    let (declared, mut records) = match codegen_source(&options, name) {
        Ok(found) => found,
        Err(records) => return report_all(&records),
    };
    let source = match codegen::cargo_source(name, &declared) {
        Ok(source) => source,
        Err(refusal) => {
            records.push(*refusal);
            return report_all(&records);
        }
    };
    let root = args.locations.root().unwrap_or_default();
    let checkout = declared.overridden.as_deref();
    let patch = match codegen::cargo_patch(&source, checkout) {
        Ok(patch) => patch,
        Err(error) => return failed("workspace", &error),
    };
    let config = root.join(codegen::PATCH_FILE);
    let patched = match checkout {
        Some(dir) => format!(
            "{} patched crates from {}",
            codegen::patch_crates().count(),
            dir.display()
        ),
        None => "marker only, no override".to_owned(),
    };
    let lines = codegen::workspace_dependencies(&source);
    if args.dry_run {
        print_dependencies(&root, name, &lines);
        println!("plan: {} ({patched}, dry run)", config.display());
        return report_all(&records);
    }
    match codegen::check_workspace(&root, &source) {
        Ok(findings) => records.extend(findings),
        Err(error) => return failed("workspace", &error),
    }
    match codegen::legacy_patch(&root) {
        Ok(found) => records.extend(found),
        Err(error) => return failed("workspace", &error),
    }
    if args.check {
        match codegen::check_patch(&root, &patch) {
            Ok(findings) => records.extend(findings),
            Err(error) => return failed("workspace", &error),
        }
        if !records.iter().any(|r| r.severity == Severity::Error) {
            println!(
                "ok: workspace {} is current for source {name} ({} dependencies, {patched})",
                shown_root(&root),
                lines.len()
            );
        }
        return report_all(&records);
    }
    print_dependencies(&root, name, &lines);
    match codegen::write_patch(&root, &patch) {
        Ok(()) => {
            println!("ok: wrote {} ({patched})", config.display());
            if checkout.is_some() {
                println!(
                    "note: cargo applies the patch only when asked: cargo --config {} build",
                    config.display()
                );
            }
            let seed_from = checkout.map_or_else(|| PathBuf::from("<checkout>"), Path::to_path_buf);
            println!(
                "note: with an empty cargo git cache and an unreachable origin, seed it once from a local checkout: {}",
                codegen::seed_recipe(&source, &seed_from)
            );
        }
        Err(WriteError::Refused(refusals)) => records.extend(refusals),
        Err(error) => return failed("workspace", &error),
    }
    report_all(&records)
}

/// The named source as the sources manifest and overrides declare it.
fn codegen_source(
    options: &ReadOptions,
    name: &str,
) -> Result<(DeclaredSource, Vec<DiagnosticRecord>), Vec<DiagnosticRecord>> {
    kdlith_engine::declared_source(options, name, "pkg/rs")
}

fn shown_root(root: &Path) -> String {
    if root.as_os_str().is_empty() {
        ".".to_owned()
    } else {
        root.display().to_string()
    }
}

/// The expected root dependency lines, each ready to paste.
fn print_dependencies(root: &Path, name: &str, lines: &[String]) {
    println!(
        "[workspace.dependencies] of {} for source {name}:",
        root.join("Cargo.toml").display()
    );
    for line in lines {
        println!("{line}");
    }
}

/// The mode flags decide what the run does with the generated tree;
/// clap has already refused `--dry-run --check` together.
fn mode_of(dry_run: bool, check: bool) -> GenMode {
    match (dry_run, check) {
        (true, _) => GenMode::DryRun,
        (false, true) => GenMode::Check,
        (false, false) => GenMode::Write,
    }
}

/// The definition form being generated.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum GenTarget {
    /// A meta-schema definition: the generated crate embeds its documents
    /// as the seed of a self-hosting processor.
    MetaSchema,
    /// A schema definition: the generated crate is a data reader that
    /// loads the schema through the reference processor.
    Schema,
    /// A schema definition read from Go: the generated package embeds the
    /// schema and reads through the core with the Go runtime package.
    GoSchema,
    /// A schema definition read from TypeScript: the generated module
    /// embeds the schema and reads through the core built as WebAssembly
    /// with the `@kdlith/core` runtime package.
    TsSchema,
}

/// What a generation run does with the generated tree.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum GenMode {
    /// Write the tree under the output root, through the ownership
    /// guard.
    Write,
    /// Print the generator-owned paths and write nothing.
    DryRun,
    /// Compare against the output root without writing; any difference
    /// reports `KDLITH-GEN002` and fails the run.
    Check,
}

/// Generate the processor crate the definition documents compile to and
/// write it under `out` — or, in the dry-run mode, print the plan, or,
/// in the check mode, compare without writing. Loading failures report
/// their diagnostics on stderr, and every refusal of the generator
/// prints as one `kdlith: gen <form>:` line; a write into an unowned
/// path refuses with `KDLITH-GEN001`, and check drift reports
/// `KDLITH-GEN002`, both through the standard diagnostic surface. A
/// schema's own import locations resolve under `options`; a meta-schema's
/// imports are literal locations, so it takes none. The definition
/// loads under `extensions`, and the manifest names the kdlith crates by
/// `packaging`; a TypeScript module is generated with `ts`.
pub fn generate(
    target: GenTarget,
    entries: &[&Path],
    (crate_name, out): (Option<&str>, &Path),
    mode: GenMode,
    options: ReadOptions,
    extensions: &Extensions,
    (packaging, settings, ts): (Packaging, &Settings, &codegen::TsOptions),
) -> ExitStatus {
    // One verb generates both forms.
    let form = "schema";
    let tree = match target {
        GenTarget::MetaSchema => {
            codegen::generate_meta_schema(entries, extensions, crate_name, packaging, settings)
        }
        GenTarget::Schema => codegen::generate_schema(
            entries, extensions, crate_name, options, packaging, settings,
        ),
        GenTarget::GoSchema => {
            codegen::generate_schema_go(entries, extensions, crate_name, options, settings)
        }
        GenTarget::TsSchema => {
            codegen::generate_schema_ts(entries, extensions, options, settings, ts)
        }
    };
    let tree = match tree {
        Ok(tree) => tree,
        Err(codegen::Error::DefinitionRejected { records }) => return report_all(&records),
        Err(error) => return failed(form, &error),
    };
    let crate_name = tree.crate_name();
    let unit = tree.unit();
    for warning in tree.warnings() {
        eprintln!("warning: {warning}");
    }
    let noted = report_all(tree.notes());
    if noted != ExitStatus::Success {
        return noted;
    }
    match mode {
        GenMode::DryRun => {
            println!(
                "plan: {form} {unit} {crate_name} -> {} ({} owned files, dry run)",
                out.display(),
                tree.file_count()
            );
            for path in tree.paths() {
                println!("  {path}");
            }
            ExitStatus::Success
        }
        GenMode::Check => match codegen::check(&tree, out) {
            Ok(findings) if findings.is_empty() => {
                println!(
                    "ok: {form} {unit} {crate_name} at {} is current ({} owned files)",
                    out.display(),
                    tree.file_count()
                );
                ExitStatus::Success
            }
            Ok(findings) => report_all(&findings),
            Err(error) => failed(form, &error),
        },
        GenMode::Write => match codegen::write(&tree, out) {
            Ok(()) => {
                println!(
                    "ok: generated {form} {unit} {crate_name} at {} ({} owned files)",
                    out.display(),
                    tree.file_count()
                );
                ExitStatus::Success
            }
            Err(WriteError::Refused(records)) => report_all(&records),
            Err(error) => failed(form, &error),
        },
    }
}

/// Report a matchable library error under the verb's context; the exit
/// is the general failure stratum.
fn failed(form: &str, error: &dyn std::fmt::Display) -> ExitStatus {
    eprintln!("kdlith: gen {form}: {error}");
    ExitStatus::Failure
}
