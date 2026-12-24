//! The BindingCatalog: node declarations with their roles, field
//! bindings, child rules, and the compiled dispatch and scope tables.

use std::collections::BTreeMap;

use kdlith_diagnostic::Severity;
use kdlith_model::Value;
use kdlith_parse::write_name;

use crate::diag::Site;
use crate::names::Sym;
use crate::structure::ScopeRules;
use crate::types::TypeExpr;

/// A node declaration in its catalog.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct NodeDeclId(pub(crate) u32);

impl NodeDeclId {
    pub fn index(self) -> usize {
        self.0 as usize
    }

    pub(crate) fn from_index(at: usize) -> Self {
        Self(u32::try_from(at).unwrap_or(u32::MAX))
    }
}

pub use kdlith_typed::Role;

/// Where a node may appear.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Placement {
    /// A root node of a document.
    Root,
    /// Under any node with one of these names.
    Under(Vec<Sym>),
    /// A root node of a document, and under any node with one of these
    /// names (`root=#true` beside `parent=` or `parents`).
    RootAndUnder(Vec<Sym>),
}

impl Placement {
    /// The parents the node may appear under; empty for a root-only node.
    pub fn parents(&self) -> &[Sym] {
        match self {
            Placement::Root => &[],
            Placement::Under(parents) | Placement::RootAndUnder(parents) => parents,
        }
    }

    /// Whether the node may appear at the root of a document.
    pub fn at_root(&self) -> bool {
        matches!(self, Placement::Root | Placement::RootAndUnder(_))
    }
}

/// The parent half of a dispatch key.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[non_exhaustive]
pub enum ParentKey {
    Root,
    Under(Sym),
}

/// One node declaration, compiled.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct NodeDecl {
    pub name: Sym,
    /// `None`: bound as part of its parent, not a processing item.
    pub role: Option<Role>,
    /// The logical object type whose fields the bindings populate.
    pub ty: Option<Sym>,
    pub placement: Placement,
    /// The node group the declaration's `parents` names with `group=`;
    /// compiled into `placement`, one parent per member.
    pub parent_group: Option<Sym>,
    /// The profile this declaration belongs to, when it carries
    /// `profile=NAME`: the declaration is admitted only under that
    /// profile.
    pub profile: Option<Sym>,
    pub fields: Vec<FieldBinding>,
    pub children: Vec<ChildRule>,
    /// The `children-group` rules, each named by its node group;
    /// compiled into `children`, one rule per member.
    pub children_groups: Vec<ChildRule>,
    pub effects: Vec<EffectGroup>,
    pub groups: Vec<ChildGroup>,
    /// Occurrence bounds over this node's whole subtree, checked when
    /// this scope completes; never across an import boundary.
    pub descendants: Vec<DescendantRule>,
    /// The ordered sequence the node's immediate children must match.
    pub sequence: Option<SequenceDecl>,
    /// The node's dependent payload binding, if it declares one.
    pub value: Option<DependentBinding>,
    /// The node's path-typed payload binding, if it declares one.
    pub path_value: Option<PathValueBinding>,
    /// The case dispatch that selects the type a node binds as, top-down,
    /// first match winning.
    pub cases: Vec<CaseRule>,
    /// The fallback type when no case matches.
    pub otherwise: Option<TypeExpr>,
    /// The identity block the declaration composes its qualified symbol
    /// from, when it declares one.
    pub identity: Option<IdentityDecl>,
    /// The declaration's documentation, as `description=` spells it.
    /// Metadata only: nothing in binding, linking, or provenance reads
    /// it.
    pub description: Option<String>,
    /// The annotation facts the declaration carries. Metadata only:
    /// checked when the definition compiles; nothing in binding,
    /// linking, or provenance reads them.
    pub annotations: Vec<NodeAnnotation>,
    /// How the node and what is under it are formatted. Metadata only:
    /// nothing in binding, linking, or provenance reads it.
    pub layout: Option<LayoutDecl>,
    pub site: Site,
}

impl NodeDecl {
    /// The declared types the node may bind as: its own and those its
    /// cases select.
    pub(crate) fn bound_types(&self) -> Vec<Sym> {
        let selected = self.cases.iter().map(|case| &case.ty);
        let selected = selected.chain(&self.otherwise);
        let named = selected.filter_map(|ty| match ty {
            TypeExpr::Named(name) => Some(*name),
            _ => None,
        });
        self.ty.into_iter().chain(named).collect()
    }

