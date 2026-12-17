//! Typed reuse of a used schema: the extern crates a generated crate
//! links instead of regenerating the used schema's types. Resolution
//! reads the working tree (the extern crate's directory and manifest),
//! so it happens once, before emission, and the emission model carries
//! only its result: generation itself stays a pure function.

use std::path::{Path, PathBuf};

use kdlith_diagnostic::{DiagnosticRecord, registry};
use kdlith_engine::{Definition, DefinitionKind, ResolvedUse, UseDecl};

use crate::manifest::{MANIFEST_NAME, record};
use crate::render::{is_identifier, pascal};
use crate::{Error, Packaging};

const MISMATCH: &str = "KDLITH-GEN010";
const NOT_FOUND: &str = "KDLITH-GEN011";
/// What a reused type's own name is shared with, as the error words it.
const DECLARED_TYPE: &str = "a type the schema declares";
const REUSED_TYPE: &str = "a type another used schema's crate declares";
const TYPED_USE: &str = "KDLITH-GEN012";
const AMBIGUOUS: &str = "KDLITH-GEN014";
const CONFLICT: &str = "KDLITH-GEN015";
/// How deep a use chain is followed: the engine refuses a deeper one
/// (`KDLITH-USE004`), so the bound only guards a definition built some
/// other way.
const MAX_USE_DEPTH: usize = 32;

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

/// What a generated crate reads through.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub enum Backend {
    /// The engine, linked into the crate: it compiles the schema from
    /// its documents and reads in process.
    #[default]
    Static,
    /// libkdlith, loaded at run time: the crate embeds the schema's
    /// texts and digest, links no engine, and types the batches the core
    /// writes by position.
    Shared,
}

impl Backend {
    /// The backend's flag spelling.
    pub fn name(self) -> &'static str {
        match self {
            Self::Static => "static",
            Self::Shared => "shared",
        }
    }
}

/// What a generation run takes beyond the definition and the packaging.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct Settings {
    /// What the generated crate reads through.
    pub backend: Backend,
    /// The context handlers the schema may name: a shared crate passes
    /// them to the core when it opens the schema.
    pub handlers: Vec<String>,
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
    /// The entry documents the definition was loaded from, in order: a
    /// shared crate opens the schema from the same entries.
    /// [`crate::generate_schema`] sets them.
    pub entries: Vec<PathBuf>,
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

/// A typed use of the used schema's own, at any depth: the extern crate
/// reuses its types through its own extern crate, so the generated crate
/// names none of them, but pins the definition they were generated from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct TransitiveUse {
    /// The namespaces from the used schema down, joined by `.`: `q` for
    /// the used schema's own use `q`, `q.r` for that one's use `r`.
    pub path: String,
    /// The use's version, as written.
    pub version: String,
    /// The digest of the use's tree, as the extern crate's manifest
    /// records it.
    pub digest: String,
    /// The summary digest of the definition the use resolves to.
    pub definition_digest: String,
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
    /// The used schema's own typed uses, transitively, in declaration
    /// order, each before its own.
    pub transitive: Vec<TransitiveUse>,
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
    pub backend: Backend,
    /// The schema a shared crate embeds; `None` for the static backend.
    pub embedded: Option<Embedded>,
    /// The packages a Go package or TypeScript module reuses used
    /// schemas' types from, one per typed use, in declaration order;
    /// empty for a Rust crate.
    pub packages: Vec<ForeignPackage>,
}

/// A typed use of a Go package or TypeScript module: the package or
/// module generated from the used schema, which `--extern` names by its
/// import path or module specifier, and whose types and readers the
/// generated one reuses.
#[derive(Clone, Debug)]
pub(crate) struct ForeignPackage {
    /// The `as=` namespace of the use.
    pub namespace: String,
    /// The import path or module specifier, as `--extern` spelled it.
    pub import: String,
    /// The digest of the used schema's wire tables: the extern package
    /// was generated from the used schema as it resolves now when its own
    /// schema digest is this one.
    pub digest: u64,
    /// Whether the used schema has typed uses of its own: its package
    /// then checks its own extern packages, and exports that check.
    pub checks_uses: bool,
    /// The used schema's types the schema reuses, by their own names, in
    /// name order.
    pub types: Vec<String>,
    /// The used schema, whose declarations say how a reused type reads.
    pub definition: std::sync::Arc<Definition>,
}

