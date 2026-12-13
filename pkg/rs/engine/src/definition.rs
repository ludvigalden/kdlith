//! A compiled meta-schema or schema definition: the catalogs plus the
//! declarations later compile stages consume.

use std::path::{Component, Path, PathBuf};

use kdlith_diagnostic::DiagnosticRecord;
pub use kdlith_model::{DuplicateTreatment, MissingRequirement, ResolutionSelection};
use kdlith_runtime::{Repeated, default_host};

use crate::bindings::BindingCatalog;
use crate::diag::Site;
use crate::names::{Names, Sym};
use crate::plan::ProcessingPlan;
use crate::symbols::SymbolCatalog;
use crate::types::{TypeCatalog, TypeExpr, TypeId};

/// The name reserved for the meta-schema: the schema every schema
/// definition, its own included, is written in.
pub const META_SCHEMA_NAME: &str = "schema";

/// Which authoring level a definition belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum DefinitionKind {
    MetaSchema,
    Schema,
}

impl DefinitionKind {
    /// The root node every definition document opens with: the
    /// meta-schema is the schema named [`META_SCHEMA_NAME`].
    pub fn root_name(self) -> &'static str {
        "schema"
    }

    /// The kind a definition root named `name` declares.
    pub fn of_name(name: &str) -> Self {
        if name == META_SCHEMA_NAME {
            DefinitionKind::MetaSchema
        } else {
            DefinitionKind::Schema
        }
    }

    pub(crate) fn origin(self) -> &'static str {
        match self {
            DefinitionKind::MetaSchema => "meta-schema-definition",
            DefinitionKind::Schema => "schema-definition",
        }
    }
}

/// How much of a definition's checking runs.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum CheckScope {
    /// Syntax, constructs, and bindings of the named documents alone:
    /// the checks one document supports while it streams. Imports are
    /// recorded but not followed, and nothing is linked.
    Local,
    /// Additionally resolve imports, link every reference across the
    /// contributing documents, and check self-description.
    #[default]
    Complete,
}

impl CheckScope {
    pub fn name(self) -> &'static str {
        match self {
            CheckScope::Local => "local",
            CheckScope::Complete => "complete",
        }
    }
}

/// One definition compiled from its contributing documents. Records are
/// processed against these tables; the definition's KDL is never read
/// again.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Definition {
    pub kind: DefinitionKind,
    pub name: String,
    pub version: Option<String>,
    /// The contributing documents' paths, indexed by [`Site::document`].
    pub documents: Vec<String>,
    /// The contributing documents' texts, in the same order as
    /// [`Definition::documents`]: the bytes each document compiled from,
    /// so a consumer (generation) can snapshot them without re-reading
    /// the working tree.
    pub texts: Vec<String>,
    pub names: Names,
    pub types: TypeCatalog,
    pub bindings: BindingCatalog,
    pub symbols: SymbolCatalog,
    pub plan: ProcessingPlan,
    pub slots: Vec<SlotDecl>,
    pub imports: Vec<ImportDecl>,
    pub profiles: Vec<ProfileDecl>,
    /// The locations rule the schema root declares: the patterns its
    /// own imports, and the imports of data no profile governs, admit.
    pub locations: Option<LocationsDecl>,
    /// The layout rule the schema root declares: how the documents it
    /// reads are formatted. Metadata only.
    pub layout: Option<crate::bindings::LayoutDecl>,
    pub references: Vec<ReferenceDecl>,
    /// The schema-level annotations the schema declares, in declaration
    /// order. Meta-schema definitions declare none: the declaration node's
    /// parent is the schema root.
    pub annotations: Vec<AnnotationDecl>,
    /// The declared contribution-resolution policy, when the schema
    /// declares one. The engine compiles and holds it; the registered
    /// resolver applies it.
    pub resolution: Option<ResolutionPolicyDecl>,
    /// The secret-provider descriptors the schema declares. Descriptor
    /// data only: nothing in the engine or its processors ever executes
    /// a provider command.
    pub providers: Vec<ProviderDecl>,
    /// The declared source-context block, when the schema declares one.
    pub source_context: Option<SourceContextDecl>,
    pub document_rule: Option<DocumentRule>,
    /// The schemas this one uses, in declaration order. A used schema
    /// compiles as its own definition: its declarations never join this
    /// one's catalogs, and its types are reached only as
    /// `NAMESPACE.TypeName`.
    pub uses: Vec<UseDecl>,
    /// The checks this definition passed.
    pub scope: CheckScope,
    /// The advisory diagnostics its compilation raised, in detection
    /// order. They never fail a compilation and stay out of the digest.
    pub notes: Vec<DiagnosticRecord>,
    /// What binding derives from the catalogs above, built on first use
    /// and shared by every document the definition binds.
    pub(crate) runtime: crate::bind::RuntimeCell,
}