    /// The declared types a declaration of the node may register as: those
    /// its cases select, as a value none of them names is refused, or its
    /// own where it has no cases.
    pub(crate) fn registered_types(&self) -> Vec<Sym> {
        let mut types = self.bound_types();
        if self.ty.is_some() && self.path_value.is_none() && !self.cases.is_empty() {
            types.remove(0);
        }
        types
    }
}

/// A layout rule: the line limits and the order of properties and
/// children a formatter holds a node, or a whole document, to.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct LayoutDecl {
    pub width: Option<u64>,
    pub content_width: Option<u64>,
    pub order: Option<LayoutOrder>,
}

/// The order a formatted node's properties and children are written in.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum LayoutOrder {
    /// As the declaration binds them.
    Declared,
    /// As the document writes them.
    Authored,
}

impl LayoutOrder {
    pub fn from_name(name: &str) -> Option<Self> {
        Some(match name {
            "declared" => LayoutOrder::Declared,
            "authored" => LayoutOrder::Authored,
            _ => return None,
        })
    }

    pub fn name(self) -> &'static str {
        match self {
            LayoutOrder::Declared => "declared",
            LayoutOrder::Authored => "authored",
        }
    }
}

impl LayoutDecl {
    /// The rule a declaration's input spells.
    pub fn from_input(input: &crate::compile::input::LayoutInput) -> Self {
        Self {
            width: input.width,
            content_width: input.content_width,
            order: input.order.as_deref().and_then(LayoutOrder::from_name),
        }
    }
}

/// One annotation fact on a node declaration: the name of a
/// schema-declared annotation and its value as written.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct NodeAnnotation {
    pub name: Sym,
    pub value: Value,
}

/// An occurrence bound over the declaring node's subtree.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct DescendantRule {
    pub name: Sym,
    pub min: Option<u64>,
    pub max: Option<u64>,
    pub site: Site,
}

/// An ordered sequence of steps a node's immediate children must match.
/// Repetition stays with each step's bounds; a group of steps never
/// repeats.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct SequenceDecl {
    pub steps: Vec<SequenceStep>,
    pub site: Site,
}

/// One step of an ordered sequence: one node name or a group of
/// alternatives. Absent bounds mean exactly once.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct SequenceStep {
    /// The node names the step admits.
    pub alternatives: Vec<Sym>,
    pub min: u64,
    /// `None` is unbounded.
    pub max: Option<u64>,
    pub site: Site,
}

/// What a group of child names asks of a scope.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum GroupKind {
    ExactlyOne,
    AtLeastOne,
}

impl GroupKind {
    pub fn name(self) -> &'static str {
        match self {
            GroupKind::ExactlyOne => "exactly-one",
            GroupKind::AtLeastOne => "at-least-one",
        }
    }
}

/// A group rule over a node's children, with the severity its breach
/// reports.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct ChildGroup {
    pub kind: GroupKind,
    pub members: Vec<Sym>,
    pub severity: Severity,
    /// What its breach is reported with, in the author's words.
    pub message: Option<String>,
}

/// How far the names of an identity domain reach.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum DomainScope {
    /// Unique in the reading, and referenced from all of it.
    #[default]
    Reading,
    /// Unique in its document, and referenced only from there.
    Document,
}

impl DomainScope {
    pub fn from_name(name: &str) -> Option<Self> {
        Some(match name {
            "reading" => DomainScope::Reading,
            "document" => DomainScope::Document,
            _ => return None,
        })
    }

    pub fn name(self) -> &'static str {
        match self {
            DomainScope::Reading => "reading",
            DomainScope::Document => "document",
        }
    }
}

/// The identity a declaration registers: its domain and the fields its
/// qualified symbol composes from, in order.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct IdentityDecl {
    pub domain: Sym,
    /// How far the domain's names reach.
    pub scope: DomainScope,
    pub fields: Vec<Sym>,
    /// The rule a declaration no reference resolves to breaks, when the
    /// domain declares that every one is referenced.
    pub referenced: Option<ReferencedRule>,
    pub site: Site,
}

/// The rule that a declaration is referenced from outside itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct ReferencedRule {
    pub severity: Severity,
    /// The field that does in place of a reference where the declaration
    /// holds something in it.
    pub unless: Option<Sym>,
}

/// How a node's remaining payload binds against the declaration a field
/// of the same node references.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct DependentBinding {
    /// The field of the same node holding the reference.
    pub target: Sym,
    /// The field of the referenced declaration's type holding the
    /// expected payload type.
    pub member: Sym,
    /// The field of the referenced declaration's type holding the
    /// choice set a `from-kind` payload checks; absent means `choices`.
    pub choices: Option<Sym>,
    /// The registered binding codec that binds the payload.
    pub codec: BindingCodec,
    pub site: Site,
}

