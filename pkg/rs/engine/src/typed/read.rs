//! The typed reader: reads documents of one definition through the
//! engine's data reader and hands each record and declaration to the
//! processor's handler for its role and type.

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, HashMap};
use std::path::Path;
#[cfg(feature = "typed-wire")]
use std::sync::OnceLock;

use kdlith_diagnostic::{ByteSpan, DiagnosticRecord};
use kdlith_model::{
    Asset, BoundContribution, ExpansionRequest, Field, Identity, ImportRequest, Item, Location,
    NodeId, PendingBinding, Reference, ResolvedContribution, ScopeCompletion, SourceId, SourceSet,
    Value,
};
use kdlith_runtime::{Handlers, SessionError, SlotValue};
use serde::Serialize;

use crate::bindings::Role;
use crate::data::{
    DataReader, Entering, EntrySource, Profiling, ReadOptions, Sides, Source, SourceHome,
};
use crate::definition::{CheckScope, Definition, ProfileSelection};
use crate::link::{
    DuplicateDeclaration, ImportNamespaces, Link, LinkInputs, LinkOutcome, LinkReport, link_reading,
};
use crate::locations::{AssetSet, SourceTree};
use crate::resolution::SharedContributionResolver;
use crate::slot_secrets::SlotSecrets;
use crate::typed::conform;
use crate::value_resolver::SharedResolver;
#[cfg(feature = "typed-wire")]
use crate::wire::{StreamError, WireSchema};
#[cfg(feature = "typed-wire")]
use kdlith_typed::WireRecord;
use kdlith_typed::shape::mismatch;
use kdlith_typed::{Declarations, Fields, FromValue, ItemVariant, Mismatch, Origin, RawKdl, Ref};

/// One item of a typed reading, in stream order.
///
/// Its debug and serialized forms hold no secret, whether the reading asked
/// for them or not: [`TypedItem::contribution`] and the values themselves
/// give one.
#[derive(Clone, Serialize)]
#[serde(tag = "item", content = "data", rename_all = "kebab-case")]
#[non_exhaustive]
pub enum TypedItem<T> {
    /// A document's items follow, up to its scope completion.
    Document {
        source: SourceId,
        path: String,
        /// The document's text, so a compiler consuming the stream can
        /// locate its diagnostics; not part of the item's serialized form.
        #[serde(skip)]
        text: String,
        /// The profiles the document's entry invocation selected, as
        /// [`TypedReader::provenance`] asked for them; empty unless it
        /// was asked for. Not part of the serialized form.
        #[serde(skip)]
        profiles: Vec<String>,
        /// The slots [`TypedReader::capturing`] named, in the order it
        /// named them, each with its value as the document's first node
        /// binds under it; `None` where the slot is unset. Empty unless
        /// capture was asked for.
        #[serde(skip)]
        context: Vec<(String, Option<SlotValue>)>,
    },
    /// A record, read as the processor's type for it.
    Record {
        node: NodeId,
        /// The declared node that bound the record, by name: several
        /// nodes may bind one type. Not part of the item's serialized form.
        #[serde(skip)]
        node_name: String,
        #[serde(rename = "type")]
        type_name: String,
        value: T,
        /// The span of the node the record is; not part of the item's
        /// serialized form.
        #[serde(skip)]
        span: ByteSpan,
        /// Where the record was written, as the bound record carries it.
        #[serde(skip)]
        site: Option<Location>,
        /// The nearest enclosing node whose role yields an item, as the
        /// bound record carries it; `None` at the document's root level.
        #[serde(skip)]
        parent: Option<NodeId>,
        /// The document the record was read from.
        #[serde(skip)]
        origin: Origin,
        /// The slots [`TypedReader::capturing`] named, in the order it
        /// named them, each with its value as the record binds under it;
        /// `None` where the slot is unset. Empty unless capture was asked
        /// for.
        #[serde(skip)]
        context: Vec<(String, Option<SlotValue>)>,
    },
    /// A declaration with its identity, read as the processor's type.
    Declaration {
        node: NodeId,
        /// The declared node that bound the declaration, by name. Not
        /// part of the item's serialized form.
        #[serde(skip)]
        node_name: String,
        identity: Identity,
        #[serde(rename = "type")]
        type_name: String,
        value: T,
        /// The span of the node the declaration is; not part of the
        /// item's serialized form.
        #[serde(skip)]
        span: ByteSpan,
        /// Where the declaration was written, as the bound declaration
        /// carries it.
        #[serde(skip)]
        site: Option<Location>,
        /// The nearest enclosing node whose role yields an item, as the
        /// bound declaration carries it.
        #[serde(skip)]
        parent: Option<NodeId>,
        /// The document the declaration was read from.
        #[serde(skip)]
        origin: Origin,
        /// The slots [`TypedReader::capturing`] named, as on a record.
        #[serde(skip)]
        context: Vec<(String, Option<SlotValue>)>,
    },
    #[serde(serialize_with = "contribution_without_secrets")]
    Contribution(Box<BoundContribution>),
    /// A dependent value kept raw until its referenced declaration is
    /// known; never a validated value.
    #[serde(serialize_with = "pending_without_secrets")]
    PendingBinding(PendingBinding),
    /// An import as written; the imported document's items follow it.
    Import(ImportRequest),
    /// An include written among a definition's like members, as
    /// written: the request is the position marker the compiler's
    /// expansion pass splices at.
    Expansion(ExpansionRequest),
    Diagnostic(Box<DiagnosticRecord>),
    ScopeComplete(ScopeCompletion),
    /// A contribution target the registered contribution resolver
    /// settled, after the reading's documents.
    #[serde(serialize_with = "resolution_without_secrets")]
    Resolution(ResolvedContribution),
    /// The sources the reading used, once, after its documents.
    Sources(SourceSet),
}