/// One schema use: the namespace a schema reaches another schema's
/// types through, as written, and the used schema once it resolved.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct UseDecl {
    /// The `as=` namespace, in this definition's names.
    pub namespace: Sym,
    /// The used schema's root document, as written.
    pub path: String,
    /// The used schema's root version this schema was written against,
    /// as written.
    pub version: String,
    pub site: Site,
    /// Whether some type expression names the namespace (typed reuse).
    pub typed: bool,
    /// The used schema, once resolved: a typed use resolves when the
    /// schema compiles; an untyped one only when a load asks for every
    /// use (`vet schema`).
    pub resolved: Option<ResolvedUse>,
}

impl UseDecl {
    pub(crate) fn new(namespace: Sym, path: String, version: String, site: Site) -> Self {
        Self {
            namespace,
            path,
            version,
            site,
            typed: false,
            resolved: None,
        }
    }
}

/// A use's schema, compiled as its own definition, and where it was read.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct ResolvedUse {
    pub definition: std::sync::Arc<Definition>,
    pub entry: crate::uses::UseEntry,
    /// Each qualified type name the schema writes, interned in the
    /// using definition, to the used definition's own symbol for it.
    pub(crate) types: std::collections::BTreeMap<Sym, Sym>,
}

impl ResolvedUse {
    /// The type names the using schema reuses from this one, in its own
    /// names, in name order.
    pub fn reused(&self) -> impl Iterator<Item = Sym> + '_ {
        self.types.keys().copied()
    }

    pub(crate) fn new(
        definition: std::sync::Arc<Definition>,
        entry: crate::uses::UseEntry,
    ) -> Self {
        Self {
            definition,
            entry,
            types: std::collections::BTreeMap::new(),
        }
    }
}

impl Definition {
    /// The use whose namespace is `namespace`, if the definition declares
    /// one.
    pub fn used(&self, namespace: &str) -> Option<&UseDecl> {
        let sym = self.names.get(namespace)?;
        self.uses.iter().find(|decl| decl.namespace == sym)
    }

    /// The used definition and type the qualified name `namespace.name`
    /// resolves to, both symbols in this definition's names; `None`
    /// until the use resolved, or when the used schema declares no such
    /// type.
    pub fn foreign_type(&self, namespace: Sym, name: Sym) -> Option<(&Definition, TypeId)> {
        let decl = self.uses.iter().find(|decl| decl.namespace == namespace)?;
        let resolved = decl.resolved.as_ref()?;
        let foreign = resolved.definition.as_ref();
        let sym = match resolved.types.get(&name) {
            Some(sym) => *sym,
            None => foreign.names.get(self.names.resolve(name))?,
        };
        Some((foreign, foreign.types.lookup(sym)?))
    }

    /// The locations rule imports evaluate under for an invocation
    /// selecting `profile`: the nearest rule along the profile's chain,
    /// else the schema root's. `None` admits literal locations only.
    pub fn locations_for(&self, profile: Option<Sym>) -> Option<&LocationsDecl> {
        profile
            .and_then(|named| self.effective_locations(named))
            .or(self.locations.as_ref())
    }