impl ForeignPackage {
    /// The used schema's declaration of the type `name`.
    pub(crate) fn declared(&self, name: &str) -> Option<&kdlith_engine::TypeDecl> {
        let names = &self.definition.names;
        self.definition
            .types
            .iter()
            .map(|(_, decl)| decl)
            .find(|decl| names.resolve(decl.name) == name)
    }
}

/// The schema a shared crate embeds: its documents' texts, named
/// relative to the directory they share (`$NAME/PATH` for a document of
/// the named source NAME), and the digest the core must compile them to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Embedded {
    /// The first entry document's name and text.
    pub main: (String, String),
    /// Every other document, by the name a relative import from the
    /// entry spells, in contribution order.
    pub imports: Vec<(String, String)>,
    /// The entry documents after the first, by their names among
    /// `imports`, in the order they were given.
    pub entries: Vec<String>,
    /// The digest of the compiled schema's wire tables.
    pub digest: u64,
    pub handlers: Vec<String>,
}

/// What a shared crate embeds of `definition`, or why it cannot: the
/// meta-schema has no embedding, a used schema is embedded only where
/// `uses` asks for it (a Go package or a TypeScript module; a shared
/// Rust crate embeds none), and an entry document must be found among
/// the definition's documents.
fn embedded(definition: &Definition, settings: &Settings, uses: bool) -> Result<Embedded, Error> {
    let refuse = |reason: String| {
        Err(Error::UnsupportedBackend {
            backend: Backend::Shared.name(),
            reason,
        })
    };
    if definition.kind == DefinitionKind::MetaSchema {
        return refuse("the meta-schema generates only for the static backend".to_owned());
    }
    if !uses && let Some(used) = definition.uses.first() {
        return refuse(format!(
            "the schema uses {}, and a shared crate embeds no used schema",
            used.path
        ));
    }
    let mut paths: Vec<String> = definition
        .documents
        .iter()
        .map(|path| crate::render::normalize_path(path))
        .collect();
    let mut texts: Vec<String> = definition.texts.clone();
    // Each used schema the definition compiles against, at any depth, is
    // embedded by the names its documents have in their named source
    // (`$NAME/PATH`): the core holds them there, and resolves the use as
    // the engine did.
    if uses {
        // An untyped use resolves only when a load asks for every use, so
        // its schema was not read and cannot be embedded.
        if let Some(unresolved) = unresolved_use(definition, 0) {
            return refuse(format!(
                "the schema uses {unresolved}, which no type of the schema names, so it was \
                 not resolved and a shared crate embeds no used schema it did not resolve"
            ));
        }
        let mut used = Vec::new();
        resolved_uses(definition, 0, &mut used);
        for resolved in used {
            for (path, text) in resolved
                .definition
                .documents
                .iter()
                .zip(&resolved.definition.texts)
            {
                // A used schema is read from a named source, so the
                // engine shows each of its documents as `$NAME/PATH`.
                let name = crate::render::normalize_path(path);
                if !name.starts_with('$') {
                    return refuse(format!(
                        "the used schema {} has the document {path}, which no named source holds",
                        resolved.entry.shown()
                    ));
                }
                match paths.iter().position(|known| *known == name) {
                    Some(at) if texts[at] != *text => {
                        return refuse(format!(
                            "the document {name} is read with two different texts"
                        ));
                    }
                    Some(_) => {}
                    None => {
                        paths.push(name);
                        texts.push(text.clone());
                    }
                }
            }
        }
    }
    if paths.is_empty() {
        return refuse("the schema has no documents".to_owned());
    }
    // A document of a named source keeps its `$NAME/PATH`, which the
    // core holds in that source; the others are named relative to the
    // directory they all lie under: the common prefix of their parents.
    let files: Vec<Vec<&str>> = paths
        .iter()
        .filter(|path| !path.starts_with('$'))
        .map(|path| path.split('/').collect())
        .collect();
    let mut common: Vec<&str> = files
        .first()
        .map(|first| first[..first.len().saturating_sub(1)].to_vec())
        .unwrap_or_default();
    for parts in files.iter().skip(1) {
        let parent = &parts[..parts.len().saturating_sub(1)];
        let shared = common
            .iter()
            .zip(parent)
            .take_while(|(one, other)| one == other)
            .count();
        common.truncate(shared);
    }
    let names: Vec<String> = paths
        .iter()
        .map(|path| {
            if path.starts_with('$') {
                path.clone()
            } else {
                path.split('/')
                    .skip(common.len())
                    .collect::<Vec<_>>()
                    .join("/")
            }
        })
        .collect();
    // The first document is the first entry's; every other entry is
    // found by the path it was given (or its tail, where the documents
    // show root-relative paths).
    let mut entries = Vec::new();
    for entry in settings.entries.iter().skip(1) {
        let given = crate::render::normalize_path(&entry.to_string_lossy());
        let found = paths.iter().enumerate().skip(1).position(|(at, path)| {
            (given == *path || given.ends_with(&format!("/{path}")))
                && !entries.contains(&names[at])
        });
        let Some(found) = found else {
            return refuse(format!(
                "the entry {given} is not among the schema's documents as they are shown"
            ));
        };
        entries.push(names[found + 1].clone());
    }
    let mut named = names.into_iter().zip(texts);
    let Some(main) = named.next() else {
        return refuse("the schema has no documents".to_owned());
    };
    Ok(Embedded {
        main,
        imports: named.collect(),
        entries,
        digest: kdlith_engine::wire::WireSchema::new(definition).digest(),
        handlers: settings.handlers.clone(),
    })
}