impl<T> TypedItem<T> {
    /// A contribution's value, or a resolution's settled value, read as
    /// `C`: the processor's contribution type, or one type its
    /// contribution nodes declare. `None` for every other item.
    pub fn contribution<C: FromValue>(&self) -> Option<Result<C, Mismatch>> {
        match self {
            TypedItem::Contribution(held) => Some(contributed(&held.value, || held.public())),
            TypedItem::Resolution(held) => Some(settled(held)),
            _ => None,
        }
    }
}

fn settled<C: FromValue>(held: &ResolvedContribution) -> Result<C, Mismatch> {
    contributed(&held.value, || held.public().clone())
}

/// `value` read as `C`; where it does not fit, the reason quotes no secret
/// that `public` leaves out.
fn contributed<C: FromValue>(value: &Value, public: impl FnOnce() -> Value) -> Result<C, Mismatch> {
    C::from_value(value).map_err(|mismatch| {
        let public = public();
        if public == *value {
            return mismatch;
        }
        let place = mismatch.path();
        let hidden =
            Mismatch::new("the value does not fit the type; it is told without the secrets");
        match C::from_value(&public) {
            Err(told) if told.path() == place => told,
            _ if place.is_empty() => hidden,
            _ => hidden.within(place),
        }
    })
}

fn contribution_without_secrets<S: serde::Serializer>(
    held: &BoundContribution,
    to: S,
) -> Result<S::Ok, S::Error> {
    let mut shown = held.clone();
    shown.value = held.public();
    shown.serialize(to)
}

fn pending_without_secrets<S: serde::Serializer>(
    held: &PendingBinding,
    to: S,
) -> Result<S::Ok, S::Error> {
    held.public().serialize(to)
}

fn resolution_without_secrets<S: serde::Serializer>(
    held: &ResolvedContribution,
    to: S,
) -> Result<S::Ok, S::Error> {
    let mut shown = held.clone();
    shown.value = held.public().clone();
    shown.serialize(to)
}

/// Every item as its fields, but a document's text, which may hold a
/// secret, as its length.
impl<T: std::fmt::Debug> std::fmt::Debug for TypedItem<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let one = |f: &mut std::fmt::Formatter<'_>, name, held: &dyn std::fmt::Debug| {
            f.debug_tuple(name).field(held).finish()
        };
        match self {
            TypedItem::Document {
                source,
                path,
                text,
                profiles,
                context,
            } => f
                .debug_struct("Document")
                .field("source", source)
                .field("path", path)
                .field("text", &format_args!("[{} bytes]", text.len()))
                .field("profiles", profiles)
                .field("context", context)
                .finish(),
            TypedItem::Record {
                node,
                node_name,
                type_name,
                value,
                span,
                site,
                parent,
                origin,
                context,
            } => f
                .debug_struct("Record")
                .field("node", node)
                .field("node_name", node_name)
                .field("type_name", type_name)
                .field("value", value)
                .field("span", span)
                .field("site", site)
                .field("parent", parent)
                .field("origin", origin)
                .field("context", context)
                .finish(),
            TypedItem::Declaration {
                node,
                node_name,
                identity,
                type_name,
                value,
                span,
                site,
                parent,
                origin,
                context,
            } => f
                .debug_struct("Declaration")
                .field("node", node)
                .field("node_name", node_name)
                .field("identity", identity)
                .field("type_name", type_name)
                .field("value", value)
                .field("span", span)
                .field("site", site)
                .field("parent", parent)
                .field("origin", origin)
                .field("context", context)
                .finish(),
            TypedItem::Contribution(held) => one(f, "Contribution", held),
            TypedItem::PendingBinding(held) => one(f, "PendingBinding", &held.public()),
            TypedItem::Import(held) => one(f, "Import", held),
            TypedItem::Expansion(held) => one(f, "Expansion", held),
            TypedItem::Diagnostic(held) => one(f, "Diagnostic", held),
            TypedItem::ScopeComplete(held) => one(f, "ScopeComplete", held),
            TypedItem::Resolution(held) => one(f, "Resolution", held),
            TypedItem::Sources(held) => one(f, "Sources", held),
        }
    }
}

/// Why a reading stopped short: never a document error, which is an
/// item of the stream, but a broken contract underneath it.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub enum ReadError {
    /// A binding session broke its event-source or context contract.
    Session(SessionError),
    /// The binder yielded an item kind this reader does not know.
    UnsupportedItem,
    /// [`TypedReader::capturing`] named a slot the definition does not
    /// declare.
    UnknownSlot(String),
    /// [`TypedReader::provenance`] was asked of a definition that
    /// declares no profiles: no document can declare one.
    NoProfiles,
    /// [`TypedReader::provenance`] surfaced a profile the reading's
    /// options name that the definition does not declare.
    UnknownProfile(String),
    /// [`ReadOptions::with_demand`] named a type the definition declares
    /// no record type for.
    UnknownType(String),
}