    /// Select the profiles one entry document binds under, in the one
    /// total order every reading path shares: the explicitly `named`
    /// profile; else the listed profile `set`; else the first declared
    /// match rule `path` satisfies, taking profiles in declaration order
    /// and each profile's effective rules in order; else the schema's
    /// default profile; else nothing (`KDLITH-SCH011`). An explicit
    /// name, or a set member, the schema does not declare selects
    /// nothing and never falls through.
    ///
    /// A listed set resolves among its own members, in listed order:
    /// every member whose effective match rules `path` satisfies
    /// applies; when none does, the member carrying the schema's
    /// default mark applies; when none carries it, nothing is selected
    /// (`KDLITH-SCH011`). A set resolving to one member selects it
    /// exactly as naming it would.
    ///
    /// Match rules compare `path` as [`match_path`] makes it relative to
    /// the current directory; [`Definition::select_profile_at`] names the
    /// root. The path is the only input inference reads: document
    /// content is never consulted.
    pub fn select_profile(
        &self,
        named: Option<&str>,
        set: &[String],
        path: &str,
    ) -> ProfileSelection {
        self.select_profile_at(named, set, path, None)
    }

    /// [`Definition::select_profile`] with match rules comparing `path`
    /// relative to `root`, or to the current directory when `root` is
    /// `None`, so one document selects one profile however the
    /// invocation spells its path.
    pub fn select_profile_at(
        &self,
        named: Option<&str>,
        set: &[String],
        path: &str,
        root: Option<&Path>,
    ) -> ProfileSelection {
        self.select_profile_in(
            named,
            set,
            path,
            root,
            default_host().working_dir().as_deref(),
        )
    }

    /// [`Definition::select_profile_at`] with relative paths made
    /// absolute against `base` ([`match_path_in`]).
    pub fn select_profile_in(
        &self,
        named: Option<&str>,
        set: &[String],
        path: &str,
        root: Option<&Path>,
        base: Option<&Path>,
    ) -> ProfileSelection {
        if let Some(name) = named {
            return match self.declared_profile(name) {
                Some(sym) => ProfileSelection::Selected(sym),
                None => ProfileSelection::Unselected {
                    named: Some(name.to_owned()),
                },
            };
        }
        let path = match_path_in(path, root, base);
        if !set.is_empty() {
            return self.select_from_set(set, &path);
        }
        if self.profiles.is_empty() {
            return ProfileSelection::Unprofiled;
        }
        for profile in &self.profiles {
            if self.applies(profile.name, &path) {
                return ProfileSelection::Selected(profile.name);
            }
        }
        match self.profiles.iter().find(|profile| profile.default) {
            Some(profile) => ProfileSelection::Selected(profile.name),
            None => ProfileSelection::Unselected { named: None },
        }
    }

    /// The set arm of [`Definition::select_profile`]: every member must
    /// be declared, then the members' rules apply, else the member
    /// marked default, else nothing. A member listed twice counts once,
    /// at its first position.
    fn select_from_set(&self, set: &[String], path: &str) -> ProfileSelection {
        let mut members: Vec<Sym> = Vec::with_capacity(set.len());
        for name in set {
            match self.declared_profile(name) {
                Some(sym) if !members.contains(&sym) => members.push(sym),
                Some(_) => {}
                None => {
                    return ProfileSelection::Unselected {
                        named: Some(name.clone()),
                    };
                }
            }
        }
        let applicable: Vec<Sym> = members
            .iter()
            .copied()
            .filter(|member| self.applies(*member, path))
            .collect();
        let chosen = if !applicable.is_empty() {
            applicable
        } else if let Some(default) = members
            .iter()
            .copied()
            .find(|member| self.profile(*member).is_some_and(|p| p.default))
        {
            vec![default]
        } else {
            return ProfileSelection::Unselected { named: None };
        };
        match chosen.as_slice() {
            [one] => ProfileSelection::Selected(*one),
            _ => ProfileSelection::Set(chosen),
        }
    }