/// Resolve what `settings` name against the definition's typed uses:
/// every typed use needs an extern crate that is found and records the
/// definition the use resolves to now, and records each typed use of
/// that definition's own, transitively, as it resolves now. A definition
/// with no typed use needs, and reads, nothing.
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
    let mut externs = Vec::new();
    // The crate directory found for each use path: the direct uses', and
    // those of the transitive uses an `--extern` names.
    let mut located: Vec<(String, PathBuf)> = Vec::new();
    // Every typed use below a direct one, by its full path, each before
    // its own.
    let mut below: Vec<(String, &ResolvedUse)> = Vec::new();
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
        check_definition(&spec.crate_name, namespace, &dir, used)?;
        // The extern crate reuses its own uses' types through their
        // crates, so this crate names none of them; it only checks that
        // the extern crate was generated against them as they are now.
        let mut nested = Vec::new();
        typed_uses(used, "", 0, &mut nested);
        let recorded = recorded_uses(&dir.join(MANIFEST_NAME));
        let mut transitive = Vec::new();
        for (path, decl, inner) in nested {
            let pin = TransitiveUse {
                path,
                version: decl.version.clone(),
                digest: tree_digest(inner),
                definition_digest: inner.definition.digest(),
            };
            check_use(
                &spec.crate_name,
                namespace,
                &recorded,
                &pin,
                &inner.definition,
            )?;
            below.push((format!("{namespace}.{}", pin.path), inner));
            transitive.push(pin);
        }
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
        // The CLI refuses these flags first (`KDLITH-CLI001`); a library
        // caller meets the code.
        if let Some(other) = externs.iter().find(|other: &&ExternCrate| {
            other.package == spec.crate_name && other.dependency != dependency
        }) {
            let other = format!("namespace {}", other.namespace);
            return Err(rejected(record(
                CONFLICT,
                &[
                    &spec.crate_name,
                    namespace,
                    &other,
                    "the two name the crate at two different locations; name it one way",
                ],
            )));
        }
        located.push((namespace.to_owned(), dir));
        externs.push(ExternCrate {
            namespace: namespace.to_owned(),
            package: spec.crate_name.clone(),
            dependency,
            version: decl.version.clone(),
            digest: tree_digest(resolved),
            definition_digest: used.digest(),
            types,
            transitive,
        });
    }
    externs.sort_by(|one, other| one.package.cmp(&other.package));
    // An `--extern` may name the crate of a used schema's own use: by its
    // full path (`p.q.r`), or by its own namespace (`r`), which stands for
    // every use path ending there and must then fit each, when the schema
    // declares no use of that namespace itself. A path's own `--extern`
    // wins over the bare namespace. It adds nothing to the crate, and is
    // checked like any extern crate, and against the crate of the use
    // above it, when that one is located, which must depend on it.
    let declared = |namespace: &str| {
        definition
            .uses
            .iter()
            .any(|decl| definition.names.resolve(decl.namespace) == namespace)
    };
    let extern_for = |path: &str| {
        let namespace = path.rsplit('.').next().unwrap_or(path);
        settings
            .externs
            .iter()
            .find(|e| e.namespace == path)
            .or_else(|| {
                (!declared(namespace))
                    .then(|| settings.externs.iter().find(|e| e.namespace == namespace))
                    .flatten()
            })
    };
    for (path, inner) in &below {
        let Some(spec) = extern_for(path) else {
            continue;
        };
        let namespace = path.rsplit('.').next().unwrap_or(path);
        let (dir, _) = locate(spec, packaging, &settings.out)?;
        check_definition(&spec.crate_name, path, &dir, &inner.definition)?;
        let parent = path.rsplit_once('.').map_or("", |(parent, _)| parent);
        if let Some((_, above)) = located.iter().find(|(at, _)| at == parent)
            && let Some(package) = package_name(above)
            && !dependency_names(above).contains(&spec.crate_name)
        {
            let other = format!("the crate {package} for namespace {parent}");
            let reason = format!(
                "{package} reuses the types of its use {namespace} from another crate: it does \
                 not depend on {}",
                spec.crate_name
            );
            return Err(rejected(record(
                CONFLICT,
                &[&spec.crate_name, path, &other, &reason],
            )));
        }
        located.push((path.clone(), dir));
    }
    let warnings: Vec<String> = settings
        .externs
        .iter()
        .filter(|spec| {
            let reaches = |path: &String| {
                *path == spec.namespace
                    || (!spec.namespace.contains('.')
                        && path.rsplit('.').next() == Some(spec.namespace.as_str()))
            };
            !declared(&spec.namespace) && !below.iter().any(|(path, _)| reaches(path))
        })
        .map(|spec| {
            format!(
                "--extern {}={} names a namespace no use of the schema declares",
                spec.namespace, spec.crate_name
            )
        })
        .collect();
    // The reader's conformance check names a reused type by its own
    // name, so two types of one name could not be told apart by it.
    // The same type of the same extern crate, reached through two
    // namespaces, is one Rust type and nothing is ambiguous.
    let mut owned: Vec<(String, &'static str, Option<&str>)> = Vec::new();
    for (_, decl) in definition
        .types
        .iter()
        .filter(|(_, d)| d.site.is_some() && d.parameters.is_empty())
    {
        owned.push((
            definition.names.resolve(decl.name).to_owned(),
            DECLARED_TYPE,
            None,
        ));
    }
    for decl in &definition.references {
        owned.push((
            definition.names.resolve(decl.name).to_owned(),
            DECLARED_TYPE,
            None,
        ));
    }
    for ext in &externs {
        for ty in &ext.types {
            match owned.iter().find(|(name, _, _)| *name == ty.name) {
                Some((_, _, Some(package))) if *package == ext.package => {}
                Some((_, what, _)) => {
                    return Err(rejected(record(
                        AMBIGUOUS,
                        &[&ty.qualified, &ty.name, what],
                    )));
                }
                None => owned.push((ty.name.clone(), REUSED_TYPE, Some(&ext.package))),
            }
        }
    }
    let embedded = match settings.backend {
        Backend::Static => None,
        Backend::Shared => Some(embedded(definition, settings, false)?),
    };
    Ok(Plan {
        warnings,
        crate_version: settings.crate_version.clone(),
        record_digest: settings.record_digest,
        externs,
        definition_digest: definition.digest(),
        backend: settings.backend,
        embedded,
        packages: Vec::new(),
    })
}