impl std::fmt::Display for ReadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ReadError::Session(error) => error.fmt(f),
            ReadError::UnsupportedItem => f.write_str("the binder yielded an unsupported item"),
            ReadError::UnknownSlot(name) => {
                write!(f, "the definition declares no context slot {name}")
            }
            ReadError::NoProfiles => f.write_str("the definition declares no profiles"),
            ReadError::UnknownProfile(name) => {
                write!(f, "the definition declares no profile {name}")
            }
            ReadError::UnknownType(name) => {
                write!(f, "the definition declares no record type {name}")
            }
        }
    }
}

impl std::error::Error for ReadError {}

/// Why a reference of a collected reading yields no value of the
/// requested type. A failed link carries the engine's outcome as the
/// link stage decided it; nothing is defaulted.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum ResolveError {
    /// The reading was not linked: no [`TypedReader::link`] step was
    /// requested.
    NotLinked,
    /// The reading linked no reference written where this one was: it
    /// came from another reading, or no declared reference type looks
    /// up its domain.
    NotLinkedHere,
    /// The reference did not resolve: unresolved (`KDLITH-REF001`),
    /// ambiguous (`KDLITH-REF003`), or failing a required qualifier
    /// (`KDLITH-REF004`), with the namespaces that hid a match.
    Link {
        outcome: LinkOutcome,
        gated: Vec<String>,
    },
    /// The reference resolved external: its declaration is defined
    /// upstream, so the reading holds no value to read.
    External,
    /// The one declaration it resolved to is not read as the requested
    /// type, or was not read at all because its typing failed.
    NotOfType,
}

impl std::fmt::Display for ResolveError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ResolveError::NotLinked => f.write_str("the reading was not linked"),
            ResolveError::NotLinkedHere => {
                f.write_str("the reading linked no reference written at this site")
            }
            ResolveError::Link { outcome, .. } => match outcome.code() {
                Some(code) => write!(f, "the reference did not resolve ({code})"),
                None => f.write_str("the reference did not resolve"),
            },
            ResolveError::External => {
                f.write_str("the reference resolved external: no declaration is in the reading")
            }
            ResolveError::NotOfType => {
                f.write_str("the declaration is not read as the requested type")
            }
        }
    }
}

impl std::error::Error for ResolveError {}

/// The answer a resolved reference yields: the one declaration it
/// resolved to, read as `D`, or an external outcome — the reference
/// linked, but its declaration is defined upstream and no reading of
/// this tree holds it.
#[derive(Clone, Copy, Debug)]
#[non_exhaustive]
pub enum Resolved<'a, D> {
    Declaration(&'a D),
    External,
}

impl<'a, D> Resolved<'a, D> {
    /// The declaration read as `D`, when the reference resolved to one.
    pub fn declaration(self) -> Option<&'a D> {
        match self {
            Resolved::Declaration(declaration) => Some(declaration),
            Resolved::External => None,
        }
    }

    /// Whether the reference resolved external.
    pub fn is_external(&self) -> bool {
        matches!(self, Resolved::External)
    }
}

/// Why [`Reading::open`] refused an asset.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct OpenError {
    pub location: String,
    pub reason: String,
}

impl std::fmt::Display for OpenError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "asset {} cannot be opened: {}",
            self.location, self.reason
        )
    }
}

impl std::error::Error for OpenError {}

/// A typed reading collected whole: its items in stream order, linked
/// when the reader asked for linking, so each reference its values hold
/// resolves through the link stage's outcome for that reference.
#[derive(Clone, Debug)]
pub struct Reading<T> {
    items: Vec<TypedItem<T>>,
    documents: BTreeMap<SourceId, String>,
    report: Option<LinkReport>,
    diagnostics: Vec<DiagnosticRecord>,
    failed: bool,
    /// Each linked reference's link, by its site: the first link made
    /// at a site, as its reference type's position and its own among
    /// that type's links.
    sites: HashMap<Location, (u32, u32)>,
    /// The further links made at one site: references a slot or
    /// fallback feeds share their node's site, so the site alone does
    /// not tell them apart, and what each names does.
    shared: HashMap<Location, Vec<(u32, u32)>>,
    /// Each typed item an identity may stand in, by node.
    declarations: HashMap<NodeId, usize>,
    /// The source set the reading resolved its assets against.
    assets: Option<AssetSet>,
}

impl<T> Reading<T> {
    fn new(
        items: Vec<TypedItem<T>>,
        report: Option<LinkReport>,
        scope: Option<CheckScope>,
        (failed, assets): (bool, Option<AssetSet>),
    ) -> Self {
        let mut documents = BTreeMap::new();
        let mut diagnostics = Vec::new();
        let mut declarations = HashMap::new();
        for (at, item) in items.iter().enumerate() {
            match item {
                TypedItem::Document { source, path, .. } => {
                    documents.insert(*source, path.clone());
                }
                TypedItem::Diagnostic(record) => diagnostics.push((**record).clone()),
                TypedItem::Declaration { node, .. } | TypedItem::Record { node, .. } => {
                    declarations.insert(*node, at);
                }
                _ => {}
            }
        }
        let mut sites: HashMap<Location, (u32, u32)> = HashMap::new();
        let mut shared: HashMap<Location, Vec<(u32, u32)>> = HashMap::new();
        if let Some(report) = &report {
            diagnostics.extend(report.diagnostics.iter().cloned());
            let position = |at: usize| u32::try_from(at).unwrap_or(u32::MAX);
            for (kind, entry) in report.types.iter().enumerate() {
                for (at, link) in entry.links.iter().enumerate() {
                    let held = (position(kind), position(at));
                    match sites.entry(link.reference.site) {
                        std::collections::hash_map::Entry::Vacant(first) => {
                            first.insert(held);
                        }
                        std::collections::hash_map::Entry::Occupied(_) => {
                            shared.entry(link.reference.site).or_default().push(held);
                        }
                    }
                }
            }
        }
        let gated = scope == Some(CheckScope::Complete)
            && report.as_ref().is_some_and(LinkReport::has_errors);
        Self {
            items,
            documents,
            report,
            diagnostics,
            failed: failed || gated,
            sites,
            shared,
            declarations,
            assets,
        }
    }

