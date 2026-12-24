use kdlith_diagnostic::{ByteSpan, DiagnosticRecord};
use serde::{Deserialize, Serialize};

use crate::identity::{Identity, NodeId, Reference};
use crate::origin::{OriginId, Trace};
use crate::source::{Location, SourceId};
use crate::sources::SourceSet;
use crate::untold::Untold;
use crate::value::{Field, Value, WITHHELD};

/// How far an item has been checked. Provisional items passed local
/// checks but wait on references, deferred bindings, or expansions.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "kebab-case")]
#[non_exhaustive]
pub enum ValidationState {
    Valid,
    Provisional,
    Invalid,
}

/// What stands within an item beyond its fields: the identities its nodes
/// register, and the references its texts hold.
#[derive(Clone, Debug, Default, Serialize)]
#[non_exhaustive]
pub struct Within {
    /// Each identity a node whose value stays in the item registers, in
    /// the order written.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub identities: Vec<HeldIdentity>,
    /// Each reference written inside a text of the item, in the order
    /// its texts were bound.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub references: Vec<TextReference>,
    /// Where each field of each node whose value stays in the item came
    /// from, in the order those nodes ended; kept only by a reading asked
    /// for the site of every value. Not part of the item's serialized
    /// form.
    #[serde(skip)]
    pub nodes: Vec<HeldNode>,
}

impl Within {
    pub fn is_empty(&self) -> bool {
        self.identities.is_empty() && self.references.is_empty() && self.nodes.is_empty()
    }

    /// Take over what another node held.
    pub fn append(&mut self, other: &mut Within) {
        self.identities.append(&mut other.identities);
        self.references.append(&mut other.references);
        self.nodes.append(&mut other.nodes);
    }

    /// Every location moved from one source identity to another.
    pub fn relocate(&mut self, from: SourceId, to: SourceId) {
        for held in &mut self.identities {
            held.site.relocate(from, to);
        }
        for held in &mut self.references {
            held.reference.site.relocate(from, to);
        }
        for held in &mut self.nodes {
            held.site.relocate(from, to);
            for (_, trace) in &mut held.fields {
                trace.relocate(from, to);
            }
        }
    }
}

/// A node whose value stays within an item: where it was written, and
/// where each of its fields came from.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct HeldNode {
    pub site: Location,
    pub fields: Vec<(String, Trace)>,
}

impl HeldNode {
    pub fn new(site: Location, fields: Vec<(String, Trace)>) -> Self {
        Self { site, fields }
    }

    /// The trace of the field `name`, when the node held one.
    pub fn trace(&self, name: &str) -> Option<&Trace> {
        let (_, trace) = self.fields.iter().find(|(held, _)| held == name)?;
        Some(trace)
    }
}

/// An identity registered within an item by a node that is no
/// declaration.
#[derive(Clone, Debug, Serialize)]
#[non_exhaustive]
pub struct HeldIdentity {
    pub identity: Identity,
    /// The type the registering node binds as.
    pub type_name: String,
    /// Where the registering node was written.
    pub site: Location,
    /// The field each segment of the name came from; empty when one was
    /// absent. Not part of the item's serialized form.
    #[serde(skip)]
    pub labels: Vec<String>,
    /// The node's scalar fields, which linking reads; not part of the
    /// item's serialized form.
    #[serde(skip)]
    pub fields: Vec<Field>,
    /// The offset the node ends at, its children with it; `None` where it
    /// is not known. Not part of the item's serialized form.
    #[serde(skip)]
    pub until: Option<u32>,
    /// Whether the node holds something in the field that does in place of
    /// a reference to it. Not part of the item's serialized form.
    #[serde(skip)]
    pub excused: bool,
}

impl HeldIdentity {
    pub fn new(
        identity: Identity,
        type_name: impl Into<String>,
        site: Location,
        labels: Vec<String>,
        fields: Vec<Field>,
    ) -> Self {
        Self {
            identity,
            type_name: type_name.into(),
            site,
            labels,
            fields,
            until: None,
            excused: false,
        }
    }

    /// The same identity, telling where its node ends.
    #[must_use]
    pub fn with_until(mut self, until: u32) -> Self {
        self.until = Some(until);
        self
    }