/// Resolve what `settings` name for a Go package or a TypeScript module:
/// every typed use needs an `--extern NAMESPACE=IMPORT` naming the
/// package or module generated from the used schema, whose types and
/// readers the generated one reuses; the used schemas' texts, at any
/// depth, are embedded with the schema's own, so the core compiles the
/// schema as the engine did. The extern package is checked when the
/// schema is opened, by the schema digest it exports.
pub(crate) fn resolve_packages(
    definition: &Definition,
    settings: &Settings,
) -> Result<Plan, Error> {
    let mut packages = Vec::new();
    for decl in definition.uses.iter().filter(|decl| decl.typed) {
        let namespace = definition.names.resolve(decl.namespace);
        let Some(spec) = settings.externs.iter().find(|e| e.namespace == namespace) else {
            return Err(rejected(typed_use(definition, decl)));
        };
        let resolved = decl
            .resolved
            .as_ref()
            .ok_or_else(|| rejected(typed_use(definition, decl)))?;
        let used = &resolved.definition;
        packages.push(ForeignPackage {
            namespace: namespace.to_owned(),
            import: spec.crate_name.clone(),
            digest: kdlith_engine::wire::WireSchema::new(used.as_ref()).digest(),
            checks_uses: used.uses.iter().any(|decl| decl.typed),
            types: resolved
                .reused()
                .map(|sym| definition.names.resolve(sym).to_owned())
                .collect(),
            definition: used.clone(),
        });
    }
    let warnings = settings
        .externs
        .iter()
        .filter(|spec| !packages.iter().any(|p| p.namespace == spec.namespace))
        .map(|spec| {
            format!(
                "--extern {}={} names a namespace no typed use of the schema declares",
                spec.namespace, spec.crate_name
            )
        })
        .collect();
    Ok(Plan {
        warnings,
        crate_version: None,
        record_digest: false,
        externs: Vec::new(),
        definition_digest: definition.digest(),
        backend: Backend::Shared,
        embedded: Some(embedded(definition, settings, true)?),
        packages,
    })
}