/// A path-typed payload binding: the field of the same node holding a
/// path that names, through the subject type the node's case dispatch
/// selects, the field whose type the payload binds in.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct PathValueBinding {
    /// The field of the same node holding the path.
    pub field: Sym,
    pub site: Site,
}

/// The registered binding codecs a dependent value may name.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum BindingCodec {
    /// The remaining arguments, typed per the expected type, with no
    /// scalar-to-list promotion.
    ArgumentTail,
    /// The type-directed recursive form.
    FixtureValue,
    /// The payload shape selected by the value the resolved declaration
    /// holds in its member field.
    FromKind,
    /// The declared type the resolved declaration names in its member
    /// field, held as a type name string.
    FromTypeName,
}

impl BindingCodec {
    pub fn from_name(name: &str) -> Option<Self> {
        Some(match name {
            "argument-tail" => BindingCodec::ArgumentTail,
            "fixture-value" => BindingCodec::FixtureValue,
            "from-kind" => BindingCodec::FromKind,
            "from-type-name" => BindingCodec::FromTypeName,
            _ => return None,
        })
    }

    pub fn name(self) -> &'static str {
        match self {
            BindingCodec::ArgumentTail => "argument-tail",
            BindingCodec::FixtureValue => "fixture-value",
            BindingCodec::FromKind => "from-kind",
            BindingCodec::FromTypeName => "from-type-name",
        }
    }
}

/// One case of a case dispatch: when the named property is present and
/// scalar-equal to `equals`, the node binds as `ty`, and the case's own
/// field and children bindings add to the node's common ones for that
/// instance. A case-level binding naming what a common binding names is
/// rejected when the definition compiles.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct CaseRule {
    pub property: Sym,
    pub equals: Value,
    pub ty: TypeExpr,
    /// The bindings this case adds when it matches.
    pub fields: Vec<FieldBinding>,
    /// The children rules this case enforces when it matches.
    pub children: Vec<ChildRule>,
    /// The case's `children-group` rules, each named by its node group;
    /// expanded into `children` once every declaration is read.
    pub children_groups: Vec<ChildRule>,
    pub site: Site,
}

impl CaseRule {
    /// The value the case names, as a document writes it.
    pub(crate) fn written(&self) -> Option<String> {
        let mut written = String::new();
        match &self.equals {
            Value::Null => written.push_str("#null"),
            Value::Bool(held) => written = format!("#{held}"),
            Value::Number(number) => written.push_str(number),
            Value::String(text) => write_name(&mut written, text),
            _ => return None,
        }
        Some(written)
    }
}

/// How a scope owner's positional arguments are consumed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct Arity {
    /// Arguments `0..indexed` are each bound exactly once, counting the
    /// argument an entries envelope consumes as the key.
    pub indexed: u64,
    /// Arguments from `indexed` on are collected by an `args` source.
    pub rest: bool,
}

/// One logical field and the sources that populate it. Shorthands and
/// `from` blocks compile to the same sources.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct FieldBinding {
    pub name: Sym,
    /// An inline type expression; absent when the node's type gives it.
    pub ty: Option<TypeExpr>,
    pub sources: Vec<Source>,
    /// The context slot this field's unqualified references take their
    /// qualifier from, overriding the field's reference type's choice.
    /// `None` defers to the reference type, else the `namespace` slot.
    pub qualify_from: Option<Sym>,
    /// Pending `children-group` and `child-group` from-sources, spliced
    /// one source per member into `sources` at `position` by the group
    /// expansion pass — the hand-written repeated-source form.
    pub(crate) pending_groups: Vec<PendingGroupSource>,
    /// Required when two or more alternative sources (not `children` or
    /// `context`) populate the field; with `reject`, supplying more than
    /// one is an error even when the values are equal.
    pub collision: Option<Collision>,
    pub duplicate_keys: Option<DuplicateKeys>,
    pub site: Site,
}