    /// The same identity, telling whether its node needs no reference.
    #[must_use]
    pub fn with_excused(mut self, excused: bool) -> Self {
        self.excused = excused;
        self
    }
}

/// A reference written inside a text.
#[derive(Clone, Debug, Serialize)]
#[non_exhaustive]
pub struct TextReference {
    /// The declared reference type it is read as.
    #[serde(rename = "type")]
    pub ty: String,
    /// The node and field holding the text.
    pub node: String,
    pub field: String,
    pub reference: Reference,
}

impl TextReference {
    pub fn new(
        ty: impl Into<String>,
        node: impl Into<String>,
        field: impl Into<String>,
        reference: Reference,
    ) -> Self {
        Self {
            ty: ty.into(),
            node: node.into(),
            field: field.into(),
            reference,
        }
    }
}

/// A validated node of the record role, with its typed fields.
#[derive(Clone, Debug, Serialize)]
#[non_exhaustive]
pub struct BoundRecord {
    pub node: NodeId,
    pub type_name: String,
    /// The declared node that bound the record, by name: several nodes
    /// may bind one type. Not part of the item's serialized form.
    #[serde(skip)]
    pub node_name: String,
    pub fields: Vec<Field>,
    pub origin: OriginId,
    pub validation: ValidationState,
    /// The span of the node this record is; not part of the item's
    /// serialized form.
    #[serde(skip)]
    pub span: ByteSpan,
    /// Where the node was written, with line and column; not part of
    /// the item's serialized form.
    #[serde(skip)]
    pub site: Option<Location>,
    /// The nearest enclosing node whose role yields an item, in the same
    /// source; `None` at the document's root level.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parent: Option<NodeId>,
    /// The position of the node declaration that bound the item among
    /// the definition's node declarations, in contribution order, as
    /// the binder knows it; `None` for an item restored from a snapshot
    /// or cache. Not part of the item's serialized form.
    #[serde(skip)]
    pub decl: Option<u32>,
    /// What stands within the item beyond its fields, when anything does.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub within: Option<Box<Within>>,
}

/// A node of the declaration role: registers an identity and exposes
/// typed metadata for later lookup and linking.
#[derive(Clone, Debug, Serialize)]
#[non_exhaustive]
pub struct BoundDeclaration {
    pub node: NodeId,
    pub identity: Identity,
    pub type_name: String,
    /// The declared node that bound the declaration, by name: several
    /// nodes may bind one type. Not part of the item's serialized form.
    #[serde(skip)]
    pub node_name: String,
    pub fields: Vec<Field>,
    pub origin: OriginId,
    pub validation: ValidationState,
    /// The span of the node this declaration is; not part of the item's
    /// serialized form.
    #[serde(skip)]
    pub span: ByteSpan,
    /// Where the node was written, with line and column; not part of
    /// the item's serialized form.
    #[serde(skip)]
    pub site: Option<Location>,
    /// The offset the node ends at, its children with it; `None` where it
    /// is not known. Not part of the item's serialized form.
    #[serde(skip)]
    pub until: Option<u32>,
    /// The nearest enclosing node whose role yields an item, as on a
    /// record.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parent: Option<NodeId>,
    /// The position of the node declaration that bound the item among
    /// the definition's node declarations, in contribution order, as
    /// the binder knows it; `None` for an item restored from a snapshot
    /// or cache. Not part of the item's serialized form.
    #[serde(skip)]
    pub decl: Option<u32>,
    /// What stands within the item beyond its fields, when anything does.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub within: Option<Box<Within>>,
}

/// An assignment or overlay preserved unresolved, so a resolver can apply
/// layer precedence and merge policy later.
#[derive(Clone, Serialize)]
#[non_exhaustive]
pub struct BoundContribution {
    pub node: NodeId,
    pub target: Reference,
    pub value: Value,
    pub layer: Option<String>,
    pub scope: Option<String>,
    pub origin: OriginId,
    pub validation: ValidationState,
    /// The span of the node this contribution is; not part of the
    /// item's serialized form.
    #[serde(skip)]
    pub span: ByteSpan,
    /// Where the node was written, with line and column; not part of
    /// the item's serialized form.
    #[serde(skip)]
    pub site: Option<Location>,
    /// The members of the contributed value as fields, carrying each
    /// member's provenance; not part of the item's serialized form.
    #[serde(skip)]
    pub members: Vec<Field>,
    /// What stands within the item beyond its fields, when anything does.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub within: Option<Box<Within>>,
}