    /// The symbol of the declared profile spelled `name`.
    pub(crate) fn declared_profile(&self, name: &str) -> Option<Sym> {
        self.names
            .get(name)
            .and_then(|sym| self.profile(sym))
            .map(|profile| profile.name)
    }

    /// Whether any effective match rule of `name` matches `path`.
    fn applies(&self, name: Sym, path: &str) -> bool {
        self.effective_rules(name)
            .iter()
            .any(|rule| rule.matches(path))
    }

    /// The declared profile named `name`.
    pub fn profile(&self, name: Sym) -> Option<&ProfileDecl> {
        self.profiles.iter().find(|profile| profile.name == name)
    }

    /// The `extends` chain of `name`: the profile itself, then each
    /// declared profile it extends in turn. The walk stops at an
    /// undeclared parent and before a profile already on the chain, so
    /// it terminates even on a definition whose cycles were not checked.
    pub fn profile_chain(&self, name: Sym) -> Vec<&ProfileDecl> {
        let mut chain: Vec<&ProfileDecl> = Vec::new();
        let mut next = self.profile(name);
        while let Some(profile) = next {
            if chain.iter().any(|seen| seen.name == profile.name) {
                break;
            }
            chain.push(profile);
            next = profile.extends.and_then(|parent| self.profile(parent));
        }
        chain
    }

    /// The root types `name` admits once composed along its chain: the
    /// union of its own and every ancestor's roots, own first; `None`
    /// (every declared root) when any profile on the chain declares no
    /// roots.
    pub fn effective_roots(&self, name: Sym) -> Option<Vec<Sym>> {
        let chain = self.profile_chain(name);
        if chain.is_empty() {
            return None;
        }
        let mut roots: Vec<Sym> = Vec::new();
        for profile in chain {
            for root in profile.roots.as_ref()? {
                if !roots.contains(root) {
                    roots.push(*root);
                }
            }
        }
        Some(roots)
    }

    /// The match rules of `name` composed along its chain: its own in
    /// written order, then each ancestor's in turn.
    pub fn effective_rules(&self, name: Sym) -> Vec<&MatchRule> {
        self.profile_chain(name)
            .into_iter()
            .flat_map(|profile| profile.rules.iter())
            .collect()
    }

    /// The locations rule `name` declares: its own, else the nearest
    /// ancestor's.
    pub fn effective_locations(&self, name: Sym) -> Option<&LocationsDecl> {
        self.profile_chain(name)
            .into_iter()
            .find_map(|profile| profile.locations.as_ref())
    }
}

/// A typed context slot.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct SlotDecl {
    pub name: Sym,
    pub ty: TypeExpr,
    pub namespace: Option<Sym>,
    pub description: Option<String>,
    /// How an accumulating set combines with the value the slot already
    /// holds; `None` leaves sets plain.
    pub accumulate: Option<AccumulateOp>,
    /// How a `merge` accumulation treats a key the held map already
    /// carries; `Reject` for every slot that does not merge.
    pub merge_duplicates: MergeDuplicates,
    /// How a plain set reaching an occupied slot is treated.
    pub duplicates: SlotDuplicates,
    /// The layer order of a layered slot, highest precedence first;
    /// empty for every other slot.
    pub layers: Vec<Sym>,
    pub site: Site,
}

/// How a set reaching a slot that already holds a value is treated when
/// the slot does not accumulate. The fail-closed default rejects.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum SlotDuplicates {
    /// A second value is rejected (`KDLITH-CTX006`).
    #[default]
    Reject,
    /// A second value equal to the held one is a no-op success; a
    /// different one is rejected exactly as `reject` rejects it.
    RejectDifferent,
    /// The later value replaces the held one.
    LastWins,
    /// A higher layer's value replaces a lower layer's; a lower layer's
    /// later value leaves the held value in place; a second value within
    /// one layer, or meeting a held value without a layer, is rejected.
    Layered,
}