    /// The bytes of the file `asset` names, read through this reading's
    /// sources, so an embedded source and a directory serve it alike and
    /// it stays inside its source. An asset another reading, or no
    /// reading, resolved fails closed; so does a directory asset.
    pub fn open(&self, asset: &Asset) -> Result<Vec<u8>, OpenError> {
        let refused = |reason: String| OpenError {
            location: asset.location.clone(),
            reason,
        };
        let Some(AssetSet(sources)) = &self.assets else {
            return Err(refused("the reading resolved no sources".to_owned()));
        };
        match asset.source_set() {
            Some(set) if set == sources.fingerprint() => {}
            Some(_) => {
                return Err(refused(
                    "the asset was resolved by another reading".to_owned(),
                ));
            }
            None => return Err(refused("no reading resolved the asset".to_owned())),
        }
        sources
            .open_asset(&asset.source, &asset.location)
            .map_err(refused)
    }

    /// Every item of the reading, in stream order, pending typed
    /// bindings among them at their nodes' positions.
    pub fn items(&self) -> &[TypedItem<T>] {
        &self.items
    }

    /// The reading's items, in stream order.
    pub fn into_items(self) -> Vec<TypedItem<T>> {
        self.items
    }

    /// Each document's path as the reading showed it.
    pub fn documents(&self) -> &BTreeMap<SourceId, String> {
        &self.documents
    }

    /// The link stage's report, when the reading was linked.
    pub fn link_report(&self) -> Option<&LinkReport> {
        self.report.as_ref()
    }

    /// The declarations that repeat an earlier one's identity
    /// (`KDLITH-REF002`); empty when the reading was not linked. The
    /// first declaration stays the one references resolve to.
    pub fn duplicates(&self) -> &[DuplicateDeclaration] {
        self.report
            .as_ref()
            .map_or(&[], |report| report.duplicates.as_slice())
    }

    /// The stream's diagnostics in stream order, then the link stage's:
    /// duplicates, failed links, and pending payloads failing their
    /// member type (`KDLITH-REF005`).
    pub fn diagnostics(&self) -> &[DiagnosticRecord] {
        &self.diagnostics
    }

    /// Whether the reading failed: an error among its items, or, linked
    /// under complete scope, any link diagnostic. Linked under local
    /// scope, the link stage reports without deciding this.
    pub fn failed(&self) -> bool {
        self.failed
    }

    /// The link the reading's link stage made for `reference`, found by
    /// the site it was bound at and what it names. Its `gated` lists the
    /// namespaces that hid a match; `resolve` reports them only on
    /// failure, so a resolved reference's gate list is read here.
    pub fn link_of<V>(&self, reference: &Ref<V>) -> Option<&Link> {
        let site = reference.site();
        let report = self.report.as_ref()?;
        let first = self.sites.get(&site)?;
        let further = self.shared.get(&site).map_or(&[][..], Vec::as_slice);
        std::iter::once(first)
            .chain(further)
            .filter_map(|(kind, at)| report.types.get(*kind as usize)?.links.get(*at as usize))
            .find(|link| {
                link.reference.domain == reference.domain()
                    && link.reference.name.0 == reference.name()
                    && link.reference.qualifiers == reference.qualifiers()
            })
    }

    /// The fully qualified identity `reference` resolved to — the one
    /// declaration's composed name segments, outermost qualifier first
    /// — when the reading was linked and the reference resolved. A
    /// sibling-qualified reference written bare returns the segments
    /// its sibling fields contributed together with its own, not the
    /// spelling it was written with; a reference that did not resolve,
    /// resolved external, or was read from an unlinked reading holds
    /// none.
    pub fn qualified_name<V>(&self, reference: &Ref<V>) -> Option<&[String]> {
        self.link_of(reference)?.resolved_identity()
    }

    /// The answer for `reference`: the declaration it resolved to,
    /// read as its target type, or — when its reference type's
    /// open-world arm admitted it — an external outcome with no
    /// declaration and no default value.
    pub fn resolve<D>(&self, reference: &Ref<D>) -> Result<Resolved<'_, D>, ResolveError>
    where
        T: ItemVariant<D>,
    {
        match self.settled::<D, D>(reference) {
            Ok(declaration) => Ok(Resolved::Declaration(declaration)),
            // An external reference linked; `settled` has no declaration
            // to read, which is the answer, not a failure.
            Err(ResolveError::External) => Ok(Resolved::External),
            Err(error) => Err(error),
        }
    }