impl BoundContribution {
    /// The value without the secrets a reading asked to have.
    pub fn public(&self) -> Value {
        let mut value = self.value.clone();
        if let Value::Map(entries) = &mut value {
            for member in self.members.iter().filter(|held| held.public.is_some()) {
                let mut held = entries.iter_mut();
                if let Some(entry) = held.find(|entry| entry.key == member.name) {
                    entry.value = member.public().clone();
                }
            }
        }
        value
    }
}

/// A secret is asked for by name, never printed on the way.
impl std::fmt::Debug for BoundContribution {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BoundContribution")
            .field("node", &self.node)
            .field("target", &self.target)
            .field("value", &self.public())
            .field("layer", &self.layer)
            .field("scope", &self.scope)
            .field("origin", &self.origin)
            .field("validation", &self.validation)
            .field("span", &self.span)
            .field("site", &self.site)
            .finish_non_exhaustive()
    }
}

/// One contribution target as the registered resolver settled it within
/// one application scope: the target, its resolved value, the layers
/// whose records reached the value, highest precedence first, and the
/// scope the records shared (none for scope-less records). Derived from
/// preserved records after a reading; never bound from a node of its own.
#[derive(Clone, PartialEq, Eq, Serialize)]
#[non_exhaustive]
pub struct ResolvedContribution {
    pub target: Reference,
    pub value: Value,
    pub layers: Vec<String>,
    pub scope: Option<String>,
    /// The value without the secrets it holds, where it holds any; not
    /// part of the item's serialized form.
    #[serde(skip)]
    public: Option<Box<Value>>,
}

/// A secret is asked for by name, never printed on the way.
impl std::fmt::Debug for ResolvedContribution {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ResolvedContribution")
            .field("target", &self.target)
            .field("value", self.public())
            .field("layers", &self.layers)
            .field("scope", &self.scope)
            .finish()
    }
}

impl ResolvedContribution {
    pub fn new(
        target: Reference,
        value: Value,
        layers: Vec<String>,
        scope: Option<String>,
    ) -> Self {
        Self {
            target,
            value,
            layers,
            scope,
            public: None,
        }
    }

    /// The value without its secrets.
    pub fn public(&self) -> &Value {
        self.public.as_deref().unwrap_or(&self.value)
    }

    /// The item with `public` as its value without the secrets in it.
    #[must_use]
    pub fn with_public(mut self, public: Value) -> Self {
        self.public = (public != self.value).then(|| Box::new(public));
        self
    }
}

/// A request to invoke another source: the original expression, any
/// namespace it binds, the caller's slots it projects, its repeat policy, and
/// the import site. Scheduling is not done here.
#[derive(Clone, Debug, Serialize)]
#[non_exhaustive]
pub struct ImportRequest {
    pub node: NodeId,
    pub expression: String,
    /// The paths the expression resolved to, as the reading shows them,
    /// in resolution order; empty when it did not resolve.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub targets: Vec<String>,
    pub namespace: Option<String>,
    /// The projection tokens the imported source receives, by name as
    /// written: each names a declared context slot, or a declared
    /// namespace standing for every slot in it.
    pub project: Vec<String>,
    pub repeated: Repeated,
    pub site: Location,
    pub origin: OriginId,
}

/// How a source imported again in one session is handled.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
#[non_exhaustive]
pub enum Repeated {
    /// A second import of the same source is an error.
    #[default]
    Reject,
    /// A second import under an equal projected context reuses the first
    /// invocation.
    Coalesce,
    /// Each import is a separate invocation.
    Instantiate,
}

impl Repeated {
    pub fn from_name(name: &str) -> Option<Self> {
        Some(match name {
            "reject" => Repeated::Reject,
            "coalesce" => Repeated::Coalesce,
            "instantiate" => Repeated::Instantiate,
            _ => return None,
        })
    }
}

