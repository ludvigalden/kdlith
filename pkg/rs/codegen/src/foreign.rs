//! Typed reuse of a used schema: the extern crates a generated crate
//! links instead of regenerating the used schema's types. Resolution
//! reads the working tree (the extern crate's directory and manifest),
//! so it happens once, before emission, and the emission model carries
//! only its result: generation itself stays a pure function.

use std::path::{Path, PathBuf};

use kdlith_diagnostic::{DiagnosticRecord, registry};
use kdlith_engine::Definition;

use crate::manifest::{MANIFEST_NAME, record};
use crate::render::{is_identifier, pascal};
use crate::{Error, Packaging};

const MISMATCH: &str = "KDLITH-GEN010";
const NOT_FOUND: &str = "KDLITH-GEN011";
/// The reader compares a reused type with the definition's by its own
/// name, so a name two types share could not be told apart.
const SHADOWS_DECLARED: &str = "its own name is also the name of a type the schema declares, \
     and the reader compares a reused type by its own name; rename the type in one schema";
const SHADOWS_REUSED: &str = "its own name is also the name of a type another used schema \
     reuses, and the reader compares a reused type by its own name; rename the type in one schema";
const TYPED_USE: &str = "KDLITH-GEN012";

/// The crate version spelling a generated `Cargo.toml` takes.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum CrateVersion {
    /// The version, verbatim, as `version = "…"`.
    Literal(String),
    /// `version.workspace = true`: the consuming workspace's
    /// `[workspace.package].version`, so the crate carries no version of
    /// its own. Only the workspace packaging admits it.
    Workspace,
}

impl CrateVersion {
    /// The value a `--crate-version` flag spells.
    pub const WORKSPACE: &'static str = "workspace";

    /// Parse a flag value: `workspace`, or a version of digits, dots,
    /// letters, `-` and `+` that starts with a digit; Cargo judges the
    /// rest.
    pub fn parse(value: &str) -> Result<Self, String> {
        if value == Self::WORKSPACE {
            return Ok(Self::Workspace);
        }
        let plain = value
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || ".-+".contains(c));
        if value.starts_with(|c: char| c.is_ascii_digit()) && plain {
            Ok(Self::Literal(value.to_owned()))
        } else {
            Err(format!(
                "crate-version takes `{}` or a version such as 1.2.3, not {value:?}",
                Self::WORKSPACE
            ))
        }
    }
}

/// One `--extern NAMESPACE=CRATE`, with the `--extern-path` that names
/// the crate's directory, if one does.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Extern {
    /// The `as=` namespace of the use the crate stands for.
    pub namespace: String,
    /// The extern crate's package name.
    pub crate_name: String,
    /// The crate's directory, written verbatim into the dependency and
    /// read relative to the output directory; `None` searches the
    /// workspace members.
    pub path: Option<String>,
}

impl Extern {
    pub fn new(namespace: &str, crate_name: &str) -> Self {
        Self {
            namespace: namespace.to_owned(),
            crate_name: crate_name.to_owned(),
            path: None,
        }
    }

    /// This extern with the directory of its crate.
    #[must_use]
    pub fn at(mut self, path: &str) -> Self {
        self.path = Some(path.to_owned());
        self
    }
}

/// What a generation run takes beyond the definition and the packaging.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct Settings {
    /// The generated crate's version; `None` keeps the generator's.
    pub crate_version: Option<CrateVersion>,
    /// Record the definition's digest in the output manifest, so a crate
    /// generated from it can stand as an extern crate.
    pub record_digest: bool,
    /// The extern crates, one per namespace whose types the crate reuses.
    pub externs: Vec<Extern>,
    /// The output directory: the workspace members are its siblings, and
    /// a relative `--extern-path` is read from it.
    pub out: PathBuf,
}

impl Settings {
    /// The settings of a run writing to `out`, naming nothing else.
    pub fn new(out: &Path) -> Self {
        Self {
            out: out.to_owned(),
            ..Self::default()
        }
    }
}

/// How the generated manifest names an extern crate.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Dependency {
    /// `{ workspace = true }`: a member of the consuming workspace.
    Workspace,
    /// `{ path = "…" }`, as `--extern-path` spelled it.
    Path(String),
}