#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Source {
    Argument(u64),
    /// The remaining positional arguments, in order.
    Args,
    Property(Sym),
    /// One child by name; nested sources select from its contents.
    /// `compact` admits the child spelled as a property of the node the
    /// source selects from, carrying the child's one argument.
    Child {
        name: Sym,
        sources: Vec<Source>,
        compact: bool,
    },
    /// Repeated children by name, collected in order.
    Children {
        name: Sym,
        sources: Vec<Source>,
        compact: bool,
    },
    /// A keyed envelope: argument `key` of each `node` child is the map
    /// key; the rest binds as `value`.
    Entries {
        node: Sym,
        key: u64,
        value: Sym,
    },
    /// Declaration-group expansion: the entries of the named keyed
    /// member of the named declaration splice into the collection at the
    /// expansion point, in declaration order.
    Expand {
        target: Sym,
        member: Sym,
    },
    Context {
        slot: Sym,
        policy: Option<ContextPolicy>,
    },
    /// A derived ordinal, spelled "<key>.<ordinal>" through the named
    /// key field's value, or bare when no key is named: the node's
    /// 1-based position among same-named siblings under one parent.
    Ordinal {
        key: Option<Sym>,
    },
    /// The value the immediately enclosing node bound in the named
    /// field of its own header.
    Parent {
        field: Sym,
    },
    /// The verbatim text of the node's children block, which the binder
    /// does not bind: a raw subtree binding. `schema` is the use
    /// namespace validating it, `profile` the used schema's profile it
    /// is read under.
    Raw {
        schema: Option<Sym>,
        profile: Option<Sym>,
    },
}

/// A pending `children-group` or `child-group` from-source, resolved by
/// the group expansion pass after the declaration pass completes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct PendingGroupSource {
    /// Where in the field's `sources` the spliced members land.
    pub(crate) position: usize,
    pub(crate) name: Sym,
    /// Which source form each member splices as.
    pub(crate) kind: GroupSourceKind,
    pub(crate) site: Site,
}

/// The form a group-sourced from-source splices per member: a `child`
/// source names one alternative spelling of the field's value, a
/// `children` source feeds the field's list.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum GroupSourceKind {
    Child,
    Children,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Collision {
    Reject,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum DuplicateKeys {
    Reject,
}

/// How a context-bound field relates to an explicit value.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum ContextPolicy {
    /// The slot supplies the field only when no explicit value is present.
    Fallback,
    /// An explicit value must agree with the slot.
    Fixed,
}

/// A `children NAME` rule: permission plus occurrence bounds. Its base
/// bounds apply to the instances no when branch matches.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct ChildRule {
    pub name: Sym,
    pub min: Option<u64>,
    pub max: Option<u64>,
    pub branches: Vec<WhenBranch>,
    /// What a breach of its bounds, a branch's too, is reported with.
    pub judged: Judged,
    pub site: Site,
}

/// One when branch of a children rule: for the instances its condition
/// matches, its bounds replace the rule's base bounds, both at once.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct WhenBranch {
    pub condition: Condition,
    pub min: Option<u64>,
    pub max: Option<u64>,
    /// What a breach is reported with, where the branch comes from a
    /// case's rule rather than the scope's own; `None` as the rule says.
    pub judged: Option<Judged>,
}

/// What a breach of a children rule's bounds is reported with.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Judged {
    pub severity: Severity,
    /// The author's own message, whose placeholders are filled per node.
    pub message: Option<String>,
    /// Whether a field takes one child alone: more than its rule allows
    /// are then refused, whatever the severity.
    pub single: bool,
}

impl Default for Judged {
    fn default() -> Judged {
        Judged {
            severity: Severity::Error,
            message: None,
            single: false,
        }
    }
}

impl Judged {
    /// The severity of one child too many.
    pub(crate) fn many(&self) -> Severity {
        if self.single {
            Severity::Error
        } else {
            self.severity
        }
    }
}

/// A condition over a node's own bound property values.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Condition {
    /// The property holds a value scalar-equal to `equals`; an absent
    /// property is an unmet condition.
    Equals { property: Sym, equals: Value },
    /// Every member holds.
    All(Vec<Condition>),
    /// At least one member holds.
    Any(Vec<Condition>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum EffectTarget {
    Following,
    Children,
}

#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct EffectGroup {
    pub target: EffectTarget,
    pub effects: Vec<Effect>,
    /// The group's `set` effects replace the held value of the slots
    /// they name instead of failing the duplicate-set check; slots the
    /// group does not name are untouched.
    pub replace: bool,
    pub site: Site,
}

#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Effect {
    Set {
        slot: Sym,
        from: SetFrom,
        /// The layer a set on a layered slot names; `None` on every
        /// other slot.
        layer: Option<Sym>,
    },
    /// The slot becomes unset, not null.
    Remove {
        slot: Sym,
    },
    /// Remove the slots the named field's string values name, per
    /// invocation: each string names one declared slot; a non-string
    /// value names none; a string naming no declared slot fails at the
    /// effect point.
    RemoveArgs {
        field: Sym,
    },
    Clear {
        namespace: Sym,
    },
    /// Domain computation the installing processor implements.
    Handler {
        name: String,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum SetFrom {
    Field(Sym),
    Value(Value),
}

/// A compiled scope: the children of one declared node, of a child a
/// field consumes with nested sources, or of a document's root.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ScopeId(pub(crate) u32);

impl ScopeId {
    pub fn index(self) -> usize {
        self.0 as usize
    }

    pub(crate) fn from_index(at: usize) -> Self {
        Self(u32::try_from(at).unwrap_or(u32::MAX))
    }
}

/// How a child arriving in a scope binds, decided at compile time.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum ChildPlan {
    /// Through the node declared for this parent and name; `key` is the
    /// argument an entries envelope consumes as the map key.
    Declared { decl: NodeDeclId, key: Option<u64> },
    /// Through the nested sources of the fields that consume it.
    Nested(ScopeId),
    /// A consumed child with no declaration: exactly one positional value.
    Scalar,
}