    /// The declaration `reference` resolved to, read as `D`: the link
    /// stage decides the declaration, and the processor's item type
    /// projects it. An externally resolved reference holds no
    /// declaration in the reading.
    pub fn settled<D, V>(&self, reference: &Ref<V>) -> Result<&D, ResolveError>
    where
        T: ItemVariant<D>,
    {
        if self.report.is_none() {
            return Err(ResolveError::NotLinked);
        }
        let link = self.link_of(reference).ok_or(ResolveError::NotLinkedHere)?;
        let target = match (&link.outcome, link.candidates.as_slice()) {
            (LinkOutcome::Resolved, [target]) => target,
            (LinkOutcome::External, _) => return Err(ResolveError::External),
            (outcome, _) => {
                return Err(ResolveError::Link {
                    outcome: outcome.clone(),
                    gated: link.gated.clone(),
                });
            }
        };
        let at = self
            .declarations
            .get(&target.node)
            .ok_or(ResolveError::NotOfType)?;
        match &self.items[*at] {
            TypedItem::Declaration { value, .. } | TypedItem::Record { value, .. } => {
                value.variant().ok_or(ResolveError::NotOfType)
            }
            _ => Err(ResolveError::NotOfType),
        }
    }

    /// Every declaration of the reading, in stream order, read as `D`:
    /// the processor's declaration type, or one type some declaration
    /// nodes declare. Declarations not read as `D` are skipped, as
    /// [`Reading::settled`] reports `ResolveError::NotOfType` for them.
    pub fn declarations<'a, D>(&'a self) -> impl Iterator<Item = &'a D> + 'a
    where
        T: ItemVariant<D>,
        D: 'a,
    {
        self.items.iter().filter_map(|item| match item {
            TypedItem::Declaration { value, .. } => value.variant(),
            _ => None,
        })
    }

    /// The settled contribution for `target` within `scope`, decoded as
    /// `C`, mirroring [`TypedItem::contribution`]: `None` when the
    /// reading settled nothing there; `Some(Err(..))` when the settled
    /// value does not decode as `C`. Pass `target` as the reading holds
    /// it (a contribution's or pending binding's reference), so the
    /// resolver and this lookup join by the same reference; `scope` of
    /// `None` matches only the scope-less resolution.
    pub fn settled_by<C: FromValue>(
        &self,
        target: &Reference,
        scope: Option<&str>,
    ) -> Option<Result<C, Mismatch>> {
        self.items.iter().find_map(|item| match item {
            TypedItem::Resolution(resolved)
                if &resolved.target == target && resolved.scope.as_deref() == scope =>
            {
                Some(settled(resolved))
            }
            _ => None,
        })
    }
}

/// A typed processor's reader over one compiled definition: the
/// engine's data reader decides what is read — imports, profiles,
/// handlers, output policy — and this reader types each record and
/// declaration through the processor's handler for it.
pub struct TypedReader<'d, T: 'static> {
    declarations: &'static Declarations<T>,
    reader: DataReader<'d>,
    options: ReadOptions,
    /// The scope the reading links under, when linking was asked for.
    linking: Option<CheckScope>,
    /// The context slots each document item carries, by name, in the
    /// order they were asked for.
    capture: Vec<String>,
    /// Whether each document item carries the profiles its entry
    /// invocation selected.
    provenance: bool,
    /// The definition's `kdlith-wire/1` indices, made when batches are
    /// first decoded.
    #[cfg(feature = "typed-wire")]
    wire: OnceLock<WireSchema>,
}