/// One type of a used schema the generated crate reuses.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ForeignType {
    /// The type as the schema writes it: `probe.Viewport`.
    pub qualified: String,
    /// The type's own name in the extern crate.
    pub name: String,
    /// The name the generated crate re-exports it under.
    pub alias: String,
}

/// An extern crate, resolved: where it is, what it records, and the
/// types of the used schema the generated crate reuses from it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ExternCrate {
    pub namespace: String,
    pub package: String,
    pub dependency: Dependency,
    /// The use's version, as written.
    pub version: String,
    /// The digest of the used schema's tree, as `sha256:…`.
    pub digest: String,
    /// The summary digest of the used definition the types were read
    /// from, which the generated reader checks at run time.
    pub definition_digest: String,
    pub types: Vec<ForeignType>,
}

impl ExternCrate {
    /// The crate's name as Rust paths spell it.
    pub(crate) fn ident(&self) -> String {
        self.package.replace('-', "_")
    }
}

/// Everything emission needs beyond the definition and the packaging.
#[derive(Clone, Debug, Default)]
pub(crate) struct Plan {
    /// Advisory lines the run prints; they shape no file.
    pub warnings: Vec<String>,
    pub crate_version: Option<CrateVersion>,
    pub record_digest: bool,
    pub externs: Vec<ExternCrate>,
    /// The definition's own digest, recorded under `record_digest`.
    pub definition_digest: String,
}