/// A value whose expected type comes from a referenced declaration, kept
/// raw until that declaration is known.
#[derive(Clone, Debug, Serialize)]
#[non_exhaustive]
pub struct PendingBinding {
    pub node: NodeId,
    pub field: String,
    pub against: Reference,
    pub raw: Value,
    pub origin: OriginId,
    /// The node the payload belongs to, as written; not part of the
    /// item's serialized form.
    #[serde(skip)]
    pub node_name: String,
    /// The member of the referenced declaration's type that carries the
    /// expected payload type; not part of the item's serialized form.
    #[serde(skip)]
    pub member: String,
    /// The field of the referenced declaration's type holding the
    /// choice set a `from-kind` payload checks, when the binding names
    /// one; not part of the item's serialized form.
    #[serde(skip)]
    pub choices: Option<String>,
    /// The binding codec the payload awaits; not part of the item's
    /// serialized form.
    #[serde(skip)]
    pub codec: String,
    /// The payload as written, where `raw` holds what the output policy
    /// left of it; not part of the item's serialized form.
    #[serde(skip)]
    withheld: Option<Box<Withheld>>,
    /// The payload without the secrets the output policy hands over in
    /// `raw`, where it does.
    #[serde(skip)]
    public: Option<Box<Value>>,
}

/// A payload the output policy withholds, which a debug rendering does
/// not print.
#[derive(Clone)]
struct Withheld(Value);

impl std::fmt::Debug for Withheld {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("[withheld]")
    }
}

/// An unresolved reference to a reusable declaration group, emitted at
/// its expansion point so expanded members keep their position.
#[derive(Clone, Debug, Serialize)]
#[non_exhaustive]
pub struct ExpansionRequest {
    pub node: NodeId,
    pub target: Reference,
    pub member: Option<String>,
    pub site: Location,
    pub origin: OriginId,
    /// The declaration whose members the group splices into, when the
    /// expansion point is written among them.
    pub owner: Option<String>,
    /// How many like members of the owner precede the expansion point.
    pub at: usize,
}

/// A document whose items follow: the source identity its records,
/// declarations, and completions carry, and the path as the reading
/// shows it. Emitted ahead of a document's first item so a stream
/// consumer can attribute every later item to its document.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[non_exhaustive]
pub struct SourceDocument {
    pub source: SourceId,
    pub path: String,
    /// The content digest of the revision the items were bound from,
    /// stamped with its algorithm; not part of the item's serialized
    /// form.
    #[serde(skip)]
    pub digest: Option<String>,
    /// Where the document sits in a source, when it does; not part of
    /// the item's serialized form. A document held in memory without an
    /// anchor sits nowhere.
    #[serde(skip)]
    pub place: Option<DocumentPlace>,
    /// The document's text, the bytes its items were bound from, when
    /// the reading was asked to carry it (`ReadOptions::with_document_texts`);
    /// serialized only then.
    #[serde(
        skip_serializing_if = "Option::is_none",
        serialize_with = "serialize_text"
    )]
    pub text: Option<std::sync::Arc<str>>,
    /// What no message may tell of the reading the document is part of,
    /// complete once the reading ended; not part of the item's serialized
    /// form.
    #[serde(skip)]
    pub untold: Untold,
}

fn serialize_text<S: serde::Serializer>(
    text: &Option<std::sync::Arc<str>>,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    serializer.serialize_some(&text.as_deref())
}

/// The directory of a source a document is a file of: the named source
/// `source`, or the local source when it is `None`, and the directory's
/// `/`-separated path under that source's root (empty for the root).
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct DocumentPlace {
    pub source: Option<String>,
    pub dir: String,
}

impl DocumentPlace {
    pub fn new(source: Option<String>, dir: impl Into<String>) -> Self {
        Self {
            source,
            dir: dir.into(),
        }
    }
}

impl SourceDocument {
    pub fn new(source: SourceId, path: impl Into<String>) -> Self {
        Self {
            source,
            path: path.into(),
            digest: None,
            place: None,
            text: None,
            untold: Untold::default(),
        }
    }

    /// The document with what no message may tell of its reading.
    pub fn with_untold(mut self, untold: Untold) -> Self {
        self.untold = untold;
        self
    }