/// Everything a binder needs about one scope, compiled once.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Scope {
    /// The name of the node owning the scope; `None` for the root scope.
    pub name: Option<Sym>,
    pub decl: Option<NodeDeclId>,
    pub rules: ScopeRules,
    /// The owning node's positional arguments the bindings consume.
    pub arity: Arity,
    /// The owning node's properties the bindings consume.
    pub properties: Vec<Sym>,
    pub(crate) plans: BTreeMap<Sym, ChildPlan>,
    /// The children case-level bindings consume, keyed by name then by
    /// the case whose match admits them: a stake another case or no
    /// match at all leaves unadmitted.
    pub(crate) case_plans: BTreeMap<Sym, BTreeMap<usize, ChildPlan>>,
    /// The children that may also be spelled as a property carrying
    /// their one argument.
    pub(crate) compact: Vec<Sym>,
    /// Those a case's own bindings admit so, with the case.
    pub(crate) case_compact: Vec<(Sym, usize)>,
}

impl Scope {
    /// The plan for a child; `None` when no binding admits it here.
    pub fn child(&self, name: Sym) -> Option<ChildPlan> {
        self.plans.get(&name).copied()
    }

    /// The plan a matched case's own binding gives a child: only that
    /// case's match admits it.
    pub fn case_child(&self, name: Sym, case: usize) -> Option<ChildPlan> {
        self.case_plans.get(&name)?.get(&case).copied()
    }

    /// Whether a property named `name` spells a child of that name.
    pub fn admits_compact(&self, name: Sym) -> bool {
        self.compact.contains(&name)
    }

    /// The cases whose match lets a property named `name` spell a child of
    /// that name.
    pub fn compact_cases(&self, name: Sym) -> impl Iterator<Item = usize> + '_ {
        let held = self.case_compact.iter().filter(move |held| held.0 == name);
        held.map(|held| held.1)
    }
}

/// Every node declaration of one definition with its dispatch table and
/// compiled scopes; the root scope dispatches a document's root nodes.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BindingCatalog {
    pub(crate) nodes: Vec<NodeDecl>,
    pub(crate) dispatch: BTreeMap<(ParentKey, Sym), NodeDeclId>,
    pub(crate) scopes: Vec<Scope>,
    pub(crate) decl_scopes: Vec<ScopeId>,
    pub(crate) root: ScopeId,
}

impl BindingCatalog {
    pub fn get(&self, id: NodeDeclId) -> Option<&NodeDecl> {
        self.nodes.get(id.index())
    }

    /// Every declaration in contribution order.
    pub fn iter(&self) -> impl Iterator<Item = (NodeDeclId, &NodeDecl)> {
        self.nodes
            .iter()
            .enumerate()
            .map(|(at, decl)| (NodeDeclId::from_index(at), decl))
    }

    pub fn len(&self) -> usize {
        self.nodes.len()
    }

    pub fn is_empty(&self) -> bool {
        self.nodes.is_empty()
    }

    /// The declaration for a name under a parent: deterministic, never
    /// trying declarations in turn.
    pub fn dispatch(&self, parent: ParentKey, name: Sym) -> Option<NodeDeclId> {
        self.dispatch.get(&(parent, name)).copied()
    }

    pub fn root_scope(&self) -> ScopeId {
        self.root
    }

    /// The scope of a declared node's children.
    pub fn decl_scope(&self, id: NodeDeclId) -> Option<ScopeId> {
        self.decl_scopes.get(id.index()).copied()
    }

    pub fn scope(&self, id: ScopeId) -> Option<&Scope> {
        self.scopes.get(id.index())
    }

    /// The plan for a child arriving in a scope.
    pub fn child(&self, scope: ScopeId, name: Sym) -> Option<ChildPlan> {
        self.scope(scope)?.child(name)
    }

    pub fn scopes(&self) -> &[Scope] {
        &self.scopes
    }
}