impl<'d, T: 'static> TypedReader<'d, T> {
    /// A reader for `def`, after proving `declarations` agree with it.
    pub fn new(
        def: &'d Definition,
        declarations: &'static Declarations<T>,
    ) -> Result<Self, Vec<DiagnosticRecord>> {
        let disagreements = conform::run(def, declarations);
        if disagreements.is_empty() {
            return Ok(Self {
                declarations,
                reader: DataReader::new(def),
                options: ReadOptions::new(),
                linking: None,
                capture: Vec::new(),
                provenance: false,
                #[cfg(feature = "typed-wire")]
                wire: OnceLock::new(),
            });
        }
        let processor = format!("{} {}", declarations.kind.root_name(), declarations.name);
        Err(disagreements
            .iter()
            .map(|d| mismatch(&processor, &d.subject, &d.reason))
            .collect())
    }

    /// Register one named source, as [`ReadOptions::with_source`] does.
    #[must_use]
    pub fn with_source(mut self, name: impl Into<String>, tree: SourceTree) -> Self {
        self.options = self.options.with_source(name, tree);
        self
    }

    /// Read under `options`, in place of every option set before: the
    /// profile or profile set, the root and sources, and the output
    /// policy, as
    /// [`DataReader::read`] applies them.
    #[must_use]
    pub fn with_options(mut self, options: ReadOptions) -> Self {
        self.options = options;
        self
    }

    /// Name the profile every entry document binds under, as
    /// [`ReadOptions::with_profile`] does.
    #[must_use]
    pub fn with_profile(mut self, profile: impl Into<String>) -> Self {
        self.options = self.options.with_profile(profile);
        self
    }

    /// Read only what the record types `types` name can come from, as
    /// [`ReadOptions::with_demand`] does: every other record,
    /// declaration, and contribution is skipped unbound, and so
    /// unvalidated.
    #[must_use]
    pub fn demanding(mut self, types: &[&str]) -> Self {
        self.options = self.options.with_demand(types.iter().copied());
        self
    }

    /// Install the context handlers a handler effect executes through;
    /// one the registry lacks fails at its effect site.
    #[must_use]
    pub fn with_handlers(mut self, handlers: Handlers) -> Self {
        self.reader = self.reader.replace_handlers(handlers);
        self
    }

    /// Register the consuming program's value resolver: the static hook
    /// through which secret values and context variables a schema
    /// declares as computed defaults are resolved. The resolver receives
    /// the call's context information and the declared descriptors as
    /// data; a value it declines fails its node (`KDLITH-BND009`).
    #[must_use]
    pub fn with_resolver(mut self, resolver: SharedResolver) -> Self {
        self.reader = self.reader.with_resolver(resolver);
        self
    }

    /// Register the program's contribution resolver: once a full
    /// reading's documents are read without error, and the schema
    /// declares a resolution policy, every contribution record is
    /// routed to it and each target it settles follows the documents'
    /// items as a resolution item. A policy naming another resolver, or
    /// a refusal, fails the reading (`KDLITH-DLC006`, `KDLITH-DLC010`).
    #[must_use]
    pub fn with_contribution_resolver(mut self, resolver: SharedContributionResolver) -> Self {
        self.reader = self.reader.with_contribution_resolver(resolver);
        self
    }

    /// Link every reading this reader makes, as `vet data` links one:
    /// once the documents are read, the link stage resolves each
    /// reference a declared reference type looks up and validates each
    /// pending payload. Under complete scope a link diagnostic fails the
    /// reading; under local scope the stage reports without deciding
    /// that. A reading that stops short of its documents is not linked.
    #[must_use]
    pub fn link(mut self, scope: CheckScope) -> Self {
        self.linking = Some(scope);
        self
    }

    /// Carry, on every document item, the named context slots' values as
    /// the document's first node binds under them, and on every record
    /// and declaration their values as it binds, in the order named, in
    /// place of any named before. A name the definition declares no slot
    /// for fails the reading before any document is read
    /// ([`ReadError::UnknownSlot`]).
    #[must_use]
    pub fn capturing(mut self, slots: &[&str]) -> Self {
        self.capture = slots.iter().map(|&slot| slot.to_owned()).collect();
        self
    }

    /// Carry, on every document item, the profiles its entry invocation
    /// selected — the one it named or match-selected, or each member of
    /// the selected set, in listed order — in place of carrying none; a
    /// document an import reaches carries the entry's selection, which
    /// is the selection it binds under. A definition that declares no
    /// profiles, or an option naming a profile it does not declare,
    /// fails the reading before any document is read
    /// ([`ReadError::NoProfiles`], [`ReadError::UnknownProfile`]).
    #[must_use]
    pub fn provenance(mut self) -> Self {
        self.provenance = true;
        self
    }

    /// Read every entry document and the documents they import, giving
    /// each item to `sink` as it is read. `Ok(true)` when any error
    /// diagnostic was among the items, or, linked under complete scope,
    /// the link stage reported any.
    pub fn read(
        &self,
        entries: &[&Path],
        sink: &mut dyn FnMut(TypedItem<T>),
    ) -> Result<bool, ReadError> {
        self.read_scoped(entries, sink, true)
            .map(|(failed, report)| failed || self.gates(report.as_ref()))
    }

    /// Read the named entry documents only, giving each import request
    /// as an item without following it: local checking reads named
    /// documents only.
    pub fn read_local(
        &self,
        entries: &[&Path],
        sink: &mut dyn FnMut(TypedItem<T>),
    ) -> Result<bool, ReadError> {
        self.read_scoped(entries, sink, false)
            .map(|(failed, report)| failed || self.gates(report.as_ref()))
    }

    /// Read as [`TypedReader::read`] does and keep the whole reading:
    /// its items in stream order and, when linking was asked for, the
    /// link stage's report its references resolve through.
    pub fn collect(&self, entries: &[&Path]) -> Result<Reading<T>, ReadError> {
        let mut items = Vec::new();
        let (failed, report) = self.read_scoped(entries, &mut |item| items.push(item), true)?;
        let assets = self.options.asset_set();
        Ok(Reading::new(items, report, self.linking, (failed, assets)))
    }

    /// Read as [`TypedReader::read`] does, over documents held in
    /// memory instead of read from disk (see [`Source`]): the engine
    /// reading decides everything, this reader only types its items.
    /// An in-memory document belongs to no source: only its `$name/`
    /// locations resolve, any other fails closed (`KDLITH-LOC001`).
    pub fn read_sources(
        &self,
        sources: &[Source],
        sink: &mut dyn FnMut(TypedItem<T>),
    ) -> Result<bool, ReadError> {
        self.sources_scoped(sources, sink, true)
            .map(|(failed, report)| failed || self.gates(report.as_ref()))
    }

    /// Read as [`TypedReader::read_local`] does, over documents held in
    /// memory instead of read from disk: import requests are given as
    /// items without being followed.
    pub fn read_sources_local(
        &self,
        sources: &[Source],
        sink: &mut dyn FnMut(TypedItem<T>),
    ) -> Result<bool, ReadError> {
        self.sources_scoped(sources, sink, false)
            .map(|(failed, report)| failed || self.gates(report.as_ref()))
    }

    /// Read as [`TypedReader::collect`] does, over documents held in
    /// memory instead of read from disk.
    pub fn collect_sources(&self, sources: &[Source]) -> Result<Reading<T>, ReadError> {
        let mut items = Vec::new();
        let (failed, report) = self.sources_scoped(sources, &mut |item| items.push(item), true)?;
        let assets = self.options.asset_set();
        Ok(Reading::new(items, report, self.linking, (failed, assets)))
    }

    /// Read the root document of a used schema, located by
    /// [`crate::locate_use`], as [`TypedReader::read`] reads an entry:
    /// its imports resolve beside it, in the tree it was found in, and
    /// its `$name/` locations in that tree's source set.
    pub fn read_use(
        &self,
        entry: &crate::uses::UseEntry,
        sink: &mut dyn FnMut(TypedItem<T>),
    ) -> Result<bool, ReadError> {
        let options = entry.options(&self.options);
        let source = entry.document();
        let entries = [EntrySource::of(&source)];
        self.read_over(&entries, &options, sink, true)
            .map(|(failed, report)| failed || self.gates(report.as_ref()))
    }

    /// Whether a reading's link report fails it: under complete scope
    /// only.
    fn gates(&self, report: Option<&LinkReport>) -> bool {
        self.linking == Some(CheckScope::Complete) && report.is_some_and(LinkReport::has_errors)
    }

    fn read_scoped(
        &self,
        entries: &[&Path],
        sink: &mut dyn FnMut(TypedItem<T>),
        follow: bool,
    ) -> Result<(bool, Option<LinkReport>), ReadError> {
        let entries: Vec<EntrySource> = entries
            .iter()
            .map(|entry| self.options.entry(entry))
            .collect();
        self.read_over(&entries, &self.options, sink, follow)
    }

    fn sources_scoped(
        &self,
        sources: &[Source],
        sink: &mut dyn FnMut(TypedItem<T>),
        follow: bool,
    ) -> Result<(bool, Option<LinkReport>), ReadError> {
        let entries: Vec<EntrySource> = sources.iter().map(EntrySource::of).collect();
        self.read_over(&entries, &self.options, sink, follow)
    }

    fn read_over(
        &self,
        entries: &[EntrySource<'_>],
        options: &ReadOptions,
        sink: &mut dyn FnMut(TypedItem<T>),
        follow: bool,
    ) -> Result<(bool, Option<LinkReport>), ReadError> {
        if self.provenance {
            self.check_provenance()?;
        }
        let captured = self.captured_slots()?;
        // The data reader gives each document's text, its entry context
        // when asked, and its entry's profile selection when asked, just
        // before its document item, and each record's or declaration's
        // context just before it, so they pair in stream order.
        let text = Cell::new(String::new());
        let mut texts = |read: &str| text.set(read.to_owned());
        let selected = Cell::new(Vec::<String>::new());
        let def = self.reader.definition();
        let mut profiled = |selection: &ProfileSelection| {
            selected.set(
                selection
                    .members()
                    .iter()
                    .map(|&sym| def.names.resolve(sym).to_owned())
                    .collect(),
            );
        };
        let context = RefCell::new(Vec::new());
        let secrets = SlotSecrets::new(def, options.output_policy());
        let unasked = SlotSecrets::new(def, None);
        let shown = |name: &str, mut held: SlotValue| {
            held.value = secrets.shown(name, &held.value)?;
            let secret = unasked.keeps(name, &held.value);
            Some(held.with_secret(secret))
        };
        let mut entered = |values: &[Option<SlotValue>]| {
            *context.borrow_mut() = captured
                .iter()
                .map(|(name, at)| {
                    let held = values.get(*at).cloned().flatten();
                    (name.clone(), held.and_then(|held| shown(name, held)))
                })
                .collect();
        };
        let entering: Option<Entering<'_>> = (!captured.is_empty()).then_some(&mut entered);
        let profiling: Option<Profiling<'_>> = self.provenance.then_some(&mut profiled);
        let mut origins: HashMap<SourceId, Origin> = HashMap::new();
        let mut imports = ImportNamespaces::default();
        let mut mismatched = false;
        let mut unsupported = false;
        let mut inputs = self
            .linking
            .map(|_| LinkInputs::new(self.reader.definition()));
        let mut typing = |item: Item| {
            if unsupported {
                return;
            }
            // The link stage sees the engine's items, as `vet data`
            // links them, whatever the processor makes of them.
            if let Some(inputs) = &mut inputs {
                inputs.observe(&item);
            }
            // An item's origin is its document's, found by the source its
            // node is in: an importer's items after a nested import's
            // document stay the importer's.
            let namespace = imports.observe(&item);
            if let Item::Document(document) = &item {
                let origin = Origin::new(document.path.clone(), namespace);
                origins.insert(document.source, origin);
            }
            let typed = match self.typed(item, &text, &selected, &context, &origins) {
                // A reading a record failed to type is incomplete, so no
                // target is settled from its contributions.
                Some(Ok(TypedItem::Resolution(_))) if mismatched => return,
                Some(Ok(typed)) => typed,
                Some(Err(diagnostic)) => {
                    mismatched = true;
                    TypedItem::Diagnostic(diagnostic)
                }
                // An item outside this reader's vocabulary is never
                // silently dropped.
                None => {
                    unsupported = true;
                    return;
                }
            };
            sink(typed);
        };
        let failed = self.reader.read_documents(
            entries,
            options,
            &mut typing,
            Sides {
                texts: Some(&mut texts),
                entering,
                profiling,
            },
            follow,
        )?;
        if unsupported {
            return Err(ReadError::UnsupportedItem);
        }
        let report = inputs.map(|inputs| link_reading(&inputs));
        Ok((failed || mismatched, report))
    }

    /// Each slot [`TypedReader::capturing`] named, with its position in
    /// the definition's slot order; a name no slot carries fails closed.
    fn captured_slots(&self) -> Result<Vec<(String, usize)>, ReadError> {
        let def = self.reader.definition();
        self.capture
            .iter()
            .map(|name| {
                def.names
                    .get(name)
                    .and_then(|sym| def.plan.context.slot(sym))
                    .map(|slot| (name.clone(), slot.index()))
                    .ok_or_else(|| ReadError::UnknownSlot(name.clone()))
            })
            .collect()
    }

    /// The unknown states [`TypedReader::provenance`] fails closed on,
    /// before any document is read: a definition that declares no
    /// profiles, and a profile the reading's options name that the
    /// definition does not declare.
    fn check_provenance(&self) -> Result<(), ReadError> {
        let def = self.reader.definition();
        if def.profiles.is_empty() {
            return Err(ReadError::NoProfiles);
        }
        let (named, set) = self.options.profile_inputs();
        for name in named.into_iter().chain(set.iter().map(String::as_str)) {
            if def.declared_profile(name).is_none() {
                return Err(ReadError::UnknownProfile(name.to_owned()));
            }
        }
        Ok(())
    }

    /// One engine item as the processor reads it: a record or
    /// declaration through its handler, every other item as its twin;
    /// `None` for an item this reader does not know.
    fn typed(
        &self,
        item: Item,
        text: &Cell<String>,
        selected: &Cell<Vec<String>>,
        context: &RefCell<Vec<(String, Option<SlotValue>)>>,
        origins: &HashMap<SourceId, Origin>,
    ) -> Option<Result<TypedItem<T>, Box<DiagnosticRecord>>> {
        // Every record and declaration follows its document's item.
        let origin = |node: NodeId| origins.get(&node.source).cloned().unwrap_or_default();
        let typed = match item {
            Item::Document(document) => TypedItem::Document {
                source: document.source,
                path: document.path,
                text: text.take(),
                profiles: selected.take(),
                context: context.take(),
            },
            Item::Record(record) => {
                let context = context.take();
                let value = self.value(
                    Role::Record,
                    &record.node_name,
                    &record.type_name,
                    &record.fields,
                );
                return Some(value.map(|value| TypedItem::Record {
                    node: record.node,
                    node_name: record.node_name,
                    type_name: record.type_name,
                    value,
                    span: record.span,
                    site: record.site,
                    parent: record.parent,
                    origin: origin(record.node),
                    context,
                }));
            }
            Item::Declaration(declaration) => {
                let context = context.take();
                let value = self.value(
                    Role::Declaration,
                    &declaration.node_name,
                    &declaration.type_name,
                    &declaration.fields,
                );
                return Some(value.map(|value| TypedItem::Declaration {
                    node: declaration.node,
                    node_name: declaration.node_name,
                    identity: declaration.identity,
                    type_name: declaration.type_name,
                    value,
                    span: declaration.span,
                    site: declaration.site,
                    parent: declaration.parent,
                    origin: origin(declaration.node),
                    context,
                }));
            }
            Item::Contribution(contribution) => TypedItem::Contribution(Box::new(contribution)),
            Item::Import(request) => TypedItem::Import(request),
            Item::Expansion(request) => TypedItem::Expansion(request),
            Item::PendingBinding(pending) => TypedItem::PendingBinding(pending),
            Item::Diagnostic(record) => TypedItem::Diagnostic(record),
            Item::ScopeComplete(completion) => TypedItem::ScopeComplete(completion),
            Item::Resolution(resolved) => TypedItem::Resolution(resolved),
            Item::Sources(set) => TypedItem::Sources(set),
            _ => return None,
        };
        Some(Ok(typed))
    }

    /// Read a bound item's fields with the handler for its role, its
    /// declaring node, and its type.
    fn value(
        &self,
        role: Role,
        node: &str,
        type_name: &str,
        fields: &[Field],
    ) -> Result<T, Box<DiagnosticRecord>> {
        // The failure is spelled only when there is one.
        let failed = |reason: &str| self.declarations.failed(role, type_name, reason);
        let Some(handler) = self.declarations.handler(role, node, type_name) else {
            return Err(failed("no handler"));
        };
        (handler.read)(Fields::of_item(fields)).map_err(|m| failed(&m.to_string()))
    }
}