    /// The document with its text.
    #[must_use]
    pub fn with_text(mut self, text: impl Into<std::sync::Arc<str>>) -> Self {
        self.text = Some(text.into());
        self
    }

    /// The document sitting at `place`.
    #[must_use]
    pub fn with_place(mut self, place: Option<DocumentPlace>) -> Self {
        self.place = place;
        self
    }

    /// The document with the digest of the revision it was read at.
    #[must_use]
    pub fn with_digest(mut self, digest: impl Into<String>) -> Self {
        self.digest = Some(digest.into());
        self
    }
}

/// The end of a scope: a container node, or the whole source when
/// `scope` is absent. Completion checks for the scope may now run.
#[derive(Clone, Debug, Serialize)]
#[non_exhaustive]
pub struct ScopeCompletion {
    pub source: SourceId,
    pub scope: Option<NodeId>,
    /// At the end of a source, the names of the declarations written in it
    /// that an error kept out of the reading, so that a reference to one is
    /// no second error. Not part of the item's serialized form.
    #[serde(skip)]
    pub refused: Vec<Identity>,
    /// At the end of a source, how many of its nodes an error stopped
    /// before their constraints or their references were checked. Not part
    /// of the item's serialized form.
    #[serde(skip)]
    pub unjudged: Unjudged,
}

/// What an error in a source kept from being checked.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct Unjudged {
    /// The refused nodes whose types' constraints are left.
    pub ruled: usize,
    /// The refused nodes whose references are left.
    pub referring: usize,
    /// The refused nodes whose fields the type of a case is still to judge.
    pub cased: usize,
    /// The nodes that hold something and were passed over whole: one that is
    /// not known, or not taken where it stands.
    pub passed: usize,
    /// The refused nodes whose raw text another schema reads.
    pub raw: usize,
    /// The refused imports, whose documents were not read.
    pub imports: usize,
}

impl std::ops::AddAssign for Unjudged {
    fn add_assign(&mut self, other: Self) {
        self.ruled += other.ruled;
        self.referring += other.referring;
        self.cased += other.cased;
        self.passed += other.passed;
        self.raw += other.raw;
        self.imports += other.imports;
    }
}

impl BoundRecord {
    pub fn new(
        node: NodeId,
        node_name: impl Into<String>,
        type_name: impl Into<String>,
        fields: Vec<Field>,
        origin: OriginId,
        validation: ValidationState,
        span: ByteSpan,
    ) -> Self {
        Self {
            node,
            type_name: type_name.into(),
            node_name: node_name.into(),
            fields,
            origin,
            validation,
            span,
            site: None,
            parent: None,
            decl: None,
            within: None,
        }
    }

    /// The record bound by the node declaration at `decl`.
    #[must_use]
    pub fn with_decl(mut self, decl: Option<u32>) -> Self {
        self.decl = decl;
        self
    }

    /// The record with what stands within it beyond its fields.
    #[must_use]
    pub fn with_within(mut self, within: Option<Box<Within>>) -> Self {
        self.within = within;
        self
    }

    /// The record with the location its node was written at.
    #[must_use]
    pub fn with_site(mut self, site: Location) -> Self {
        self.site = Some(site);
        self
    }

    /// The record with the enclosing node its item belongs under.
    #[must_use]
    pub fn with_parent(mut self, parent: Option<NodeId>) -> Self {
        self.parent = parent;
        self
    }
}

impl BoundDeclaration {
    /// The declaration a bound node forms once its identity is composed:
    /// a declaration carries everything a record does, plus the identity
    /// it registers.
    pub fn from_record(record: BoundRecord, identity: Identity) -> Self {
        let BoundRecord {
            node,
            type_name,
            node_name,
            fields,
            origin,
            validation,
            span,
            site,
            parent,
            decl,
            within,
        } = record;
        Self {
            node,
            identity,
            type_name,
            node_name,
            fields,
            origin,
            validation,
            span,
            site,
            until: None,
            parent,
            decl,
            within,
        }
    }

    /// The declaration with the location its node was written at.
    #[must_use]
    pub fn with_site(mut self, site: Location) -> Self {
        self.site = Some(site);
        self
    }