impl SlotDuplicates {
    pub fn from_name(name: &str) -> Option<Self> {
        Some(match name {
            "reject" => SlotDuplicates::Reject,
            "reject-different" => SlotDuplicates::RejectDifferent,
            "last-wins" => SlotDuplicates::LastWins,
            "layered" => SlotDuplicates::Layered,
            _ => return None,
        })
    }

    pub fn name(self) -> &'static str {
        match self {
            SlotDuplicates::Reject => "reject",
            SlotDuplicates::RejectDifferent => "reject-different",
            SlotDuplicates::LastWins => "last-wins",
            SlotDuplicates::Layered => "layered",
        }
    }
}

/// How a `merge` accumulation treats a key contributed twice. The
/// fail-closed default rejects.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum MergeDuplicates {
    /// A key contributed twice is a duplicate-key rejection
    /// (`KDLITH-BND006`), never a silent overwrite.
    #[default]
    Reject,
    /// The later entry replaces the held entry's value, keeping the
    /// key's first position.
    LastWins,
}

impl MergeDuplicates {
    pub fn from_name(name: &str) -> Option<Self> {
        Some(match name {
            "reject" => MergeDuplicates::Reject,
            "last-wins" => MergeDuplicates::LastWins,
            _ => return None,
        })
    }

    pub fn name(self) -> &'static str {
        match self {
            MergeDuplicates::Reject => "reject",
            MergeDuplicates::LastWins => "last-wins",
        }
    }
}

/// How an accumulating effect combines with the slot's incoming value.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum AccumulateOp {
    /// Concatenate lists in effect order; for list-typed slots.
    Append,
    /// Combine maps key-wise under the slot's declared merge duplicate
    /// treatment.
    Merge,
}

impl AccumulateOp {
    pub fn from_name(name: &str) -> Option<Self> {
        Some(match name {
            "append" => AccumulateOp::Append,
            "merge" => AccumulateOp::Merge,
            _ => return None,
        })
    }

    pub fn name(self) -> &'static str {
        match self {
            AccumulateOp::Append => "append",
            AccumulateOp::Merge => "merge",
        }
    }
}

/// A source import as written; the loader resolves it before compiling.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct ImportDecl {
    pub path: String,
    /// The projection tokens, as written: each names a declared slot,
    /// or a declared namespace standing for every slot in it.
    pub project: Vec<Sym>,
    pub repeated: Repeated,
    /// The namespace an `as=NAME` import carries, if any: the imported
    /// declarations are reachable through the namespace and not by their
    /// unqualified names.
    pub namespace: Option<Sym>,
    pub site: Site,
}

/// A document profile: a named selection of root types. The invocation
/// selects one per entry document from invocation context (see
/// [`Definition::select_profile`]), never from document content.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct ProfileDecl {
    pub name: Sym,
    /// The profile this one extends, as declared; its effective roots,
    /// match rules, and locations rule compose along the chain.
    pub extends: Option<Sym>,
    /// Whether the profile is the schema's default. Never inherited.
    pub default: bool,
    /// The root types the profile itself admits; `None` admits every
    /// declared root.
    pub roots: Option<Vec<Sym>>,
    /// The locations rule the profile itself declares.
    pub locations: Option<LocationsDecl>,
    /// The match rules the profile itself declares, in written order.
    pub rules: Vec<MatchRule>,
    pub site: Site,
}

/// What a profile match rule compares against the source path.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum MatchKind {
    /// The path's trailing components equal the text's components.
    PathSuffix,
    /// The path's leading components equal the text's components.
    PathPrefix,
    /// The path's final component, extension included, equals the text.
    FileName,
}

impl MatchKind {
    pub fn from_name(name: &str) -> Option<Self> {
        Some(match name {
            "path-suffix" => MatchKind::PathSuffix,
            "path-prefix" => MatchKind::PathPrefix,
            "file-name" => MatchKind::FileName,
            _ => return None,
        })
    }

    pub fn name(self) -> &'static str {
        match self {
            MatchKind::PathSuffix => "path-suffix",
            MatchKind::PathPrefix => "path-prefix",
            MatchKind::FileName => "file-name",
        }
    }
}