#[cfg(feature = "typed-wire")]
impl<T: 'static> TypedReader<'_, T> {
    /// Type the records and declarations of `kdlith-wire/1` batches
    /// written under this reader's definition (by `kdlith vet data
    /// --format wire`, or [`crate::wire::WireWriter`]) through the
    /// processor's handlers, each given to `each` in order. Nodes
    /// and types are read by index and each field block by position;
    /// every other item is passed over. A batch written under another
    /// definition fails before any of its items is given.
    pub fn decode_wire(
        &self,
        bytes: &[u8],
        each: &mut dyn FnMut(WireRecord<'_, T>),
    ) -> Result<(), StreamError> {
        let schema = self
            .wire
            .get_or_init(|| WireSchema::new(self.reader.definition()));
        kdlith_typed::decode_records(schema, self.declarations, bytes, each, &mut |_, _| {})
    }
}

/// A raw subtree's text as an in-memory document for a foreign reader:
/// shown as the host document, anchored at `home` when the host has a
/// place, so its imports resolve from the host's directory.
pub fn raw_source(raw: &RawKdl, home: Option<SourceHome>) -> Source {
    let source = Source::new(raw.origin.path.clone(), &*raw.text);
    match home {
        Some(home) => source.at(home),
        None => source,
    }
}