/// Resolve what `settings` name against the definition's typed uses:
/// every typed use needs an extern crate that is found and records the
/// definition the use resolves to now. A definition with no typed use
/// needs, and reads, nothing.
pub(crate) fn resolve(
    definition: &Definition,
    packaging: &Packaging,
    settings: &Settings,
) -> Result<Plan, Error> {
    if settings.crate_version == Some(CrateVersion::Workspace) && *packaging != Packaging::Workspace
    {
        return Err(Error::InvalidCrateVersion {
            version: CrateVersion::WORKSPACE.to_owned(),
            reason: "it inherits the workspace's version, which only --kdlith-workspace names",
        });
    }
    for spec in &settings.externs {
        if !crate::valid_package_name(&spec.crate_name) {
            return Err(Error::InvalidCrateName {
                name: spec.crate_name.clone(),
            });
        }
    }
    let warnings: Vec<String> = settings
        .externs
        .iter()
        .filter(|spec| {
            !definition
                .uses
                .iter()
                .any(|decl| definition.names.resolve(decl.namespace) == spec.namespace)
        })
        .map(|spec| {
            format!(
                "--extern {}={} names a namespace no use of the schema declares",
                spec.namespace, spec.crate_name
            )
        })
        .collect();
    let mut externs = Vec::new();
    for decl in definition.uses.iter().filter(|decl| decl.typed) {
        let namespace = definition.names.resolve(decl.namespace);
        let Some(spec) = settings.externs.iter().find(|e| e.namespace == namespace) else {
            return Err(rejected(typed_use(definition, decl)));
        };
        let resolved = decl
            .resolved
            .as_ref()
            .ok_or_else(|| rejected(typed_use(definition, decl)))?;
        let (dir, dependency) = locate(spec, packaging, &settings.out)?;
        let used = &resolved.definition;
        let expected = format!(
            "definition {:?} version={:?} digest={:?}",
            used.name,
            used.version.as_deref().unwrap_or("-"),
            used.digest()
        );
        let recorded = recorded_definition(&dir.join(MANIFEST_NAME));
        if let Some(reason) = differs(&recorded, used) {
            let shown = recorded
                .as_ref()
                .map_or_else(|| "no definition".to_owned(), Recorded::describe);
            return Err(rejected(record(
                MISMATCH,
                &[
                    &spec.crate_name,
                    namespace,
                    &shown,
                    &used.name,
                    &expected,
                    reason,
                ],
            )));
        }
        let digest = match resolved.entry.digest() {
            Ok(digest) => digest.to_owned(),
            Err(_) => format!("summary:{}", used.digest()),
        };
        let mut types = Vec::new();
        for sym in resolved.reused() {
            let name = definition.names.resolve(sym).to_owned();
            let alias = format!("{}{name}", pascal(namespace));
            if !is_identifier(&alias) {
                return Err(Error::UnspellableName {
                    what: "extern type",
                    owner: namespace.to_owned(),
                    name: alias,
                    reason: "it is no Rust identifier",
                });
            }
            types.push(ForeignType {
                qualified: format!("{namespace}.{name}"),
                name,
                alias,
            });
        }
        types.sort_by(|one, other| one.alias.cmp(&other.alias));
        if let Some(other) = externs.iter().find(|other: &&ExternCrate| {
            other.package == spec.crate_name && other.dependency != dependency
        }) {
            return Err(Error::ConflictingExtern {
                package: spec.crate_name.clone(),
                first: other.namespace.clone(),
                second: namespace.to_owned(),
            });
        }
        externs.push(ExternCrate {
            namespace: namespace.to_owned(),
            package: spec.crate_name.clone(),
            dependency,
            version: decl.version.clone(),
            digest,
            definition_digest: used.digest(),
            types,
        });
    }
    externs.sort_by(|one, other| one.package.cmp(&other.package));
    // The reader's conformance check names a reused type by its own
    // name, so two types of one name could not be told apart by it.
    let mut owned: Vec<(String, &'static str)> = Vec::new();
    for (_, decl) in definition
        .types
        .iter()
        .filter(|(_, d)| d.site.is_some() && d.parameters.is_empty())
    {
        owned.push((
            definition.names.resolve(decl.name).to_owned(),
            SHADOWS_DECLARED,
        ));
    }
    for decl in &definition.references {
        owned.push((
            definition.names.resolve(decl.name).to_owned(),
            SHADOWS_DECLARED,
        ));
    }
    for ext in &externs {
        for ty in &ext.types {
            if let Some((_, what)) = owned.iter().find(|(name, _)| *name == ty.name) {
                return Err(Error::UnspellableName {
                    what: "extern type",
                    owner: ty.qualified.clone(),
                    name: ty.name.clone(),
                    reason: what,
                });
            }
            owned.push((ty.name.clone(), SHADOWS_REUSED));
        }
    }
    Ok(Plan {
        warnings,
        crate_version: settings.crate_version.clone(),
        record_digest: settings.record_digest,
        externs,
        definition_digest: definition.digest(),
    })
}

fn rejected(record: DiagnosticRecord) -> Error {
    Error::DefinitionRejected {
        records: vec![record],
    }
}

/// The `KDLITH-GEN012` refusal of a typed use no `--extern` names.
fn typed_use(definition: &Definition, decl: &kdlith_engine::UseDecl) -> DiagnosticRecord {
    let namespace = definition.names.resolve(decl.namespace);
    let (used, name) = match &decl.resolved {
        Some(resolved) => (
            resolved.definition.name.clone(),
            resolved
                .reused()
                .next()
                .map_or("", |sym| definition.names.resolve(sym)),
        ),
        None => (decl.path.clone(), ""),
    };
    let qualified = format!("{namespace}.{name}");
    let template = registry::lookup(TYPED_USE).map_or("", |code| code.message_template);
    let message = registry::render(template, &[&definition.name, &qualified, &used, namespace]);
    DiagnosticRecord::from_code(TYPED_USE)
        .map(|record| record.with_message(message).with_origin("codegen"))
        .unwrap_or_else(|| record(TYPED_USE, &[]))
}

/// The directory of the extern crate and how the manifest names it, or
/// the `KDLITH-GEN011` refusal: an `--extern-path` names the directory
/// and it must hold the crate; otherwise the crate is a member of the
/// consuming workspace, which kdlith finds among the directories beside
/// the output crate (it reads no workspace manifest), and only
/// `--kdlith-workspace` names such a workspace.
fn locate(
    spec: &Extern,
    packaging: &Packaging,
    out: &Path,
) -> Result<(PathBuf, Dependency), Error> {
    let missing = |searched: String| {
        rejected(record(
            NOT_FOUND,
            &[&spec.crate_name, &spec.namespace, &searched],
        ))
    };
    if let Some(path) = &spec.path {
        // Lexically: the output directory is not there yet when a
        // writing run first generates it, so `..` cannot be followed.
        let dir = PathBuf::from(crate::render::normalize_path(
            &out.join(path).to_string_lossy(),
        ));
        return match package_name(&dir) {
            Some(name) if name == spec.crate_name => Ok((dir, Dependency::Path(path.clone()))),
            Some(name) => Err(missing(format!(
                "{path} holds the crate {name}, not {}",
                spec.crate_name
            ))),
            None => Err(missing(format!(
                "{path} holds no crate (no Cargo.toml with a package name)"
            ))),
        };
    }
    if *packaging != Packaging::Workspace {
        return Err(missing(
            "no --extern-path names its directory, and only --kdlith-workspace searches the workspace members"
                .to_owned(),
        ));
    }
    let beside = match out.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent.to_owned(),
        _ => PathBuf::from("."),
    };
    let mut members: Vec<PathBuf> = std::fs::read_dir(&beside)
        .map(|entries| entries.filter_map(Result::ok).map(|e| e.path()).collect())
        .unwrap_or_default();
    members.sort();
    for dir in members {
        if package_name(&dir).is_some_and(|name| name == spec.crate_name) {
            return Ok((dir, Dependency::Workspace));
        }
    }
    Err(missing(format!(
        "no member of the workspace beside {} is named {}",
        out.display(),
        spec.crate_name
    )))
}