/// One declared profile match rule.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct MatchRule {
    pub kind: MatchKind,
    pub text: String,
}

impl MatchRule {
    pub fn new(kind: MatchKind, text: impl Into<String>) -> Self {
        Self {
            kind,
            text: text.into(),
        }
    }

    /// Whether the rule matches `path`, a source path as [`match_path`]
    /// makes it root-relative. Both sides split into components on `/` and `\`,
    /// and comparison is exact.
    pub fn matches(&self, path: &str) -> bool {
        let path: Vec<&str> = components(path).collect();
        match self.kind {
            MatchKind::FileName => path.last().is_some_and(|last| *last == self.text),
            MatchKind::PathSuffix => {
                let text: Vec<&str> = components(&self.text).collect();
                path.ends_with(&text)
            }
            MatchKind::PathPrefix => {
                let text: Vec<&str> = components(&self.text).collect();
                path.starts_with(&text)
            }
        }
    }
}

fn components(path: &str) -> impl Iterator<Item = &str> {
    path.split(['/', '\\'])
}

/// The path profile match rules compare for an entry spelled `shown`:
/// made absolute against the default host's working directory and
/// lexically normalized (`.` dropped, `..` taking back the component
/// before it, no symlink resolved), then relative to `root` — itself
/// resolved the same way, the working directory when `None` — joined
/// with `/`. An entry outside the root keeps its normalized absolute
/// path, so only rules that read trailing components can match it.
/// [`match_path_in`] names the base.
pub fn match_path(shown: &str, root: Option<&Path>) -> String {
    match_path_in(shown, root, default_host().working_dir().as_deref())
}

/// [`match_path`] with relative paths made absolute against `base`
/// instead of the process's working directory, which a WASI process
/// does not have: a reading takes it from its host
/// ([`kdlith_runtime::HostFs::working_dir`]). Without a base a relative
/// path stays relative and is compared as it is spelled.
pub fn match_path_in(shown: &str, root: Option<&Path>, base: Option<&Path>) -> String {
    let cwd = base;
    let absolute = |path: &Path| match cwd {
        Some(cwd) if path.is_relative() => normalized(&cwd.join(path)),
        _ => normalized(path),
    };
    let entry = absolute(Path::new(shown));
    let under = match root {
        Some(root) => Some(absolute(root)),
        None => cwd.map(normalized),
    };
    let relative = under
        .as_deref()
        .and_then(|base| entry.strip_prefix(base).ok())
        .unwrap_or(&entry);
    let mut out = String::new();
    for component in relative.components() {
        match component {
            Component::RootDir => out.push('/'),
            Component::Prefix(prefix) => out.push_str(&prefix.as_os_str().to_string_lossy()),
            other => {
                if !out.is_empty() && !out.ends_with('/') {
                    out.push('/');
                }
                out.push_str(&other.as_os_str().to_string_lossy());
            }
        }
    }
    out
}

/// `path` with `.` components dropped and each `..` taking back the
/// normal component before it; a `..` with none before it is kept on a
/// relative path and dropped at a root.
fn normalized(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => match out.components().next_back() {
                Some(Component::Normal(_)) => {
                    out.pop();
                }
                Some(Component::RootDir | Component::Prefix(_)) => {}
                _ => out.push(".."),
            },
            other => out.push(other),
        }
    }
    out
}

/// The profiles selected for one entry document, by
/// [`Definition::select_profile`]. Documents an import reaches bind
/// under their importing entry's selection.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum ProfileSelection {
    /// The definition declares no profiles and none was named: every
    /// declared root is admitted.
    Unprofiled,
    /// The one selected profile.
    Selected(Sym),
    /// Two or more profiles of a listed set applied together, in listed
    /// order: a node declared under any of them, or under a profile any
    /// of them extends, is admitted, and their effective roots compose
    /// as a union.
    Set(Vec<Sym>),
    /// Nothing was selected (`KDLITH-SCH011`): the explicit name or the
    /// undeclared set member as the invocation spelled it, if one was
    /// given.
    Unselected { named: Option<String> },
}