    /// The declaration, telling where its node ends.
    #[must_use]
    pub fn with_until(mut self, until: u32) -> Self {
        self.until = Some(until);
        self
    }
}

impl BoundContribution {
    /// A contribution with no layer or application scope yet.
    pub fn new(
        node: NodeId,
        target: Reference,
        value: Value,
        origin: OriginId,
        validation: ValidationState,
        span: ByteSpan,
    ) -> Self {
        Self {
            node,
            target,
            value,
            layer: None,
            scope: None,
            origin,
            validation,
            span,
            site: None,
            members: Vec::new(),
            within: None,
        }
    }

    /// The contribution with the location its node was written at and
    /// its value's members as fields carrying their provenance.
    #[must_use]
    pub fn with_provenance(mut self, site: Location, members: Vec<Field>) -> Self {
        self.site = Some(site);
        self.members = members;
        self
    }
}

impl ImportRequest {
    /// A request without a namespace or projection that rejects repeats.
    pub fn new(
        node: NodeId,
        expression: impl Into<String>,
        site: Location,
        origin: OriginId,
    ) -> Self {
        Self {
            node,
            expression: expression.into(),
            targets: Vec::new(),
            namespace: None,
            project: Vec::new(),
            repeated: Repeated::default(),
            site,
            origin,
        }
    }

    /// The request with the projection and repeat policy it was written with.
    #[must_use]
    pub fn with_policy(mut self, project: Vec<String>, repeated: Repeated) -> Self {
        self.project = project;
        self.repeated = repeated;
        self
    }
}

impl PendingBinding {
    pub fn new(
        node: NodeId,
        field: impl Into<String>,
        against: Reference,
        raw: Value,
        origin: OriginId,
    ) -> Self {
        Self {
            node,
            field: field.into(),
            against,
            raw,
            origin,
            node_name: String::new(),
            member: String::new(),
            choices: None,
            codec: String::new(),
            withheld: None,
            public: None,
        }
    }

    /// The same binding showing `shown` for its payload, which stays
    /// what [`Self::payload`] answers.
    pub fn with_withheld(mut self, shown: Value) -> Self {
        let written = std::mem::replace(&mut self.raw, shown);
        self.withheld.get_or_insert(Box::new(Withheld(written)));
        self
    }

    /// The payload as written, for the link stage to validate. A
    /// withheld one is for no output and no message.
    pub fn payload(&self) -> &Value {
        self.withheld.as_ref().map_or(&self.raw, |held| &held.0)
    }

    /// The payload as written, to rewrite the sites within it.
    pub fn payload_mut(&mut self) -> &mut Value {
        match &mut self.withheld {
            Some(held) => &mut held.0,
            None => &mut self.raw,
        }
    }

    /// The same binding with `public` for its payload where it is printed:
    /// `raw` holds a secret the output policy hands over.
    #[must_use]
    pub fn with_public(mut self, public: Value) -> Self {
        self.public = Some(Box::new(public));
        self
    }

    /// The same binding with no sensitive payload in it, also where the
    /// output policy shows one.
    #[must_use]
    pub fn public(&self) -> Self {
        let mut public = self.clone();
        if let Some(shown) = &self.public {
            public.raw = shown.as_ref().clone();
        } else if let Some(held) = &self.withheld
            && held.0 == self.raw
        {
            public.raw = Value::String(WITHHELD.to_owned());
        }
        public
    }

    /// Whether the payload is sensitive: no message quotes it, also where
    /// the output policy shows it.
    pub fn is_withheld(&self) -> bool {
        self.withheld.is_some()
    }

    /// The binding this payload awaits: the node's name, the referenced
    /// type's member, and the codec.
    pub fn with_dependent(
        mut self,
        node_name: impl Into<String>,
        member: impl Into<String>,
        codec: impl Into<String>,
    ) -> Self {
        self.node_name = node_name.into();
        self.member = member.into();
        self.codec = codec.into();
        self
    }

    /// The field of the referenced declaration's type holding the
    /// choice set a `from-kind` payload checks, when the binding names
    /// one instead of the default `choices`.
    pub fn with_choices(mut self, choices: Option<impl Into<String>>) -> Self {
        self.choices = choices.map(Into::into);
        self
    }
}