/// The path of the first use of `definition`, or of a definition it
/// resolves to, that did not resolve.
fn unresolved_use(definition: &Definition, depth: usize) -> Option<String> {
    if depth >= MAX_USE_DEPTH {
        return None;
    }
    definition
        .uses
        .iter()
        .find_map(|decl| match &decl.resolved {
            None => Some(decl.path.clone()),
            Some(resolved) => unresolved_use(&resolved.definition, depth + 1),
        })
}

/// Every resolved use of `definition`, and of the definitions they
/// resolve to, each before its own.
fn resolved_uses<'d>(definition: &'d Definition, depth: usize, out: &mut Vec<&'d ResolvedUse>) {
    if depth >= MAX_USE_DEPTH {
        return;
    }
    for decl in &definition.uses {
        if let Some(resolved) = &decl.resolved {
            out.push(resolved);
            resolved_uses(&resolved.definition, depth + 1, out);
        }
    }
}

pub(crate) fn rejected(record: DiagnosticRecord) -> Error {
    Error::DefinitionRejected {
        records: vec![record],
    }
}

/// The digest of the tree a use was read from, as a manifest's `#@ use`
/// line records it: the definition's summary digest when the tree has
/// none.
fn tree_digest(resolved: &ResolvedUse) -> String {
    match resolved.entry.digest() {
        Ok(digest) => digest.to_owned(),
        Err(_) => format!("summary:{}", resolved.definition.digest()),
    }
}

/// Every typed use of `definition`, and of the definitions they resolve
/// to, in declaration order, each before its own: the path of
/// namespaces from `definition` down, the use, and its resolution.
fn typed_uses<'d>(
    definition: &'d Definition,
    prefix: &str,
    depth: usize,
    out: &mut Vec<(String, &'d UseDecl, &'d ResolvedUse)>,
) {
    if depth >= MAX_USE_DEPTH {
        return;
    }
    for decl in definition.uses.iter().filter(|decl| decl.typed) {
        let Some(resolved) = &decl.resolved else {
            continue;
        };
        let path = format!("{prefix}{}", definition.names.resolve(decl.namespace));
        out.push((path.clone(), decl, resolved));
        typed_uses(&resolved.definition, &format!("{path}."), depth + 1, out);
    }
}

/// The `KDLITH-GEN010` refusal of an extern crate whose manifest does
/// not record `used` as it resolves now.
fn check_definition(
    crate_name: &str,
    namespace: &str,
    dir: &Path,
    used: &Definition,
) -> Result<(), Error> {
    let recorded = recorded_definition(&dir.join(MANIFEST_NAME));
    let Some(reason) = differs(&recorded, used) else {
        return Ok(());
    };
    let expected = format!(
        "definition {:?} version={:?} digest={:?}",
        used.name,
        used.version.as_deref().unwrap_or("-"),
        used.digest()
    );
    let shown = recorded
        .as_ref()
        .map_or_else(|| "no definition".to_owned(), Recorded::describe);
    Err(rejected(record(
        MISMATCH,
        &[crate_name, namespace, &shown, &used.name, &expected, reason],
    )))
}