impl ProfileSelection {
    /// The selected profile, or the first member of a selected set:
    /// the profile whose effective locations rule governs imports.
    pub fn profile(&self) -> Option<Sym> {
        self.members().first().copied()
    }

    /// Every active profile, in selection order; empty when none is
    /// selected.
    pub fn members(&self) -> &[Sym] {
        match self {
            ProfileSelection::Selected(sym) => std::slice::from_ref(sym),
            ProfileSelection::Set(members) => members,
            _ => &[],
        }
    }
}

/// The pattern syntax a locations rule admits.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct Patterns {
    pub star: bool,
    pub doublestar: bool,
    pub braces: bool,
}

/// A locations rule: the pattern syntax import locations may use.
/// Matches are ordered by their portable path bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct LocationsDecl {
    pub patterns: Patterns,
    /// `true` when a pattern matching zero documents is allowed to
    /// resolve to nothing; otherwise it does not resolve.
    pub allow_empty: bool,
    pub site: Site,
}

/// A named reference type: how a reference of this name parses, looks
/// up, and qualifies its target.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct ReferenceDecl {
    pub name: Sym,
    /// The type of declaration the reference targets; its identity
    /// domain.
    pub target: Sym,
    /// Further declaration types the reference resolves to in its
    /// lookup domain, in the order written; the target stays the type
    /// whose identity composition qualifies the reference.
    pub also_targets: Vec<Sym>,
    /// The registered syntax codec that parses the reference's spelling,
    /// and the reference namespace a decoded identity belongs to when
    /// the codec declares one.
    pub codec: Option<Sym>,
    pub namespace: Option<Sym>,
    /// The lookup domain, when it differs from the target's.
    pub lookup: Option<Sym>,
    pub qualification: Qualification,
    /// The context slot supplying an unqualified reference's qualifier:
    /// `None` is the default `namespace` slot. A field's own
    /// `qualify-from` overrides it for that field.
    pub qualify_from: Option<Sym>,
    pub qualifiers: Vec<QualifierDecl>,
    /// The open-world arm, when the reference type declares one.
    pub open_world: Option<OpenWorldDecl>,
    pub site: Site,
}

/// The open-world arm a reference type declares: a reference that
/// resolves to no declaration links as external when the declaration
/// its outermost identity segment names holds one of the arm's values
/// in the member the arm names — the declaration's members are defined
/// upstream, so the reference cannot resolve in any reading of this
/// tree.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct OpenWorldDecl {
    /// The identity field the outermost segment fills; resolved at
    /// compile from the target's identity composition.
    pub system_field: Sym,
    /// How many identity fields the target composes; the outermost
    /// segment is the reference's first name segment only when the
    /// reference spells every one.
    pub identity_len: usize,
    /// The member field of the named declaration whose value marks it
    /// defined upstream.
    pub system_member: Sym,
    /// The member values that admit external linking.
    pub values: Vec<String>,
    pub site: Site,
}

/// A schema-level annotation: the name node declarations may attach, the
/// scalar type every value is checked against, and whether every node
/// declaration must carry it.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct AnnotationDecl {
    pub name: Sym,
    /// The scalar type every value is checked against: a built-in scalar
    /// or a declared string or enum type. A non-scalar type is rejected
    /// when the definition compiles.
    pub ty: TypeExpr,
    /// Whether the annotation is total: every node declaration carries
    /// it, and one missing it is rejected.
    pub required: bool,
    pub site: Site,
}

/// How a reference qualifies its target.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Qualification {
    /// The reference spells its qualification completely.
    Explicit,
    /// The reference may take missing qualifiers from context.
    ExplicitOrContext,
    /// The reference may resolve through an import namespace or context.
    ImportedOrContext,
    /// The reference may take missing qualifiers from a sibling field
    /// of the same record.
    ExplicitOrSibling,
}