impl ExpansionRequest {
    /// A request for the group `target` names, outside any owner.
    pub fn new(node: NodeId, target: Reference, site: Location, origin: OriginId) -> Self {
        Self {
            node,
            target,
            member: None,
            site,
            origin,
            owner: None,
            at: 0,
        }
    }

    /// The request written among `owner`'s members, after `at` of them.
    #[must_use]
    pub fn among(mut self, owner: impl Into<String>, at: usize) -> Self {
        self.owner = Some(owner.into());
        self.at = at;
        self
    }
}

impl ScopeCompletion {
    pub fn new(source: SourceId, scope: Option<NodeId>) -> Self {
        Self {
            source,
            scope,
            refused: Vec::new(),
            unjudged: Unjudged::default(),
        }
    }

    /// The same completion, telling the declarations an error refused.
    pub fn with_refused(mut self, refused: Vec<Identity>) -> Self {
        self.refused = refused;
        self
    }

    /// The same completion, telling how many nodes have checks to come.
    #[must_use]
    pub fn with_unjudged(mut self, unjudged: Unjudged) -> Self {
        self.unjudged = unjudged;
        self
    }
}

/// One item of a processing session over the full role vocabulary.
#[derive(Clone, Debug, Serialize)]
#[serde(tag = "item", content = "data", rename_all = "kebab-case")]
#[non_exhaustive]
pub enum Item {
    /// The items of this document follow, starting with the next item.
    Document(SourceDocument),
    Record(BoundRecord),
    Declaration(BoundDeclaration),
    Contribution(BoundContribution),
    Import(ImportRequest),
    PendingBinding(PendingBinding),
    Expansion(ExpansionRequest),
    Diagnostic(Box<DiagnosticRecord>),
    ScopeComplete(ScopeCompletion),
    /// A contribution target the registered resolver settled, after the
    /// reading's documents.
    Resolution(ResolvedContribution),
    /// The sources the reading used, once, after its documents.
    Sources(SourceSet),
}

/// One item of a schema-bound session: the role vocabulary a binder
/// yields without deferred mechanisms. Every bound item is an item.
#[derive(Clone, Debug, Serialize)]
#[serde(tag = "item", content = "data", rename_all = "kebab-case")]
#[non_exhaustive]
pub enum BoundItem {
    Record(BoundRecord),
    Declaration(BoundDeclaration),
    Contribution(Box<BoundContribution>),
    Import(ImportRequest),
    PendingBinding(PendingBinding),
    Expansion(ExpansionRequest),
    Diagnostic(Box<DiagnosticRecord>),
    ScopeComplete(ScopeCompletion),
}

impl From<BoundItem> for Item {
    fn from(item: BoundItem) -> Self {
        match item {
            BoundItem::Record(record) => Item::Record(record),
            BoundItem::Declaration(declaration) => Item::Declaration(declaration),
            BoundItem::Contribution(contribution) => Item::Contribution(*contribution),
            BoundItem::Import(request) => Item::Import(request),
            BoundItem::PendingBinding(pending) => Item::PendingBinding(pending),
            BoundItem::Expansion(request) => Item::Expansion(request),
            BoundItem::Diagnostic(record) => Item::Diagnostic(record),
            BoundItem::ScopeComplete(completion) => Item::ScopeComplete(completion),
        }
    }
}

/// An item outside the bound vocabulary (documents, resolutions) is
/// handed back unchanged.
impl TryFrom<Item> for BoundItem {
    type Error = Item;

    fn try_from(item: Item) -> Result<Self, Item> {
        Ok(match item {
            Item::Record(record) => BoundItem::Record(record),
            Item::Declaration(declaration) => BoundItem::Declaration(declaration),
            Item::Contribution(contribution) => BoundItem::Contribution(Box::new(contribution)),
            Item::Import(request) => BoundItem::Import(request),
            Item::PendingBinding(pending) => BoundItem::PendingBinding(pending),
            Item::Expansion(request) => BoundItem::Expansion(request),
            Item::Diagnostic(record) => BoundItem::Diagnostic(record),
            Item::ScopeComplete(completion) => BoundItem::ScopeComplete(completion),
            other => return Err(other),
        })
    }
}