/// The package name of the crate at `dir`: the `name` line of its
/// `Cargo.toml`'s `[package]` table. kdlith links no TOML library, and a
/// generated manifest spells the line plainly.
fn package_name(dir: &Path) -> Option<String> {
    let text = std::fs::read_to_string(dir.join("Cargo.toml")).ok()?;
    let mut in_package = false;
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            in_package = line == "[package]";
        } else if in_package
            && let Some(rest) = line.strip_prefix("name")
            && let Some(value) = rest.trim_start().strip_prefix('=')
        {
            return value
                .trim()
                .strip_prefix('"')?
                .strip_suffix('"')
                .map(str::to_owned);
        }
    }
    None
}

/// The definition an extern crate's manifest records.
struct Recorded {
    name: String,
    version: String,
    digest: Option<String>,
}

impl Recorded {
    fn describe(&self) -> String {
        format!(
            "definition {:?} version={:?} digest={}",
            self.name,
            self.version,
            self.digest
                .as_ref()
                .map_or_else(|| "none".to_owned(), |digest| format!("{digest:?}"))
        )
    }
}

fn recorded_definition(manifest: &Path) -> Option<Recorded> {
    let text = std::fs::read_to_string(manifest).ok()?;
    let mut definition = None;
    let mut digest = None;
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("#@ definition ") {
            let (name, version) = rest.split_once(" version=")?;
            definition = Some((unquote(name)?, unquote(version)?));
        } else if let Some(rest) = line.strip_prefix(crate::manifest::DIGEST_LINE) {
            digest = unquote(rest);
        }
    }
    let (name, version) = definition?;
    Some(Recorded {
        name,
        version,
        digest,
    })
}

fn unquote(text: &str) -> Option<String> {
    let inner = text.trim().strip_prefix('"')?.strip_suffix('"')?;
    Some(inner.replace("\\\"", "\"").replace("\\\\", "\\"))
}

/// Why the manifest's definition is not the used schema's, if it is
/// not: the first of name, version and digest that differs.
fn differs(recorded: &Option<Recorded>, used: &Definition) -> Option<&'static str> {
    let Some(recorded) = recorded else {
        return Some(
            "the crate's kdlith-manifest records no definition: it is not a generated crate",
        );
    };
    if recorded.name != used.name {
        return Some("the crate was generated from a schema of another name");
    }
    if Some(recorded.version.as_str()) != used.version.as_deref() {
        return Some("the crate was generated from another version of the schema");
    }
    match &recorded.digest {
        None => Some("the crate records no digest: regenerate it with --record-digest"),
        Some(digest) if *digest != used.digest() => {
            Some("the schema changed since the crate was generated")
        }
        Some(_) => None,
    }
}