impl Qualification {
    pub fn from_name(name: &str) -> Option<Self> {
        Some(match name {
            "explicit" => Qualification::Explicit,
            "explicit-or-context" => Qualification::ExplicitOrContext,
            "imported-or-context" => Qualification::ImportedOrContext,
            "explicit-or-sibling" => Qualification::ExplicitOrSibling,
            _ => return None,
        })
    }

    pub fn name(self) -> &'static str {
        match self {
            Qualification::Explicit => "explicit",
            Qualification::ExplicitOrContext => "explicit-or-context",
            Qualification::ImportedOrContext => "imported-or-context",
            Qualification::ExplicitOrSibling => "explicit-or-sibling",
        }
    }
}

/// One declared qualifier of a reference.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct QualifierDecl {
    pub name: Sym,
    /// The qualifier's declared type; `None` when the qualifier names a
    /// sibling field instead. Exactly one of `ty` and `from_field`.
    pub ty: Option<TypeExpr>,
    /// The record field a sibling-qualified reference takes its
    /// qualifying segments from.
    pub from_field: Option<Sym>,
    /// A declared qualifier is required unless it says otherwise.
    pub required: bool,
    pub site: Site,
}

/// Rules over the root nodes of the documents a definition reads.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct DocumentRule {
    pub first: Option<Vec<Sym>>,
    pub following: Vec<Sym>,
    pub site: Site,
}

/// The declared contribution-resolution policy: the registered resolver
/// that resolves the schema's contributions across layers, and the
/// descriptors of how it applies. The engine compiles and holds the
/// policy; resolution itself belongs to the resolver the processor
/// registers, never to the engine.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct ResolutionPolicyDecl {
    /// The registered resolver the policy names; a resolver the processor
    /// does not install fails closed at compile time.
    pub resolver: Sym,
    /// The layer names in precedence order, highest first. Absent means
    /// the resolver applies its own layer ordering.
    pub layers: Vec<String>,
    /// How multiple contributions to one target combine.
    pub selection: ResolutionSelection,
    /// How a layer contributing the same target twice is treated.
    pub duplicates: DuplicateTreatment,
    /// Whether a target no contribution reaches is an error.
    pub missing: MissingRequirement,
    pub site: Site,
}

/// A secret provider as declared: descriptor data only. Nothing in the
/// engine or its processors ever executes `command` or reinterprets it as
/// a shell command string; the list preserves argument boundaries.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct ProviderDecl {
    pub id: String,
    pub ttl: Option<u64>,
    pub command: Vec<String>,
    pub site: Site,
}

/// The declared source-context block: fields derived from source
/// metadata, applied under the declared mode before the document's first
/// semantic node with their origin recorded in provenance.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct SourceContextDecl {
    pub mode: SourceContextMode,
    pub fields: Vec<SourceFieldDecl>,
    pub site: Site,
}

/// How derived source-context values relate to values already present.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum SourceContextMode {
    /// The derived values apply before any control.
    Initial,
    /// The derived values supply slots only where none is set.
    Fallback,
    /// The derived value applies; an explicit value that later reads the
    /// slot under policy fixed must agree with it.
    Fixed,
}

impl SourceContextMode {
    pub fn from_name(name: &str) -> Option<Self> {
        Some(match name {
            "initial" => SourceContextMode::Initial,
            "fallback" => SourceContextMode::Fallback,
            "fixed" => SourceContextMode::Fixed,
            _ => return None,
        })
    }

    pub fn name(self) -> &'static str {
        match self {
            SourceContextMode::Initial => "initial",
            SourceContextMode::Fallback => "fallback",
            SourceContextMode::Fixed => "fixed",
        }
    }
}

/// One source-context field: the slot it feeds, the type its derived
/// value is validated against, and the registered source-metadata
/// providers it derives from.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct SourceFieldDecl {
    pub name: Sym,
    pub ty: TypeExpr,
    /// The registered source-metadata providers the value derives from;
    /// `path-stem` is the one this version defines.
    pub sources: Vec<String>,
    pub site: Site,
}