/// The `KDLITH-GEN010` refusal of an extern crate whose manifest does
/// not record one of the used schema's own typed uses as it resolves
/// now: the crate's types were generated against another definition
/// there. The use is compared by its version and definition digest,
/// not its tree digest: a change in the tree that leaves the definition
/// alone (an unrelated file, a link read one way or the other) changes
/// no type, and each use below it is compared on its own line.
fn check_use(
    crate_name: &str,
    namespace: &str,
    recorded: &[(String, String)],
    pin: &TransitiveUse,
    used: &Definition,
) -> Result<(), Error> {
    let expected = format!(
        "use {} version={} definition={}",
        pin.path,
        crate::manifest::quoted(&pin.version),
        crate::manifest::quoted(&pin.definition_digest)
    );
    let found = recorded.iter().find(|(path, _)| *path == pin.path);
    let reason = match found {
        None => "the crate records no such use: regenerate it with this kdlith",
        Some((_, line)) => match (field(line, "version"), field(line, "definition")) {
            (_, None) => {
                "the crate records no definition digest for this use: regenerate it with \
                 this kdlith"
            }
            (Some(version), Some(digest))
                if version == pin.version && digest == pin.definition_digest =>
            {
                return Ok(());
            }
            _ => {
                "the crate was generated against another definition of the schema this use \
                 names: regenerate the crates from the bottom up, that schema's own crate first"
            }
        },
    };
    let shown = found.map_or_else(|| format!("no use {}", pin.path), |(_, line)| line.clone());
    let label = format!("{namespace}.{}", pin.path);
    Err(rejected(record(
        MISMATCH,
        &[crate_name, &label, &shown, &used.name, &expected, reason],
    )))
}

/// A manifest's `#@ use` line, without its `#@ ` prefix: the path, the
/// version the use states, the digest of its tree, and the digest of the
/// definition it resolves to.
pub(crate) fn use_line(path: &str, version: &str, digest: &str, definition: &str) -> String {
    format!(
        "use {path} version={} digest={} definition={}",
        crate::manifest::quoted(version),
        crate::manifest::quoted(digest),
        crate::manifest::quoted(definition)
    )
}

/// The value of the quoted field `key="…"` of a provenance line.
fn field(line: &str, key: &str) -> Option<String> {
    let start = line.find(&format!(" {key}=\""))? + key.len() + 2;
    let rest = &line[start..];
    let mut end = None;
    let mut escaped = false;
    for (at, c) in rest.char_indices().skip(1) {
        match c {
            '\\' if !escaped => escaped = true,
            '"' if !escaped => {
                end = Some(at);
                break;
            }
            _ => escaped = false,
        }
    }
    unquote(&rest[..=end?])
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

/// The names of the crates the crate at `dir` depends on: the keys of
/// its `Cargo.toml`'s `[dependencies]` table, and the tables named
/// `[dependencies.NAME]`, as a generated manifest spells them. kdlith
/// links no TOML library, so this reads a generated crate's plain lines
/// only: a quoted key, a `package =` rename and a `[target.….dependencies]`
/// table are missed, and a hand-written crate spelling its dependency so
/// can be refused as not depending on it (`KDLITH-GEN015`).
fn dependency_names(dir: &Path) -> Vec<String> {
    let Ok(text) = std::fs::read_to_string(dir.join("Cargo.toml")) else {
        return Vec::new();
    };
    let mut names = Vec::new();
    let mut in_dependencies = false;
    for line in text.lines() {
        let line = line.trim();
        if let Some(table) = line.strip_prefix('[') {
            let table = table.trim_end_matches(']');
            in_dependencies = table == "dependencies";
            if let Some(name) = table.strip_prefix("dependencies.") {
                names.push(name.trim().to_owned());
            }
        } else if in_dependencies && let Some((key, _)) = line.split_once('=') {
            let key = key.trim();
            if !key.is_empty() && !key.starts_with('#') {
                names.push(key.split('.').next().unwrap_or(key).to_owned());
            }
        }
    }
    names
}

/// The uses an extern crate's manifest records, each as its path and its
/// line without the `#@ ` prefix.
fn recorded_uses(manifest: &Path) -> Vec<(String, String)> {
    let Ok(text) = std::fs::read_to_string(manifest) else {
        return Vec::new();
    };
    text.lines()
        .filter_map(|line| line.strip_prefix("#@ "))
        .filter_map(|line| {
            let path = line.strip_prefix("use ")?.split(' ').next()?;
            Some((path.to_owned(), line.to_owned()))
        })
        .collect()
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
