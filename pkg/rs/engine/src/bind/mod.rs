//! The typed binder: a runtime processor that dispatches each node by
//! parent and name against a compiled definition, binds its entries and
//! children into typed fields, and emits bound items and diagnostics.

pub(crate) mod bound;
mod frame;
mod source;
mod spelling;
pub(crate) mod tables;

use std::borrow::Cow;
use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet, HashMap};

use kdlith_diagnostic::registry::{lookup, render};
use kdlith_diagnostic::{ByteSpan, DiagnosticRecord, Label, Severity};
use kdlith_model::{
    BoundContribution, BoundDeclaration, BoundItem, BoundRecord, Derivation, Entry,
    ExpansionRequest, Field, Identity, ImportRequest, Location, NodeId, Origin, OriginId,
    PendingBinding, QualifiedName, RawSubtree, Reference, Repeated, ScopeCompletion, SourceId,
    TELLING, Trace, Unjudged, Untold, ValidationState, Value, WITHHELD, words,
};
use kdlith_parse::{
    BRACE_IN_WORD, Commented, Event, Locator, Parser, arguments_ahead, commented_entries,
    comments_out, is_newline, past_annotation, quoted_end, runs_into_brace, unbalanced,
};
use kdlith_runtime::{
    Completion, Context, ContextEffect, ContextTarget, Cx, Disposition, FollowingEffects,
    HandlerCall, HandlerEffect, Handlers, HeaderEffects, Processor, ResolvedStream, Session,
    SessionError, SlotId, SlotValue,
};

use crate::bindings::{
    BindingCodec, CaseRule, ChildPlan, ContextPolicy, DependentBinding, NodeDeclId, Role, Scope,
    ScopeId, SequenceStep, SetFrom, Source,
};
use crate::decode::{self, At, BadPattern, Decoded, Decoder, Mismatch, Texts};
use crate::definition::{
    AccumulateOp, Definition, DefinitionKind, META_SCHEMA_NAME, MergeDuplicates, ProfileSelection,
    ProviderDecl, SlotDuplicates,
};
use crate::diag::{
    CONFLICTING_BINDING, DUPLICATE_KEY, MALFORMED, MISSING_FIELD, NOT_INSTALLED, TYPE_EXPRESSION,
    UNBOUND_ENTRY, UNKNOWN_MEMBER, UNKNOWN_NODE, UNRESOLVED_PATH_VALUE, VALUE_TYPE, near_miss_note,
    nearest_names, sibling_note,
};
use crate::distinct;
use crate::link::CHOICES;
use crate::message;
use crate::names::{Names, Sym};
use crate::overlap;
use crate::plan::{EffectStep, EffectSteps};
use crate::raw_check::{WithheldRaw, raw_blocks};
use crate::structure::{ScopeRules, ScopeState, Violation};
use crate::summary;
use crate::types::{
    Constraint, FieldDef, ObjectType, OutputPolicy, Range, Sensitivity, TypeExpr, TypeKind, Variant,
};
use crate::value_resolver::{ResolutionCall, SharedResolver};
use crate::withhold::{self, withhold};

pub use frame::BindFrame;
pub use source::ParseEvents;

use frame::{Kind, Meant, Opened, Parked, Sibling, Supplied, TextSite};
use spelling::Spelling;
use tables::{
    Bind, Collect, DeclInfo, Derived, FieldInfo, IdentityBind, Mode, SlotInfo, Tables, optional,
};

const COLLISION: &str = "KDLITH-BND007";
const DUPLICATE_PROPERTY: &str = "KDLITH-SYN003";
const CONTEXT_UNAVAILABLE: &str = "KDLITH-CTX001";
const CONTEXT_DISAGREES: &str = "KDLITH-CTX002";
const SLOT_DUPLICATE: &str = "KDLITH-CTX006";
const HANDLER_UNDECLARED: &str = "KDLITH-CTX005";
const REMOVE_ARGS: &str = "remove-from-args";
const PROFILE_NOT_SELECTED: &str = "KDLITH-SCH011";
const UNRESOLVED_VALUE: &str = "KDLITH-BND009";
const UNSUPPORTED_KEY: &str = "KDLITH-BND010";
const CONSTRAINT_VIOLATED: &str = "KDLITH-BND011";
const OUT_OF_BOUND: &str = "KDLITH-BND012";
const STAND_IN: &str = "KDLITH-BND016";
const EXCLUSIVITY_VIOLATED: &str = "KDLITH-BND013";
const TEXT_REFUSED: &str = "KDLITH-BND017";
const REPEATED: &str = "KDLITH-BND018";
const OFF_TYPE_FIELD: &str = "KDLITH-BND014";

const DOCUMENT_ROOT: &str = "the document root";
pub(crate) const COMMENT_IN_WORD: &str = "KDLITH-SYN004";
const CASE_TAKES: &str = "the case that binds it takes";

/// The most characters a name may have that is withheld though it is near
/// one the node takes: of so short a name, near says little.
const SHORT_NAME: usize = 3;

/// Where a node no binding accepts stands.
#[derive(Clone, Copy)]
struct Around<'a> {
    /// What the node stands in, as a message names it.
    owner: &'a str,
    /// The sibling bound just before it.
    previous: Option<Sibling>,
    scope: Option<ScopeId>,
    /// The declaration of the node it stands in, where that has one of its
    /// own.
    within: Option<NodeDeclId>,
}

/// How a position checks a scalar against its type: whether a
/// concealed value's mismatch names the value, and the context slot an
/// unqualified reference it holds takes its qualifier from (`None` is
/// the definition's default slot).
#[derive(Clone, Copy)]
struct CheckAs {
    conceal: bool,
    qualify: Option<SlotId>,
}

impl CheckAs {
    const PLAIN: Self = Self {
        conceal: false,
        qualify: None,
    };
}

/// What a diagnostic shows in place of a value the output policy
/// withholds.
pub(crate) const CONCEALED: &str = "a withheld sensitive value";

/// What a diagnostic shows in place of a name written within a withheld
/// node: a value put there without its quotes, or on a line of its own,
/// reads as one.
pub(crate) const UNNAMED: &str = "(name withheld)";

/// `pending` with its sensitive payload as `policy` shows it. An item has
/// a payload, so one that is left out is null; no message quotes one that
/// is shown either.
fn withheld_whole(pending: PendingBinding, policy: OutputPolicy) -> PendingBinding {
    let shown = policy.apply(pending.payload().clone());
    pending.with_withheld(shown.unwrap_or(Value::Null))
}

/// The type of a value that is there: `ty` within what lets it be absent
/// or null.
fn present(mut ty: &TypeExpr) -> &TypeExpr {
    while let TypeExpr::Optional(inner) | TypeExpr::Nullable(inner) = ty {
        ty = inner;
    }
    ty
}

/// What a checked value is, as a diagnostic names it. A field is
/// spelled only when a diagnostic is actually reported: checking a
/// value that fits formats nothing.
#[derive(Clone, Copy)]
enum What<'a> {
    /// The field at this position of a declaration, spelled
    /// `node.field`.
    Field(NodeDeclId, usize),
    /// The key of an entry of the named node.
    KeyOf(&'a str),
    /// A spelling the caller already holds.
    Named(&'a str),
}

/// What a node's fields came to: each field's value, each one's trace,
/// and what stands within the node beyond its fields.
type NodeParts = (
    Vec<Option<Value>>,
    Vec<Trace>,
    Option<Box<kdlith_model::Within>>,
);

/// What closing a declared node needs beyond its frame: the entries key
/// it must carry, and its scope's state for the conditional bounds.
#[derive(Clone, Copy)]
struct Closing<'a> {
    key: Option<u64>,
    state: Option<&'a ScopeState>,
    /// The children misspelt ones stand for.
    stood: &'a [Sym],
}

/// Whether the children misspelt ones stand for, `stood`, make up what
/// `violation` says is missing.
fn stands_in(stood: &[Sym], violation: &Violation) -> bool {
    match violation {
        Violation::TooFew {
            child, count, min, ..
        } => {
            let stand = stood.iter().filter(|name| *name == child).count();
            stand > 0 && count + stand as u64 >= *min
        }
        Violation::GroupMissing { members, .. } | Violation::GroupEmpty { members, .. } => {
            members.iter().any(|member| stood.contains(member))
        }
        _ => false,
    }
}

/// The outcome of a node's case dispatch.
enum CaseSelection<'d> {
    /// The node declares no cases.
    None,
    /// A case (or `otherwise`) selected: the type, and the property of
    /// the case rule that matched (`None` for `otherwise`).
    Selected {
        typed: Option<&'d TypeExpr>,
        property: Option<Sym>,
    },
    /// No case matched and there is no `otherwise`.
    Unmatched,
}

/// The meta-schema construct a schema definition's root node is written as.
const SCHEMA_ROOT: &str = "schema";

/// The include short form's declared type, target field, and the owner
/// field its splice point counts from.
const INCLUDE_TYPE: &str = "IncludeRef";
const INCLUDE_TARGET: &str = "target";
const INCLUDE_NAME: &str = "name";

/// The fields of the node an effect step runs for, as its timing knows
/// them: the header alone for children effects, the node's fully bound
/// values for following effects.
#[derive(Clone, Copy)]
enum FieldView<'a> {
    Header,
    Bound(&'a [Option<Value>]),
}

/// The node-start payload the binder consumes: the name, borrowed from
/// the source where the parser could, and whether it is type-annotated.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct NodeStart<'s> {
    pub name: Cow<'s, str>,
    pub annotated: bool,
}

impl<'s> NodeStart<'s> {
    pub fn new(name: impl Into<Cow<'s, str>>, annotated: bool) -> Self {
        Self {
            name: name.into(),
            annotated,
        }
    }
}

/// An argument (no name) or a property, with its value.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct EntryValue<'s> {
    pub name: Option<Cow<'s, str>>,
    pub annotated: bool,
    pub value: Value,
}

impl<'s> EntryValue<'s> {
    pub fn new(name: Option<Cow<'s, str>>, annotated: bool, value: Value) -> Self {
        Self {
            name,
            annotated,
            value,
        }
    }
}

/// Where a node stands that none of its cases is for.
const NO_CASE: &str = "its cases: none of them matches, and it has no otherwise";

/// Positional arguments a dependent payload may hold at most; more
/// fails closed rather than growing without bound.
const MAX_PAYLOAD: usize = 32;

/// What binding derives from a compiled definition's catalogs: the
/// binding tables and the compiled patterns. Built once per definition,
/// on first use, and shared by every document it binds.
pub(crate) struct Runtime {
    pub(crate) tables: Tables,
    pub(crate) decoder: Decoder,
}

/// A definition's lazily built [`Runtime`]. It is derived state: it
/// never takes part in comparing two definitions, and a clone shares it.
#[derive(Clone, Default)]
pub(crate) struct RuntimeCell(std::sync::Arc<Lazy>);

/// The lazily built parts of a definition's [`RuntimeCell`].
#[derive(Default)]
pub(crate) struct Lazy {
    runtime: std::sync::OnceLock<Runtime>,
    patterns: std::sync::OnceLock<(Decoder, Vec<BadPattern>)>,
    digest: std::sync::OnceLock<String>,
}

impl RuntimeCell {
    /// The runtime of `def`, the definition holding this cell.
    pub(crate) fn get(&self, def: &Definition) -> &Runtime {
        self.0.runtime.get_or_init(|| Runtime {
            tables: tables::build(def),
            decoder: Decoder::new(&def.types)
                .0
                .with_references(&def.types, &def.names, def.symbols.references())
                .with_foreign(def)
                .with_cases(def),
        })
    }

    /// The decoder of `def`'s own patterns, with no reference or
    /// foreign type installed, and the patterns that did not compile:
    /// [`Decoder::new`] over its types, compiled once per definition.
    pub(crate) fn patterns(&self, def: &Definition) -> &(Decoder, Vec<BadPattern>) {
        self.0.patterns.get_or_init(|| Decoder::new(&def.types))
    }

    /// [`Definition::digest`] of `def`, computed once per definition.
    pub(crate) fn digest(&self, def: &Definition) -> &str {
        self.0.digest.get_or_init(|| def.digest())
    }
}

impl std::fmt::Debug for RuntimeCell {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("RuntimeCell")
    }
}

impl PartialEq for RuntimeCell {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

impl Eq for RuntimeCell {}

/// A processor binding one data document against a compiled schema
/// definition. The definition's KDL is never read: every lookup goes
/// through its catalogs and plan, and through tables built from them
/// once in [`Binder::new`].
pub struct Binder<'d, 's> {
    def: &'d Definition,
    tables: &'d Tables,
    decoder: &'d Decoder,
    path: String,
    /// The document text, which a raw subtree is sliced from.
    text: &'s str,
    locator: Locator<'s>,
    source: SourceId,
    root: ScopeState,
    /// The explicit output policy for sensitive fields; `None` applies
    /// each sensitivity's fail-closed default.
    output_policy: Option<OutputPolicy>,
    /// The profiles whose node declarations the active selection
    /// admits: each active profile and every profile it extends, in
    /// selection then chain order; empty when none is selected.
    profile_chain: Vec<Sym>,
    /// The root types the active selection admits: the union of each
    /// active profile's roots composed along its chain; `None` admits
    /// every declared root.
    profile_roots: Option<Vec<Sym>>,
    /// The explicit profile name as the invocation spelled it, when it
    /// selected nothing, so a rejected name reports itself rather than
    /// a missing one.
    profile_named: Option<String>,
    /// Whether selection needs no report: a profile was selected, or the
    /// definition declares none and none was named. Otherwise the first
    /// root node fails closed (`KDLITH-SCH011`).
    profile_reported: bool,
    /// Whether the first root node was passed over for want of a profile,
    /// so that no count of root nodes holds.
    unselected: bool,
    /// A root node broke the document's order rule, so the missing first
    /// node is not reported again at the end.
    order_broken: bool,
    /// The name of the document's first root node, once it opened.
    root_name: Option<String>,
    /// The first argument of the document's first root node, its
    /// definition name, once read.
    root_title: Option<String>,
    /// Whether the first root node is open and its first argument not
    /// yet read.
    title_pending: bool,
    /// The root node bound last, while no later root node has opened.
    root_last: Option<Sibling>,
    /// The `as=` namespaces this document's imports bound, with the span
    /// of the first import that bound each; a namespace is unique in its
    /// document.
    namespaces: Vec<(String, ByteSpan)>,
    /// The context handlers the reading processor installed: a handler
    /// effect executes through this registry at its declared timing,
    /// and one it lacks fails at its site.
    handlers: Handlers,
    /// The value resolver the consuming program registered: a field
    /// whose declared fallback is computed and that nothing else
    /// supplies is resolved through it. Without one, such a field stays
    /// absent, as the descriptor-only contract has it.
    resolver: Option<SharedResolver>,
    /// Whether the site of every value within an item is kept.
    value_sites: bool,
    /// Where the raw text of a field the output withholds is left for the
    /// reading to check, when it checks raw text.
    withheld_raw: Option<WithheldRaw>,
    /// Whether any field was put to the resolver, resolved or not.
    consulted: bool,
    /// The non-secret values the resolver supplied, folded in
    /// resolution order: part of the result's cache identity.
    resolved: ResolvedStream,
    /// Whether the resolver supplied a value for a `secret` field; such
    /// a result is never cached.
    resolved_secret: bool,
    /// The dependencies a value now checked was resolved from.
    resolving: Option<String>,
    /// The context the document's root level left, captured as the
    /// stream ends and before its scope restores the entry context.
    left: Option<Vec<Option<SlotValue>>>,
    /// When one node is bound alone, the scope its parent dispatches
    /// it in; the document's root rules then do not apply to it.
    window: Option<ScopeId>,
    /// When one node is bound alone, the item node enclosing it in its
    /// whole document.
    window_parent: Option<NodeId>,
    /// The 1-based ordinal counters of derived ordinal sources: one per
    /// (parent node, node name, key value), counted in close order within
    /// this document.
    ordinals: HashMap<(Option<NodeId>, Sym, String), u64>,
    /// Under a demand, the node declarations whose nodes are skipped
    /// where they open, by declaration.
    skips: Option<std::sync::Arc<[bool]>>,
    /// Whether the node now read is part of a withheld value.
    hidden: bool,
    /// Whether a name no binding knows, within the node now read, may be
    /// a withheld value.
    veiled: bool,
    /// Whether what is now read may be the rest of a withheld value written
    /// without quotes: no message tells a name or a value of it.
    masked: bool,
    errors: u64,
    /// The names of the declarations written here that an error refused.
    refused: Vec<Identity>,
    /// The nodes an error stopped before every check of theirs was made.
    unjudged: Unjudged,
    /// Where the braces of the document stop matching its indentation,
    /// where they do not balance; asked for at the first error.
    unbalanced: Option<Option<u32>>,
    /// Up to where what the document has may be the rest of a withheld
    /// value: the end of the line of the last one written without quotes.
    withheld_to: Option<u32>,
    /// Whether the node before was passed over, its values unread, or may
    /// hold the rest of a withheld value: what follows its end may too.
    unended: bool,
    /// Up to where a node is not named, as the entry before it on its line
    /// is a withheld value or one no binding knows, in quotes or not.
    unnamed_to: Option<u32>,
    /// The last line looked at, from where it was read to its end.
    line: Cell<(usize, usize)>,
    /// Up to where the document was read: the end of the last node or entry.
    read_to: u32,
    /// The names and values that may be the rest of a withheld one, for
    /// every message of the reading.
    untold: Untold,
    /// The names of the withheld fields and of what fills them, once asked.
    withheld_names: Option<Vec<Sym>>,
    /// Where the last comment that cuts a word begins, once reported.
    cut_at: Option<u32>,
}

impl<'d, 's> Binder<'d, 's> {
    /// A binder for the document `text`, read from `path` as `source`.
    /// `text` locates diagnostics and import sites.
    pub fn new(
        def: &'d Definition,
        source: SourceId,
        path: impl Into<String>,
        text: &'s str,
    ) -> Self {
        Self::with_output_policy(def, source, path, text, None)
    }

    /// A binder applying one explicit output policy to every sensitive
    /// field; `None` redacts a secret and emits a reference.
    pub fn with_output_policy(
        def: &'d Definition,
        source: SourceId,
        path: impl Into<String>,
        text: &'s str,
        output_policy: Option<OutputPolicy>,
    ) -> Self {
        Self::with_profile_and_policy(def, source, path, text, None, output_policy)
    }

    /// A binder applying the profile `profile` the invocation named.
    /// `None` against a definition that declares profiles fails closed.
    pub fn with_profile(
        def: &'d Definition,
        source: SourceId,
        path: impl Into<String>,
        text: &'s str,
        profile: Option<&str>,
    ) -> Self {
        Self::with_profile_and_policy(def, source, path, text, profile, None)
    }

    /// A binder applying the named profile and one explicit output
    /// policy. The profile is selected for `path` as an entry document
    /// by [`Definition::select_profile`]: the named one, else the first
    /// matching declared rule, else the default. An unknown name, or no
    /// selection at all, fails closed.
    pub fn with_profile_and_policy(
        def: &'d Definition,
        source: SourceId,
        path: impl Into<String>,
        text: &'s str,
        profile: Option<&str>,
        output_policy: Option<OutputPolicy>,
    ) -> Self {
        let path = path.into();
        let selection = def.select_profile(profile, &[], &path);
        Self::with_selection(def, source, path, text, &selection, output_policy)
    }

    /// A binder applying a profile selection already resolved for the
    /// invocation, so a document an import reaches binds under its
    /// importing entry's selection rather than one inferred from its
    /// own path.
    pub fn with_selection(
        def: &'d Definition,
        source: SourceId,
        path: impl Into<String>,
        text: &'s str,
        selection: &ProfileSelection,
        output_policy: Option<OutputPolicy>,
    ) -> Self {
        let root = def
            .bindings
            .scope(def.bindings.root_scope())
            .map_or_else(|| ScopeRules::default().start(), |s| s.rules.start());
        let (profile_chain, profile_roots) = active_profiles(def, selection.members());
        let (profile_named, profile_reported) = match selection {
            ProfileSelection::Unselected { named } => (named.clone(), false),
            _ => (None, true),
        };
        let runtime = def.runtime.get(def);
        Self {
            def,
            tables: &runtime.tables,
            decoder: &runtime.decoder,
            path: path.into(),
            text,
            locator: Locator::new(text),
            source,
            root,
            output_policy,
            profile_chain,
            profile_roots,
            profile_named,
            profile_reported,
            unselected: false,
            order_broken: false,
            root_name: None,
            root_title: None,
            title_pending: false,
            root_last: None,
            namespaces: Vec::new(),
            handlers: Handlers::new(),
            resolver: None,
            value_sites: false,
            withheld_raw: None,
            consulted: false,
            resolved: ResolvedStream::new(),
            left: None,
            window: None,
            window_parent: None,
            ordinals: HashMap::new(),
            skips: None,
            resolved_secret: false,
            resolving: None,
            hidden: false,
            veiled: false,
            masked: false,
            errors: 0,
            refused: Vec::new(),
            unjudged: Unjudged::default(),
            unbalanced: None,
            withheld_to: None,
            unended: false,
            unnamed_to: None,
            line: Cell::new((1, 0)),
            read_to: 0,
            untold: Untold::default(),
            withheld_names: None,
            cut_at: None,
        }
    }

    /// The number of error diagnostics emitted so far.
    pub fn errors(&self) -> u64 {
        self.errors
    }

    /// The name of the document's first root node, once it has opened.
    pub fn root_name(&self) -> Option<&str> {
        self.root_name.as_deref()
    }

    /// Whether the document's root declares the meta-schema: a schema
    /// root whose name argument is the reserved meta-schema name.
    pub fn meta_root(&self) -> bool {
        self.root_name.as_deref() == Some(SCHEMA_ROOT)
            && self.root_title.as_deref() == Some(META_SCHEMA_NAME)
    }

    /// A node no binding accepts here, with a note when the sibling
    /// bound just before it admits it as a child and the node is
    /// indented past that sibling.
    fn unknown(
        &mut self,
        cx: &mut Cx<'_>,
        span: ByteSpan,
        node: &str,
        around: Around<'_>,
    ) -> Vec<Sym> {
        let Around {
            owner,
            previous,
            scope,
            within,
        } = around;
        // What may be the rest of a withheld value is not named, unless the
        // schema has the name itself, or one near it that stands here.
        let rest = self.masked || self.unnamed_to.is_some_and(|end| span.start < end);
        if (self.veiled || rest && !self.near_child(scope, node)) && !self.names_node(node) {
            let note = admitted_note(&self.admitted_children(scope)).map(|message| {
                let at = self.locator.locate(span).start;
                Label::new(Some(self.path.clone()), span, message).with_position(at.line, at.column)
            });
            let quoted = self.brace_label(span);
            let notes = quoted.or(note).into_iter().collect();
            self.diagnose_labeled(cx, UNKNOWN_NODE, span, &[UNNAMED, owner], notes);
            // What it was likely meant to be is not missing too.
            let meant = nearest_names(node, self.admitted_children(scope));
            let meant = meant.iter().filter_map(|name| self.def.names.get(name));
            return meant.filter(|_| !self.veiled).collect();
        }
        let cased = within.map_or_else(Vec::new, |decl| self.cased_child(span, decl, scope, node));
        if !cased.is_empty() {
            self.diagnose_labeled(cx, UNKNOWN_NODE, span, &[node, owner], cased);
            return Vec::new();
        }
        let mut near = Vec::new();
        let mut notes: Vec<Label> = previous
            .and_then(|sibling| self.sibling_label(span, node, sibling))
            .into_iter()
            .collect();
        let candidates = self.admitted_children(scope);
        let unlisted = self.unlisted(owner, node);
        if unlisted.is_none() {
            // A child only cases take is near too: another error tells which.
            let scope = scope.and_then(|scope| self.def.bindings.scope(scope));
            let cased = scope.into_iter().flat_map(|scope| scope.case_plans.keys());
            let cased = cased.map(|name| self.def.names.resolve(*name));
            let meant = nearest_names(node, candidates.iter().copied().chain(cased));
            near.extend(meant.iter().filter_map(|name| self.def.names.get(name)));
            notes.extend(near_miss_note(&meant).map(|message| self.labelled(span, message)));
            // A name cut short at a hyphen is no small slip, but a likely one.
            let longer = candidates.iter().copied().filter(|name| {
                let rest = name.strip_prefix(node);
                rest.is_some_and(|rest| rest.starts_with('-'))
            });
            let longer: Vec<String> = longer.map(str::to_owned).collect();
            if notes.is_empty()
                && let Some(message) = near_miss_note(&longer)
            {
                let at = self.locator.locate(span).start;
                let label = Label::new(Some(self.path.clone()), span, message);
                notes.push(label.with_position(at.line, at.column));
            }
        }
        if notes.is_empty() {
            let note = unlisted
                .or_else(|| self.deeper(scope, node))
                .or_else(|| self.placed(owner, node));
            let brace = note.is_none().then(|| self.brace_label(span)).flatten();
            let note = note.or_else(|| admitted_note(&candidates));
            notes.extend(brace);
            notes.extend(note.map(|message| {
                let at = self.locator.locate(span).start;
                Label::new(Some(self.path.clone()), span, message).with_position(at.line, at.column)
            }));
        }
        self.diagnose_labeled(cx, UNKNOWN_NODE, span, &[node, owner], notes);
        near
    }

    /// Whether the schema has a node of this name, somewhere: one it
    /// declares, or a child a field is read from.
    fn names_node(&self, node: &str) -> bool {
        let bindings = &self.def.bindings;
        let sym = self.def.names.get(node);
        sym.is_some_and(|sym| {
            bindings.iter().any(|(_, decl)| decl.name == sym)
                || bindings
                    .scopes
                    .iter()
                    .any(|scope| scope.child(sym).is_some() || scope.case_plans.contains_key(&sym))
        })
    }

    /// What picks a case of `decl` that takes a child `node`, where only
    /// cases of it do.
    fn cased_child(
        &mut self,
        span: ByteSpan,
        decl: NodeDeclId,
        scope: Option<ScopeId>,
        node: &str,
    ) -> Vec<Label> {
        let def = self.def;
        let tables: &'d Tables = self.tables;
        let held = def.names.get(node).zip(scope);
        let Some((sym, scope)) = held.and_then(|(sym, at)| Some((sym, def.bindings.scope(at)?)))
        else {
            return Vec::new();
        };
        if scope.child(sym).is_some() {
            return Vec::new();
        }
        let cases = tables.decls[decl.index()].cases.iter().enumerate();
        let gates = cases.filter(|(at, _)| scope.case_child(sym, *at).is_some());
        let gates: Vec<_> = gates.map(|(_, case)| case).collect();
        self.selecting(span, CASE_TAKES, decl, gates)
    }

    /// Warn of a comment that begins within the word that ends at `end`,
    /// one written without quotes, and so cuts it there.
    fn comment_in_word(&mut self, cx: &mut Cx<'_>, end: usize) {
        let opens = self.text.get(end..).and_then(comment_opener);
        // A property that spells a child is read as an entry of both.
        let at = u32::try_from(end)
            .ok()
            .filter(|at| self.cut_at != Some(*at));
        let (Some(opener), Some(at)) = (opens, at) else {
            return;
        };
        self.cut_at = Some(at);
        let span = ByteSpan::new(at, at + 2);
        self.breach(
            cx,
            (COMMENT_IN_WORD, Severity::Warning, None),
            span,
            &[opener],
        );
    }

    /// Whether the node at `span`, in the block of `frame`, may be the rest
    /// of the node's last entry, or of a withheld value it awaits: a secret that holds a brace,
    /// written without quotes, reads as nodes.
    fn withheld_before(&self, frame: &BindFrame, span: ByteSpan) -> bool {
        let (end, begins) = match frame.tail {
            Some(tail) => tail,
            None => (frame.span.end, self.lacks_withheld(frame)),
        };
        // A child a property spells stands in no block.
        (self.awaits_withheld(frame) || begins)
            && span.start >= end
            && span.start as usize <= self.line_end(end)
    }

    /// Whether the next argument of `frame`'s node would be withheld: a
    /// secret written there without quotes may read as something else.
    fn awaits_withheld(&self, frame: &BindFrame) -> bool {
        if !self.tables.sensitive {
            return false;
        }
        if frame.kind == Kind::Scalar {
            return frame.args == 0 && self.feeds_withheld(frame.owner, frame.name);
        }
        let table = frame.table(self.tables);
        if let Some(table) = table.filter(|table| table.arg(frame.args).is_some()) {
            let mut binds = table.args_at(frame.args);
            return binds.any(|bind| self.spells_withheld(frame.owner, bind.field));
        }
        // What a payload is for is known once the whole node is read.
        let info = &self.tables.decls[frame.owner.index()];
        frame.declared()
            && (info.dependent.as_ref().is_some_and(|dep| {
                let targets = self.payload_targets(info, dep);
                self.pending_policy(dep, &targets).is_some()
            }) || info.path_value.is_some() && self.subjects_withhold(frame.owner))
    }

    /// Whether `frame`'s node may have a withheld value it does not have
    /// yet: one read from a child counts, as it is not known to come.
    fn lacks_withheld(&self, frame: &BindFrame) -> bool {
        let fields = frame.fields.iter().enumerate();
        let mut lacking = fields.filter(|(_, held)| held.is_none()).map(|(at, _)| at);
        self.tables.sensitive
            && frame.declared()
            && lacking.any(|field| self.spells_withheld(frame.owner, field))
    }

    /// Whether `node` is near the name of a child `scope` takes, and long
    /// enough that this says something.
    fn near_child(&self, scope: Option<ScopeId>, node: &str) -> bool {
        let held = scope.and_then(|scope| self.def.bindings.scope(scope));
        let cased = held.into_iter().flat_map(|scope| scope.case_plans.keys());
        let children = self.admitted_children(scope).into_iter();
        let known = children.chain(cased.map(|name| self.def.names.resolve(*name)));
        is_near(node, known)
    }

    /// Whether the withheld argument `frame`'s node awaits after `end` is
    /// the next one, written in quotes: the arguments still to come leave
    /// room for no other. They are read ahead once for a node.
    fn settled(&self, frame: &mut BindFrame, end: u32) -> bool {
        let end = end as usize;
        let ahead = frame
            .ahead
            .get_or_insert_with(|| arguments_ahead(self.text, end));
        let Some(ahead) = ahead else {
            return false;
        };
        let to_come = &ahead[ahead.partition_point(|(at, _)| *at < end)..];
        let quoted = to_come.first().is_some_and(|(_, quoted)| *quoted);
        let count = frame.args + to_come.len() as u64;
        let room = match frame.kind {
            Kind::Scalar => false,
            _ => frame
                .table(self.tables)
                .is_none_or(|table| table.arg(frame.args).is_none() || table.arg(count).is_some()),
        };
        quoted && !room
    }

    /// The rule on a secret written without quotes: it may go on in what
    /// stands after it, whatever that reads as and however it is quoted, up
    /// to the end of its line, and of its node where that goes on. No
    /// message tells a name or a value from there. Only one written whole
    /// in quotes ends itself.
    ///
    /// Here the line; [`BindFrame::tainted`] is the node.
    fn taint_line(&mut self, end: u32) {
        let to = self.line_end(end);
        self.withheld_to = u32::try_from(to).ok().max(self.withheld_to);
    }

    /// The end of the line `at` stands on. A line is read once however many
    /// nodes and entries it holds.
    fn line_end(&self, at: u32) -> usize {
        let at = at as usize;
        let (from, to) = self.line.get();
        if (from..=to).contains(&at) {
            return to;
        }
        let to = kdlith_parse::line_end(self.text, at);
        self.line.set((at, to));
        to
    }

    /// Whether `entry` of `frame`'s node is or may be part of a withheld
    /// value written without quotes: what follows may then be the rest of
    /// it, and is it itself where no binding knows it.
    fn taint(&mut self, frame: &mut BindFrame, entry: &EntryValue<'s>, span: ByteSpan) {
        let start = past_annotation(self.text, span.start as usize);
        let written = self.text.get(start..span.end as usize);
        // What follows an argument is within its span, a comment too; a
        // property's ends with its value. One a property spells as a child
        // was judged as that property.
        let bare = written.is_some_and(|text| match (&entry.name, &entry.value) {
            (Some(_), _) => !text.ends_with(['"', '#']),
            (None, Value::String(held)) => !held.is_empty() && text.starts_with(&**held),
            (None, _) => true,
        });
        // A block right after a quote is no end of the value.
        let word = self.text.get(..span.end as usize).unwrap_or_default();
        let after = &self.text[word.trim_end().len()..];
        let whole = !bare && !after.starts_with('{');
        let table = frame.table(self.tables);
        let binds: Vec<Bind> = match (&entry.name, table) {
            (_, None) => Vec::new(),
            (None, Some(table)) => table.args_at(frame.args).collect(),
            (Some(name), Some(table)) => (self.def.names.get(name))
                .map_or_else(Vec::new, |sym| table.props_named(sym).collect()),
        };
        // A property may name a child, though the node may not take it so.
        let child = entry.name.as_ref().and_then(|name| {
            let (sym, scope) = self.def.names.get(name).zip(frame.scope)?;
            let scope = self.def.bindings.scope(scope)?;
            let takes = scope.child(sym).is_some() || scope.case_plans.contains_key(&sym);
            (takes && binds.is_empty()).then_some(sym)
        });
        let mut fields = binds.iter().map(|bind| bind.field);
        let withheld = if self.veiled {
            true
        } else if frame.kind == Kind::Scalar {
            frame.args == 0 && entry.name.is_none() && self.feeds_withheld(frame.owner, frame.name)
        } else if let Some(child) = child {
            self.feeds_withheld(frame.owner, child)
        } else {
            fields.any(|field| self.spells_withheld(frame.owner, field))
        };
        let known = child.is_some() || !binds.is_empty();
        // One no binding knows may begin the value the node awaits, and be
        // cut by a quote within it.
        let awaits = self.awaits_withheld(frame);
        // A property near one the node takes is that one misspelt, not the
        // value; whether that one is withheld is judged by its name.
        let slip = entry.name.as_deref().is_some_and(|name| {
            let taken = table.map_or(&[][..], |table| table.props.as_slice());
            is_near(name, taken.iter().map(|(sym, _)| self.name(*sym)))
        });
        let alone = !known && !withheld && !slip;
        let begins = alone && awaits && !self.settled(frame, span.end);
        // Nor is what becomes of the value of one none knows told: it may be
        // the one the node lacks.
        let stray = alone && self.lacks_withheld(frame);
        let named = match (&entry.name, &entry.value) {
            (Some(name), _) => !known && self.names_withheld(name, true),
            (None, Value::String(word)) => {
                let name = word.split([':', '=']).next().unwrap_or(word);
                bare && self.names_withheld(name, !known)
            }
            (None, _) => false,
        };
        self.masked |= begins && entry.name.is_some();
        let sure = (withheld || named || stray) && !whole;
        if sure || begins && (entry.name.is_some() || !whole) {
            let payload = begins && !sure && frame.declared();
            let payload = payload && table.is_none_or(|table| table.arg(frame.args).is_none());
            frame.by_payload = payload && (!frame.tainted || frame.by_payload);
            frame.tainted = true;
            self.taint_line(span.end);
        }
        let unsure = withheld || !known;
        if unsure {
            let to = self.line_end(span.end);
            self.unnamed_to = u32::try_from(to).ok().max(self.unnamed_to);
        }
        frame.tail = Some((span.end, unsure));
    }

    /// Whether one of `entries`, commented out within `frame`'s node, may be
    /// a withheld value written without quotes: any but one written whole in
    /// quotes, or a property the node takes for a public field.
    fn passes_over_withheld(&self, frame: &BindFrame, entries: &[Commented<'_>]) -> bool {
        entries.iter().any(|entry| {
            let public = entry.name.is_some_and(|name| {
                let name = name.trim_matches(['"', '#']);
                let taken = frame.table(self.tables).zip(self.def.names.get(name));
                taken.is_some_and(|(table, sym)| {
                    let mut binds = table.props_named(sym).peekable();
                    binds.peek().is_some()
                        && !binds.any(|bind| self.spells_withheld(frame.owner, bind.field))
                })
            });
            !public && !entry.quoted
        })
    }

    /// Whether the raw text of `frame`'s node is or may hold a secret.
    fn holds_raw_secret(&self, frame: &BindFrame) -> bool {
        let raw = self.tables.decls[frame.owner.index()].raw.as_ref();
        raw.is_some_and(|raw| {
            // One its schema cannot be read for may hold a secret.
            let used = raw.schema.as_deref().map(|name| self.def.used(name));
            let used = used.map(|used| used.and_then(|used| used.resolved.as_ref()));
            self.withholds(frame.owner, raw.bind.field)
                || used.is_some_and(|used| {
                    used.is_none_or(|used| crate::withhold::declares_sensitive(&used.definition))
                })
        })
    }

    /// Set what may be told of the document from `span` on, within `frame`.
    fn read_in(&mut self, frame: Option<&BindFrame>, span: ByteSpan) {
        self.hidden = frame.is_some_and(|frame| frame.hidden);
        self.masked = frame.is_some_and(|frame| frame.tainted)
            || self.withheld_to.is_some_and(|end| span.start < end);
        self.veiled = self.hidden || frame.is_some_and(|frame| frame.veiled);
    }

    /// Set what may be told of what `frame`'s node holds, once it is read.
    fn read_whole(&mut self, frame: &BindFrame) {
        self.hidden = frame.hidden;
        self.masked = frame.mixed && !(frame.by_payload && self.public_payload(frame));
        self.veiled = self.hidden || frame.veiled;
    }

    /// Keep `entry` for every later message as what none may tell. That of a
    /// payload waits for what the payload is for.
    fn keep_untold(
        &mut self,
        source: SourceId,
        frame: &mut BindFrame,
        entry: &EntryValue<'s>,
        span: ByteSpan,
    ) {
        let name = entry.name.as_deref().filter(|name| {
            let table = frame.table(self.tables);
            let taken = table.map_or(&[][..], |table| table.props.as_slice());
            let taken = taken.iter().map(|(sym, _)| self.name(*sym));
            self.def.names.get(name).is_none() && !is_near(name, taken)
        });
        let value = match &entry.value {
            Value::String(text) => text.clone(),
            _ => {
                let text = self.text.get(span.start as usize..span.end as usize);
                let text = text.unwrap_or_default();
                let after = entry
                    .name
                    .as_deref()
                    .and_then(|name| text.strip_prefix(name));
                after.unwrap_or(text).to_owned()
            }
        };
        let text = format!("{} {value}", name.unwrap_or_default());
        if frame.by_payload {
            frame.waiting.push((span, text));
            return;
        }
        self.untold.place(source, span.start, span.end);
        self.untold.words(&text);
    }

    /// Whether the payload of `frame`'s node is for a field, of the type its
    /// case selects, that nothing withholds.
    fn public_payload(&self, frame: &BindFrame) -> bool {
        let owner = &self.tables.decls[frame.owner.index()];
        let subject = match self.frame_case(frame) {
            Some(at) => owner.cases.get(at).map(|case| &case.ty),
            None => owner.otherwise.as_ref(),
        };
        let field = owner.path_value.as_ref().map(|bound| bound.field);
        let at = owner
            .fields
            .iter()
            .position(|info| Some(info.name) == field);
        let path = at.and_then(|at| frame.fields.get(at)?.as_ref());
        let (Some(subject), Some(Value::String(path))) = (subject, path.map(|held| &held.value))
        else {
            return false;
        };
        self.resolve_path_value(subject, path).is_ok_and(|held| {
            !held.conceal && !crate::withhold::holds(held.def, &held.ty, &self.concealing())
        })
    }

    /// Whether no message may tell a value that is now read.
    fn is_untold(&self) -> bool {
        self.hidden || self.masked
    }

    /// Whether something stands before `at` on its line: the end of a node
    /// that began on a line before, whose values were not read.
    fn goes_on(&self, at: u32) -> bool {
        let before = self.text.get(..at as usize).unwrap_or_default();
        let before = before.trim_end_matches(|ch: char| ch.is_whitespace() && !is_newline(ch));
        let Some(line) = before.strip_suffix(is_newline) else {
            return !before.is_empty();
        };
        line.trim_end().ends_with('\\')
    }

    /// Whether `name` is, or where `near` says so is near, a name the schema
    /// reads a withheld value by, in this node or another: what follows is
    /// then likely that value.
    fn names_withheld(&mut self, name: &str, near: bool) -> bool {
        let names = match self.withheld_names.take() {
            Some(names) => names,
            None => self.all_withheld_names(),
        };
        let sym = self.def.names.get(name);
        let spelt = names.iter().map(|sym| self.name(*sym));
        let named = sym.is_some_and(|sym| names.binary_search(&sym).is_ok())
            || near && !nearest_names(name, spelt).is_empty();
        self.withheld_names = Some(names);
        named
    }

    /// The names the schema's nodes read a withheld value by, in order: of
    /// the field, and of the properties and children that fill it.
    fn all_withheld_names(&self) -> Vec<Sym> {
        let mut names = Vec::new();
        for (id, decl) in self.def.bindings.iter() {
            let info = &self.tables.decls[id.index()];
            let cased = decl.cases.iter().flat_map(|case| &case.fields);
            for bound in decl.fields.iter().chain(cased) {
                let mut declared = info.fields.iter().enumerate();
                if declared
                    .any(|(at, held)| held.name == bound.name && self.spells_withheld(id, at))
                {
                    names.push(bound.name);
                    source_names(&bound.sources, &mut names);
                }
            }
        }
        names.sort_unstable();
        names.dedup();
        names
    }

    /// A note on a node that is the first in a block whose `{` stands on
    /// its line, right after a word: a value that holds a brace needs quotes.
    fn brace_label(&self, span: ByteSpan) -> Option<Label> {
        let before = self.text.get(..span.start as usize)?;
        let before = before.trim_end_matches(|ch: char| ch.is_whitespace() && !is_newline(ch));
        let brace = before
            .strip_suffix('{')
            .filter(|word| runs_into_brace(word))?;
        let at = u32::try_from(brace.len()).ok()?;
        let place = self.locator.locate(ByteSpan::new(at, at + 1)).start;
        let label = Label::new(
            Some(self.path.clone()),
            ByteSpan::new(at, at + 1),
            BRACE_IN_WORD,
        );
        Some(label.with_position(place.line, place.column))
    }

    /// The child names a scope admits under the active profiles.
    fn admitted_children(&self, scope: Option<ScopeId>) -> Vec<&'d str> {
        let def = self.def;
        let Some(id) = scope else {
            return Vec::new();
        };
        let Some(scope) = def.bindings.scope(id) else {
            return Vec::new();
        };
        scope
            .plans
            .iter()
            .filter(|(_, plan)| match plan {
                ChildPlan::Declared { decl, .. } => self.admits(id, *decl),
                _ => true,
            })
            .map(|(sym, _)| def.names.resolve(*sym))
            .collect()
    }

    /// Whether the active profiles admit a node of `decl` in `scope`.
    fn admits(&self, scope: ScopeId, decl: NodeDeclId) -> bool {
        let at_root = self.window.is_none() && scope == self.def.bindings.root_scope();
        self.def.bindings.get(decl).is_some_and(|d| {
            d.profile.is_none_or(|p| self.profile_chain.contains(&p))
                && (!at_root
                    || self
                        .profile_roots
                        .as_ref()
                        .is_none_or(|roots| d.ty.is_some_and(|ty| roots.contains(&ty))))
        })
    }

    /// A note naming the nodes admitted in `scope` that a node of this
    /// name may be written inside.
    fn deeper(&self, scope: Option<ScopeId>, node: &str) -> Option<String> {
        let def = self.def;
        let sym = def.names.get(node)?;
        let scope = scope?;
        let holders: Vec<&str> = def
            .bindings
            .scope(scope)?
            .plans
            .iter()
            .filter_map(|(name, plan)| match plan {
                ChildPlan::Declared { decl, .. } if self.admits(scope, *decl) => {
                    let within = def.bindings.decl_scope(*decl)?;
                    let admitted = self.admitted_children(Some(within));
                    let cased = || {
                        let cases = def.bindings.get(*decl).map_or(0, |decl| decl.cases.len());
                        let within = def.bindings.scope(within);
                        within.is_some_and(|held| {
                            (0..cases).any(|at| held.case_child(sym, at).is_some())
                        })
                    };
                    let takes = admitted.contains(&def.names.resolve(sym)) || cased();
                    takes.then(|| def.names.resolve(*name))
                }
                _ => None,
            })
            .collect();
        match holders.as_slice() {
            [] => None,
            [one] => Some(format!("{node} goes inside a `{one}` block here")),
            some if some.len() <= LISTED => Some(format!(
                "{node} goes inside one of these: {}",
                some.join(", ")
            )),
            _ => None,
        }
    }

    /// A node the scope's order refuses where it stands, with a note when
    /// it goes inside a node admitted there and never beside it.
    fn misplaced(
        &mut self,
        cx: &mut Cx<'_>,
        code: &'static str,
        span: ByteSpan,
        values: &[&str; 2],
        scope: Option<ScopeId>,
    ) {
        let beside = self.admitted_children(scope).contains(&values[0]);
        let deeper = (!beside).then(|| self.deeper(scope, values[0])).flatten();
        let note = deeper.map(|message| {
            let at = self.locator.locate(span).start;
            Label::new(Some(self.path.clone()), span, message).with_position(at.line, at.column)
        });
        self.diagnose_labeled(cx, code, span, values, note.into_iter().collect());
    }

    /// A note naming the nodes that a node of this name, unknown under
    /// `owner`, may be written inside, under the active profiles.
    fn placed(&self, owner: &str, node: &str) -> Option<String> {
        let names = &self.def.names;
        let bindings = &self.def.bindings;
        let sym = names.get(node)?;
        let mut holders: Vec<&str> = bindings
            .iter()
            .filter(|(id, decl)| match decl.placement.parents() {
                [] => self.admits(bindings.root_scope(), *id),
                _ => decl.profile.is_none_or(|p| self.profile_chain.contains(&p)),
            })
            .filter(|(id, decl)| self.takes_child(*id, decl.cases.len(), sym))
            .map(|(_, decl)| names.resolve(decl.name))
            .collect();
        if holders.contains(&owner) {
            // One of that name admits it, not the one it stands in.
            return None;
        }
        holders.sort_unstable();
        holders.dedup();
        match holders.as_slice() {
            [] => None,
            [one] => Some(format!("{node} goes inside a `{one}` block")),
            some if some.len() <= LISTED => Some(format!(
                "{node} goes inside one of these: {}",
                some.join(", ")
            )),
            _ => None,
        }
    }

    /// Whether a declaration of this many cases admits a child of the
    /// name, on its own or under a case.
    fn takes_child(&self, decl: NodeDeclId, cases: usize, child: Sym) -> bool {
        let bindings = &self.def.bindings;
        let scope = bindings.decl_scope(decl).and_then(|at| bindings.scope(at));
        scope.is_some_and(|scope| {
            scope.child(child).is_some()
                || (0..cases).any(|at| scope.case_child(child, at).is_some())
        })
    }

    /// A note for a node whose declaration names `owner` as its parent
    /// while the parent's declaration lists no such child.
    fn unlisted(&self, owner: &str, node: &str) -> Option<String> {
        let names = &self.def.names;
        let (owner, sym) = (names.get(owner)?, names.get(node)?);
        let bindings = &self.def.bindings;
        let active = |held: &Option<Sym>| held.is_none_or(|p| self.profile_chain.contains(&p));
        let placed = bindings.iter().any(|(_, decl)| {
            decl.name == sym && active(&decl.profile) && decl.placement.parents().contains(&owner)
        });
        let mut parents = bindings.iter().filter(|(_, decl)| decl.name == owner);
        let listed = parents.any(|(id, decl)| self.takes_child(id, decl.cases.len(), sym));
        (placed && !listed).then(|| {
            let owner = names.resolve(owner);
            format!(
                "the schema declares {node} under {owner}, but {owner} admits it only with a \
                 `children {node}` of its own"
            )
        })
    }

    /// A note at the diagnostic's own position naming the admitted names
    /// nearest to `given`, when any lies within the edit-distance bound.
    fn near_miss_label<'n>(
        &mut self,
        span: ByteSpan,
        given: &str,
        admitted: impl IntoIterator<Item = &'n str>,
    ) -> Option<Label> {
        let message = near_miss_note(&nearest_names(given, admitted))?;
        let at = self.locator.locate(span).start;
        Some(Label::new(Some(self.path.clone()), span, message).with_position(at.line, at.column))
    }

    /// A note naming an enum's members, for a value near none of them.
    fn members_label(&mut self, span: ByteSpan, members: &[&str]) -> Option<Label> {
        let message = members_note(members)?;
        let at = self.locator.locate(span).start;
        Some(Label::new(Some(self.path.clone()), span, message).with_position(at.line, at.column))
    }

    /// A note on an unbound property whose name the node admits as a
    /// child, in every case or in one: the value belongs in the child form.
    fn child_form_label(
        &mut self,
        scope: Option<ScopeId>,
        span: ByteSpan,
        name: &str,
    ) -> Option<Label> {
        let def = self.def;
        let (scope, child) = (def.bindings.scope(scope?)?, def.names.get(name)?);
        if scope.child(child).is_none() && !scope.case_plans.contains_key(&child) {
            return None;
        }
        let message = format!("{name} is a child here: write it as a `{name}` child");
        let at = self.locator.locate(span).start;
        Some(Label::new(Some(self.path.clone()), span, message).with_position(at.line, at.column))
    }

    fn sibling_label(&mut self, span: ByteSpan, node: &str, sibling: Sibling) -> Option<Label> {
        let def = self.def;
        let sym = def.names.get(node)?;
        def.bindings.child(sibling.scope?, sym)?;
        let at = self.locator.locate(span).start;
        let above = self.locator.locate(sibling.span).start;
        if at.column <= above.column {
            return None;
        }
        let message = sibling_note(self.name(sibling.name), node);
        let label = Label::new(Some(self.path.clone()), sibling.span, message)
            .with_position(above.line, above.column);
        Some(label)
    }

    /// Report a value that did not decode as `ty`, under the code that
    /// names why: see [`decode::mismatch`].
    fn mismatched(
        &mut self,
        cx: &mut Cx<'_>,
        ty: &TypeExpr,
        what: &str,
        value: &Value,
        span: ByteSpan,
    ) {
        self.mismatched_as(cx, ty, What::Named(what), value, span, false);
    }

    fn spelled<'w>(&self, what: What<'w>) -> Cow<'w, str> {
        match what {
            What::Field(owner, field) => Cow::Owned(self.field_label(owner, field)),
            What::KeyOf(node) => Cow::Owned(format!("the key of {node}")),
            What::Named(what) => Cow::Borrowed(what),
        }
    }

    /// Report a value that fails its type; a concealed value never
    /// reaches the diagnostic, only the fact that it failed.
    fn mismatched_as(
        &mut self,
        cx: &mut Cx<'_>,
        ty: &TypeExpr,
        what: What<'_>,
        value: &Value,
        span: ByteSpan,
        conceal: bool,
    ) {
        self.mismatched_in(cx, (self.def, ty), what, value, span, conceal);
    }

    /// [`Self::mismatched_as`], of a type of `def`, this schema or one it
    /// uses.
    fn mismatched_in(
        &mut self,
        cx: &mut Cx<'_>,
        (def, ty): (&'d Definition, &TypeExpr),
        what: What<'_>,
        value: &Value,
        span: ByteSpan,
        conceal: bool,
    ) {
        // One a public field takes is not shown for where it stands alone.
        let public = matches!(what, What::Field(owner, at) if !self.withholds(owner, at));
        let part = (self.masked && public).then(|| VALUE_OF_VALUE.to_owned());
        let what = self.spelled(what);
        let what: &str = &what;
        // A text a type decodes to an object may spell a secret of it, and
        // one written without quotes reads as a number.
        let conceal = conceal
            || self.is_untold()
            || self.tables.sensitive
                && matches!(value, Value::String(_) | Value::Number(_))
                && crate::withhold::holds(def, ty, &self.concealing());
        let found = if conceal {
            CONCEALED.to_owned()
        } else {
            decode::found(value)
        };
        // The rules are the schema's, so a concealed value is told all of
        // them, and never which one it breaks.
        let rules = |told: Option<String>| {
            if conceal {
                decode::asked(def, ty)
            } else {
                told
            }
        };
        let part = self.rule_label(span, part);
        match decode::mismatch(def, ty, value) {
            Mismatch::Value => {
                let expected = summary::expr(&def.names, ty);
                let respelt = decode::respelt(def, ty, value).filter(|_| !conceal);
                let mut notes = self.rule_label(span, respelt);
                notes.extend(self.rule_label(span, rules(self.told_of(what))));
                notes.extend(part);
                self.diagnose_labeled(cx, VALUE_TYPE, span, &[what, &expected, &found], notes);
            }
            Mismatch::Member { ty: member_of } => {
                let members = enum_members(def, ty);
                let near = match value {
                    Value::String(text) if !conceal => {
                        self.near_miss_label(span, text, members.iter().copied())
                    }
                    _ => None,
                };
                let note = near.or_else(|| self.members_label(span, &members));
                let notes = note.into_iter().chain(part).collect();
                self.diagnose_labeled(cx, UNKNOWN_MEMBER, span, &[what, &member_of, &found], notes);
            }
            Mismatch::Format { reason } => {
                let expected = summary::expr(&def.names, ty);
                let relative = expected == USE_PATH && self.def.kind == DefinitionKind::MetaSchema;
                let reason = if relative {
                    "a use is found by a source or a module path, never relative to the file: \
                     write $NAME/PATH and pass --source NAME=DIR, or write HOST/OWNER/REPO/PATH"
                        .to_owned()
                } else {
                    reason
                };
                let mut notes = self.rule_label(span, rules(Some(reason)));
                if !conceal {
                    notes.extend(self.rule_label(span, self.told_of(what)));
                }
                notes.extend(part);
                self.diagnose_labeled(cx, VALUE_TYPE, span, &[what, &expected, &found], notes);
            }
            Mismatch::Told { message } => {
                let expected = summary::expr(&def.names, ty);
                let values = [what, expected.as_str(), found.as_str()];
                if conceal {
                    let mut notes = self.rule_label(span, decode::asked(def, ty));
                    notes.extend(part);
                    self.diagnose_labeled(cx, VALUE_TYPE, span, &values, notes);
                } else {
                    let notes = self.rule_label(span, self.told_of(what));
                    let rule = (VALUE_TYPE, Severity::Error, Some(message));
                    self.report(cx, rule, span, &values, notes);
                }
            }
            Mismatch::TypeExpression { reason } => {
                let text = match value {
                    _ if conceal => CONCEALED,
                    Value::String(text) => text.as_str(),
                    _ => "",
                };
                // The parser's reason spells what it met.
                let reason = if conceal {
                    "it is not written as a type"
                } else {
                    reason.as_str()
                };
                self.diagnose_labeled(cx, TYPE_EXPRESSION, span, &[text, reason], part);
            }
        }
    }

    /// What the schema says of the field `what` spells, `node.field`: its
    /// description, where every node of the name gives it the same.
    fn told_of(&self, what: &str) -> Option<String> {
        let (node, field) = what.rsplit_once('.')?;
        let (node, field) = (self.def.names.get(node)?, self.def.names.get(field)?);
        let mut told: Option<&str> = None;
        let nodes = self.def.bindings.iter().map(|(_, decl)| decl);
        for decl in nodes.filter(|decl| decl.name == node) {
            let object = withhold::object_of(self.def, &TypeExpr::Named(decl.ty?))?.1;
            let held = object.fields.iter().find(|held| held.name == field)?;
            let own = held.description.as_deref()?;
            if told.is_some_and(|told| told != own) {
                return None;
            }
            told = Some(own);
        }
        let told = told?.split_whitespace().collect::<Vec<_>>().join(" ");
        (told.chars().count() <= decode::QUOTED_PATTERN)
            .then(|| format!("the schema says of it: {told}"))
    }

    /// The rule a value of `span` breaks, as a diagnostic's note.
    fn rule_label(&self, span: ByteSpan, rule: Option<String>) -> Vec<Label> {
        let at = self.locator.locate(span).start;
        let label = |rule| {
            Label::new(Some(self.path.clone()), span, rule).with_position(at.line, at.column)
        };
        rule.map(label).into_iter().collect()
    }

    /// What a diagnostic says it found: `value`, unless the node now read
    /// is part of a withheld one.
    fn quoted(&self, value: &Value) -> String {
        if self.is_untold() {
            CONCEALED.to_owned()
        } else {
            decode::found(value)
        }
    }

    fn name(&self, sym: Sym) -> &'d str {
        self.def.names.resolve(sym)
    }

    fn location(&self, span: ByteSpan) -> Location {
        Location::new(self.source, self.locator.locate(span))
    }

    fn diagnose(&mut self, cx: &mut Cx<'_>, code: &'static str, span: ByteSpan, values: &[&str]) {
        self.report(cx, (code, Severity::Error, None), span, values, Vec::new());
    }

    /// Report a rule's breach with the severity the schema gives it, and in
    /// the words its author gave it. A warning does not count as an error,
    /// so the node binds.
    fn breach(
        &mut self,
        cx: &mut Cx<'_>,
        (code, severity, told): (&'static str, Severity, Option<String>),
        span: ByteSpan,
        values: &[&str],
    ) {
        self.report(cx, (code, severity, told), span, values, Vec::new());
    }

    /// The author's own message for a breach of a constraint of `ty`, its
    /// placeholders filled with what the node holds; `refused` is the
    /// number a bound refuses, which stands for its field.
    fn told(
        &self,
        frame: &BindFrame,
        values: Held<'_>,
        RuleOf { ty, message, .. }: RuleOf<'_, 'd>,
        refused: Option<Refused<'_>>,
    ) -> Option<String> {
        Some(message::filled(message?, |slot| {
            let field = slot.field;
            let Some(value) = self.valued(frame, values, field) else {
                return message::absent(field);
            };
            let told = match (value, refused) {
                (
                    _,
                    Some(Refused {
                        of,
                        count: Some(count),
                        ..
                    }),
                ) if slot.count && of == field => count.to_string(),
                (Value::List(items), _) if slot.count => items.len().to_string(),
                (_, Some(Refused { of, text, .. })) if of == field => {
                    message::told(field, &Value::String(text.to_owned()))
                }
                _ => message::told(field, value),
            };
            let fields = &self.tables.decls[frame.owner.index()].fields;
            let mut names = fields.iter().map(|info| self.name(info.name));
            let own = names.position(|name| name == field);
            let clear = own.filter(|at| frame.clear.contains(at));
            let clear = clear.is_some_and(|at| self.tells(frame, at, &told));
            match self.unshown(frame, ty, field) && !clear {
                true => CONCEALED.to_owned(),
                false => told,
            }
        }))
    }

    /// The author's own message for a breach of a child group or of how
    /// often a child occurs: only what the node's arguments and properties
    /// hold is read by then.
    fn group_told(&self, frame: &BindFrame, violation: &Violation) -> Option<String> {
        let held = |at: usize| Some(&frame.fields.get(at)?.as_ref()?.value);
        self.occurrence_told(frame, violation, held)
    }

    /// The same, of a node whose fields hold what `held` answers.
    fn occurrence_told<'v>(
        &self,
        frame: &BindFrame,
        violation: &Violation,
        held: impl Fn(usize) -> Option<&'v Value>,
    ) -> Option<String> {
        let scope = self.def.bindings.scope(frame.scope?)?;
        let group = violation.group();
        let (message, counted) = match (group, violation.worded()) {
            (_, Some((message, child, count))) => (message, Some((child, count))),
            (Some(group), None) => (scope.rules.groups().get(group)?.message.as_deref()?, None),
            (None, None) => return None,
        };
        let fields = &self.tables.decls[frame.owner.index()].fields;
        Some(message::filled(message, |slot| {
            if let Some((child, count)) = counted
                && slot.count
                && self.name(child) == slot.field
            {
                return count.to_string();
            }
            let named = |at: &usize| self.name(fields[*at].name) == slot.field;
            let at = (0..fields.len()).find(named);
            let Some(at) = at else {
                return message::absent(slot.field);
            };
            // A value that is refused is written all the same, and what a
            // list keeps beside a refused element is not what it was given.
            if frame.rejected.contains(&at) {
                return message::refused(slot.field);
            }
            let Some(value) = held(at).or(fields[at].fallback.as_ref()) else {
                return message::absent(slot.field);
            };
            let told = match value {
                Value::List(items) if slot.count => items.len().to_string(),
                value => message::told(slot.field, value),
            };
            let supplied = frame.fields.get(at).and_then(Option::as_ref);
            // What nothing gives is the schema's own.
            let clear = supplied.is_some_and(|held| self.is_clear(frame, held))
                || frame.clear.contains(&at)
                || held(at).is_none() && self.is_fixed(frame);
            match self.unquotable(frame.owner, at) && !(clear && self.tells(frame, at, &told)) {
                true => CONCEALED.to_owned(),
                false => told,
            }
        }))
    }

    /// Whether what `held` gives a field of `frame`'s node stood before all
    /// that may be the rest of a withheld value.
    fn is_clear(&self, frame: &BindFrame, held: &Supplied) -> bool {
        let mut spans = std::iter::once(&held.span).chain(&held.more);
        !frame.by_payload
            && !spans.any(|span| self.untold.touches(self.source, span.start, span.end))
    }

    /// Whether a fallback of `frame`'s node is the same whatever it holds:
    /// one a case selects tells of the value the case is read from.
    fn is_fixed(&self, frame: &BindFrame) -> bool {
        !frame.by_payload && self.tables.decls[frame.owner.index()].cases.is_empty()
    }

    /// Whether a message may tell `text`, what a field that stood there
    /// holds, though the node goes on in what it may not tell. A word too
    /// short to tell of another is no reason to withhold it.
    fn tells(&self, frame: &BindFrame, field: usize, text: &str) -> bool {
        let mut long = words(text).filter(|word| word.chars().count() >= TELLING);
        !self.withholds(frame.owner, field) && !long.any(|word| self.untold.tells(word))
    }

    /// Whether what the node holds in a field of `ty` is withheld from a
    /// message.
    fn unshown(&self, frame: &BindFrame, ty: &Chosen<'d>, field: &str) -> bool {
        let fields = &self.tables.decls[frame.owner.index()].fields;
        let mut own = fields.iter();
        match own.position(|info| self.name(info.name) == field) {
            Some(at) => self.unquotable(frame.owner, at),
            // Only the selected type declares it: its fallback stands in
            // the schema, and is said unless the type calls it secret.
            None => {
                let declared = ty.field(field);
                self.hidden
                    || self.masked && !self.is_fixed(frame)
                    || declared.is_some_and(|held| held.sensitivity.is_some())
            }
        }
    }

    fn diagnose_labeled(
        &mut self,
        cx: &mut Cx<'_>,
        code: &'static str,
        span: ByteSpan,
        values: &[&str],
        notes: Vec<Label>,
    ) {
        self.report(cx, (code, Severity::Error, None), span, values, notes);
    }

    fn report(
        &mut self,
        cx: &mut Cx<'_>,
        (code, severity, told): (&'static str, Severity, Option<String>),
        span: ByteSpan,
        values: &[&str],
        notes: Vec<Label>,
    ) {
        // A comment that cuts a line short may be what broke the braces.
        if code != COMMENT_IN_WORD && self.misread(span) {
            self.errors += u64::from(severity == Severity::Error);
            return;
        }
        let mut record = DiagnosticRecord::from_code(code)
            .expect("binder diagnostic codes are registered and never retired");
        if let Some(told) = told {
            // The author says what to do, or that it is plain.
            record = record.with_message(told).with_correction("");
        } else if let Some(definition) = lookup(code) {
            record = record.with_message(render(definition.message_template, values));
        }
        if values.last() == Some(&NO_CASE) {
            record = record.with_correction("Give the node a value one of its cases takes");
        }
        let at = self.locator.locate(span).start;
        let record = record
            .with_source(self.path.clone())
            .with_span(span, Some(at.line), Some(at.column))
            .with_origin("data-document");
        let from = (self.resolving.as_ref())
            .map(|from| format!("the value is not written here: it is resolved from {from}"));
        let notes = self.rule_label(span, from).into_iter().chain(notes);
        let mut record = notes.fold(record, DiagnosticRecord::with_label);
        if severity == Severity::Error {
            self.errors += 1;
        } else {
            record.severity = severity;
        }
        cx.emit(BoundItem::Diagnostic(Box::new(record)));
    }

    /// Whether what stands at `span` is read in another block than it was
    /// written for, as a brace is missing or too many before it. What is
    /// wrong with it is then the brace alone, which ends the reading with
    /// an error of its own.
    fn misread(&mut self, span: ByteSpan) -> bool {
        // A node read alone is not followed by the error of its document.
        if self.window.is_some() {
            return false;
        }
        let text = self.text;
        let from = self.unbalanced.get_or_insert_with(|| {
            let found = unbalanced(text).filter(|found| found.sure);
            found.map(|found| found.node.start)
        });
        from.is_some_and(|from| span.start >= from)
    }

    fn violation(
        &mut self,
        cx: &mut Cx<'_>,
        span: ByteSpan,
        violation: &Violation,
        told: Option<String>,
        around: Around<'_>,
    ) -> Vec<Sym> {
        let Around { owner, scope, .. } = around;
        let code = violation.code();
        if let Some(counted) = violation.counted(&self.def.names, owner) {
            let values = counted.each_ref().map(String::as_str);
            let sequence = scope
                .filter(|_| matches!(violation, Violation::SequenceRejected { .. }))
                .and_then(|scope| self.def.bindings.scope(scope)?.rules.sequence());
            if let Some(steps) = sequence {
                let message = format!("the sequence is {}", ordered(&self.def.names, steps));
                let at = self.locator.locate(span).start;
                let note = Label::new(Some(self.path.clone()), span, message)
                    .with_position(at.line, at.column);
                self.diagnose_labeled(cx, code, span, &values, vec![note]);
                return Vec::new();
            }
            self.breach(cx, (code, violation.severity(), told), span, &values);
            return Vec::new();
        }
        match violation {
            Violation::NotPermitted { child } => {
                return self.unknown(cx, span, self.name(*child), around);
            }
            Violation::FirstNotAllowed { child } => {
                let place = format!("{owner} as its first node");
                self.misplaced(cx, code, span, &[self.name(*child), &place], scope);
            }
            Violation::NotFollowing { child } => {
                let place = format!("{owner} after its first node");
                self.misplaced(cx, code, span, &[self.name(*child), &place], scope);
            }
            _ => {}
        }
        Vec::new()
    }

    /// Remember that an unknown name of `frame`'s node was likely meant to
    /// be one of `names`, the nearest first.
    fn misspelt(frame: &mut BindFrame, meant: Meant) {
        if !meant.names().is_empty() {
            frame.misspelt.push(meant);
        }
    }

    /// Once `frame`'s node is read: each name nothing knew stands for the
    /// nearest of those it was likely meant to be that the node still
    /// lacks, and one for each name. What that would have filled is
    /// reported by the unknown name, and not missing too.
    fn settle_misspelt(&self, frame: &mut BindFrame, state: Option<&ScopeState>) -> Vec<Sym> {
        // The children stood for, one for each time, and the properties.
        let (mut children, mut props) = (Vec::new(), Vec::new());
        for meant in std::mem::take(&mut frame.misspelt) {
            let property = matches!(meant, Meant::Property(_));
            let rules = frame
                .scope
                .and_then(|scope| self.def.bindings.scope(scope))
                .map(|scope| &scope.rules);
            let lacks = |name: &Sym| {
                let spells = self.admits_compact(frame, *name);
                let written = rules.zip(state);
                let written = written.map_or(0, |(rules, state)| rules.count(state, *name));
                let stand = children.iter().filter(|held| *held == name).count() as u64;
                let least = rules.map_or(1, |rules| rules.least(*name)).max(1);
                let child = written + stand < least && !(spells && frame.props.contains(name));
                let prop = !frame.props.contains(name) && !props.contains(name);
                if property {
                    prop && (!spells || child)
                } else {
                    child
                }
            };
            let Some(name) = meant.names().iter().copied().find(lacks) else {
                continue;
            };
            if property {
                props.push(name);
                let table = frame.table(self.tables).filter(|_| frame.declared());
                let binds = table.into_iter().flat_map(|table| table.props_named(name));
                let fields: Vec<usize> = binds.map(|bind| bind.field).collect();
                frame.rejected.extend(fields);
            }
            if !property || self.admits_compact(frame, name) {
                children.push(name);
            }
        }
        self.reported_absent(frame, &children.iter().copied().collect());
        children
    }

    /// The note that names what a property of `frame`'s node was likely
    /// meant to be. A required one is said to be so: where it is missing,
    /// this is all that is said of it.
    fn meant_note(&self, frame: &BindFrame, meant: &[String]) -> Option<String> {
        let note = near_miss_note(meant)?;
        let [one] = meant else {
            return Some(note);
        };
        let fields = &self.tables.decls[frame.owner.index()].fields;
        let name = self.def.names.get(one);
        let table = frame.table(self.tables).filter(|_| frame.declared());
        let required = table.zip(name).is_some_and(|(table, name)| {
            let mut fed = table.props_named(name).map(|bind| &fields[bind.field]);
            fed.any(|info| info.required && info.fallback.is_none() && info.derived.is_none())
        });
        if !required {
            return Some(note);
        }
        let node = self.name(frame.name);
        Some(format!("did you mean {one}, which {node} requires?"))
    }

    /// Hold the fields of a node that only one of `children` fills as
    /// reported: the child's own count says that it is missing.
    fn reported_absent(&self, frame: &mut BindFrame, children: &BTreeSet<Sym>) {
        let decl = self.def.bindings.get(frame.owner);
        let Some(decl) = decl.filter(|_| frame.declared() && !children.is_empty()) else {
            return;
        };
        // Each field one of them fills, unless something else does too.
        let mut filled: BTreeMap<Sym, bool> = BTreeMap::new();
        for held in &decl.fields {
            let only = matches!(
                &*held.sources,
                [Source::Child { name, .. } | Source::Children { name, .. }]
                    if children.contains(name)
            );
            let first = !filled.contains_key(&held.name);
            filled.insert(held.name, only && first);
        }
        let fields = &self.tables.decls[frame.owner.index()].fields;
        for (at, info) in fields.iter().enumerate() {
            if filled.get(&info.name) == Some(&true) {
                frame.rejected.push(at);
            }
        }
    }

    /// Whether the child `name` is one a case of `parent` takes, and the
    /// value that picks its case was refused, or is likely under a name
    /// nothing knows: which case holds, and so what the node takes, is not
    /// known until that is right.
    fn undecided(&self, scope: ScopeId, parent: Option<&BindFrame>, name: Sym) -> bool {
        let Some((parent, scope)) = parent.zip(self.def.bindings.scope(scope)) else {
            return false;
        };
        let info = &self.tables.decls[parent.owner.index()];
        let table = parent.table(self.tables);
        let misspelt = |at: usize| {
            let mut names = parent.misspelt.iter().flat_map(Meant::names);
            names.any(|name| {
                let mut fed = table.into_iter().flat_map(|table| table.props_named(*name));
                fed.any(|bind| bind.field == at) && !parent.props.contains(name)
            })
        };
        let refused = |rule: &CaseRule| {
            let mut fields = info.fields.iter();
            let at = fields.position(|field| field.name == rule.property);
            at.is_some_and(|at| parent.rejected.contains(&at) || misspelt(at))
        };
        parent.declared() && scope.case_plans.contains_key(&name) && info.cases.iter().any(refused)
    }

    /// The type one supplied item decodes as: the field's type, or its
    /// element type when the field collects.
    fn item_type(&self, owner: NodeDeclId, bind: Bind) -> Option<&'d TypeExpr> {
        let tables: &'d Tables = self.tables;
        let mut ty = tables.decls[owner.index()].fields[bind.field].ty.as_ref()?;
        while let TypeExpr::Optional(inner) = ty {
            ty = inner;
        }
        let gathered = self.gathered(ty, bind.mode, &mut Vec::new());
        Some(gathered.map_or(ty, |(_, item)| item))
    }

    /// The key type, of a map, and the item type of what `ty` gathers in
    /// `mode`: its list or map, or the only one a union has.
    fn gathered(
        &self,
        ty: &'d TypeExpr,
        mode: Mode,
        asked: &mut Vec<Sym>,
    ) -> Option<(Option<&'d TypeExpr>, &'d TypeExpr)> {
        let keyed = matches!(mode, Mode::Keyed);
        match present(ty) {
            TypeExpr::List(inner) if matches!(mode, Mode::Append) => Some((None, inner)),
            TypeExpr::Map(key, item) | TypeExpr::OrderedMap(key, item) if keyed => {
                Some((Some(key), item))
            }
            TypeExpr::Union(members) => self.only_gathered(&mut members.iter(), mode, asked),
            TypeExpr::Named(name) => {
                let def = self.def;
                match &def.types.get(def.types.lookup(*name)?)?.kind {
                    TypeKind::Map(map) if keyed => Some((Some(&map.key), &map.value)),
                    // Unions may name each other.
                    TypeKind::Union(union) if !asked.contains(name) => {
                        asked.push(*name);
                        let mut types = union.variants.iter().map(|v| &v.ty);
                        self.only_gathered(&mut types, mode, asked)
                    }
                    _ => None,
                }
            }
            _ => None,
        }
    }

    /// What the only one of `types` that gathers does.
    fn only_gathered(
        &self,
        types: &mut dyn Iterator<Item = &'d TypeExpr>,
        mode: Mode,
        asked: &mut Vec<Sym>,
    ) -> Option<(Option<&'d TypeExpr>, &'d TypeExpr)> {
        let mut gathered = types.filter_map(|ty| self.gathered(ty, mode, asked));
        gathered.next().filter(|_| gathered.next().is_none())
    }

    /// The variants of the union a supplied item belongs to, when its
    /// type names a union.
    fn union_of(&self, owner: NodeDeclId, bind: Bind) -> Option<&'d [Variant]> {
        let def = self.def;
        let TypeExpr::Named(name) = present(self.item_type(owner, bind)?) else {
            return None;
        };
        match &def.types.get(def.types.lookup(*name)?)?.kind {
            TypeKind::Union(union) => Some(&union.variants),
            _ => None,
        }
    }

    /// The key type of a keyed field.
    fn key_type(&self, owner: NodeDeclId, bind: Bind) -> Option<&'d TypeExpr> {
        let tables: &'d Tables = self.tables;
        let ty = tables.decls[owner.index()].fields[bind.field].ty.as_ref()?;
        self.gathered(ty, bind.mode, &mut Vec::new())?.0
    }

    fn field_label(&self, owner: NodeDeclId, field: usize) -> String {
        let node = self
            .def
            .bindings
            .get(owner)
            .map_or("", |d| self.name(d.name));
        let field = self.tables.decls[owner.index()].fields[field].name;
        format!("{node}.{}", self.name(field))
    }

    /// The qualifier source in effect at this position, never a later
    /// one: the field's chosen slot, else the definition's default.
    fn qualifier<'c>(&self, cx: &'c Cx<'_>, how: CheckAs) -> Option<&'c str> {
        text_in(cx, how.qualify.or(self.tables.namespace)?)
    }

    /// The qualifier in effect at this position for each reference type
    /// a text may hold: from the field's chosen slot, else the reference
    /// type's, else the definition's default.
    fn text_qualifiers(&self, cx: &Cx<'_>, how: CheckAs) -> Vec<(Sym, String)> {
        let held = self.tables.text_references.iter();
        held.filter_map(|(ty, own)| {
            let slot = how.qualify.or(*own).or(self.tables.namespace)?;
            Some((*ty, text_in(cx, slot)?.to_owned()))
        })
        .collect()
    }

    /// Check a payload value, whose mismatch names no concealed value.
    fn check_payload(
        &mut self,
        cx: &mut Cx<'_>,
        (def, ty): (&'d Definition, &TypeExpr),
        what: &str,
        value: Value,
        span: ByteSpan,
        conceal: bool,
    ) -> Option<Value> {
        let how = CheckAs {
            conceal,
            ..CheckAs::PLAIN
        };
        match self.decoded_in(cx, (def, ty), &value, span, how) {
            Some(Decoded::Same) => Some(value),
            Some(Decoded::Changed(decoded)) => Some(decoded),
            None => {
                self.mismatched_in(cx, (def, ty), What::Named(what), &value, span, conceal);
                None
            }
        }
    }

    /// Check a scalar against `ty`; a concealed value's mismatch never
    /// names the value.
    fn check_as(
        &mut self,
        cx: &mut Cx<'_>,
        ty: Option<&TypeExpr>,
        what: What<'_>,
        value: Value,
        span: ByteSpan,
        how: CheckAs,
    ) -> Option<Value> {
        // One that may only not be told is no secret for that.
        let secret = match what {
            What::Field(owner, at) => self.withholds(owner, at),
            _ => how.conceal,
        };
        if secret {
            self.stand_in(cx, what, &value, span);
        }
        let Some(ty) = ty else {
            return Some(value);
        };
        match self.decoded(cx, ty, &value, span, how) {
            Some(Decoded::Same) => Some(value),
            Some(Decoded::Changed(decoded)) => Some(decoded),
            None => {
                self.mismatched_as(cx, ty, what, &value, span, how.conceal);
                None
            }
        }
    }

    /// Warn of the text a withheld value is shown as, written as one: it
    /// reads as a secret that is there and is kept back.
    fn stand_in(&mut self, cx: &mut Cx<'_>, what: What<'_>, value: &Value, span: ByteSpan) {
        let written = matches!(value, Value::String(text) if text == WITHHELD);
        if !written || self.resolving.is_some() {
            return;
        }
        let what = self.spelled(what);
        self.report(
            cx,
            (STAND_IN, Severity::Warning, None),
            span,
            &[&what, WITHHELD],
            Vec::new(),
        );
    }

    /// What `value` decodes to as `ty`, reporting nothing.
    fn decoded(
        &self,
        cx: &Cx<'_>,
        ty: &TypeExpr,
        value: &Value,
        span: ByteSpan,
        how: CheckAs,
    ) -> Option<Decoded> {
        self.decoded_in(cx, (self.def, ty), value, span, how)
    }

    /// [`Self::decoded`], as a type of `def`, this schema or one it uses.
    fn decoded_in(
        &self,
        cx: &Cx<'_>,
        (def, ty): (&'d Definition, &TypeExpr),
        value: &Value,
        span: ByteSpan,
        how: CheckAs,
    ) -> Option<Decoded> {
        let decoder = if std::ptr::eq(def, self.def) {
            self.decoder
        } else {
            &def.runtime.get(def).decoder
        };
        let (source, locator) = (self.source, &self.locator);
        let at = At {
            site: &|| Location::new(source, locator.locate(span)),
            context: self.qualifier(cx, how),
            depth: 0,
            asked: None,
            open: None,
        };
        decoder.check(&def.types, &def.names, ty, value, at)
    }

    /// The policy a sensitive field's value passes on every output
    /// surface: the explicit one, or the sensitivity's fail-closed
    /// default.
    fn policy_for(&self, sensitivity: Sensitivity) -> OutputPolicy {
        self.output_policy
            .unwrap_or_else(|| OutputPolicy::default_for(sensitivity))
    }

    /// Whether a field of a sensitivity is kept from every message, name
    /// and link: a secret always, as a policy that hands values over
    /// does so in the items alone, and any other the policy withholds.
    fn concealing(&self) -> impl Fn(Sensitivity) -> bool + use<> {
        let policy = self.output_policy;
        move |held| {
            held == Sensitivity::Secret
                || policy.unwrap_or_else(|| OutputPolicy::default_for(held)) != OutputPolicy::Emit
        }
    }

    /// `value` without the secrets a policy hands over, as redacting them
    /// leaves it: nothing of it where the `whole` field is one, and else
    /// what every one of `types` leaves; `None` where no secret is handed over with it.
    fn without_secrets<'t>(
        &self,
        value: &Value,
        whole: bool,
        types: impl Iterator<Item = (&'t Definition, &'t TypeExpr)>,
    ) -> Option<Value> {
        if !self.tables.sensitive || self.policy_for(Sensitivity::Secret) != OutputPolicy::Emit {
            return None;
        }
        if whole {
            return OutputPolicy::Redact.apply(Value::Null);
        }
        let conceals = self.concealing();
        let policy = |held| match conceals(held) {
            true => OutputPolicy::Redact,
            false => OutputPolicy::Emit,
        };
        let public = types.fold(value.clone(), |value, (def, ty)| {
            withhold(def, ty, value, &policy)
        });
        (public != *value).then_some(public)
    }

    /// Whether a field's value is kept from every diagnostic that would
    /// otherwise quote it.
    fn conceals(&self, owner: NodeDeclId, field: usize) -> bool {
        self.tables.decls[owner.index()].fields[field]
            .sensitivity
            .is_some_and(self.concealing())
    }

    /// Whether no diagnostic may quote a field's value: the policy
    /// withholds it under the node's type or under one a case selects, or
    /// withholds the value the node now read is a part of.
    /// So is one that may be the rest of a withheld value.
    fn unquotable(&self, owner: NodeDeclId, field: usize) -> bool {
        self.masked || self.withholds(owner, field)
    }

    /// Whether the policy withholds a field's value, as
    /// [`Self::unquotable`] has it.
    fn withholds(&self, owner: NodeDeclId, field: usize) -> bool {
        let info = &self.tables.decls[owner.index()].fields[field];
        self.hidden
            || self.conceals(owner, field)
            || info.cased.iter().any(|held| self.concealing()(*held))
    }

    /// Whether a text read into a field may not be quoted: the field's own
    /// value, or one its type reads from the text.
    fn spells_withheld(&self, owner: NodeDeclId, field: usize) -> bool {
        self.withholds(owner, field)
            || self.tables.spells_sensitive(self.def, owner.index(), field)
                && (self.tables.decls[owner.index()].fields[field].ty.as_ref())
                    .is_some_and(|ty| crate::withhold::holds(self.def, ty, &self.concealing()))
    }

    fn labelled(&self, span: ByteSpan, message: String) -> Label {
        let at = self.locator.locate(span).start;
        Label::new(Some(self.path.clone()), span, message).with_position(at.line, at.column)
    }

    /// The property, or the child spelled as one, that an unbound argument
    /// written without quotes names and the node does not have yet.
    fn meant_label(&self, frame: &BindFrame, span: ByteSpan, value: &Value) -> Option<Label> {
        let Value::String(word) = value else {
            return None;
        };
        let written = self.text.get(span.start as usize..span.end as usize)?;
        if self.veiled || self.masked || written.trim() != word {
            return None;
        }
        // `name:value` and `name: value` are other languages' spelling.
        let named = self.def.names.get(word.split(':').next()?)?;
        let bound = frame.table(self.tables)?.prop(named).is_some();
        let takes = bound || self.admits_compact(frame, named);
        (takes && !frame.props.contains(&named)).then(|| {
            let message = format!("a property is written {}=VALUE", self.name(named));
            self.labelled(span, message)
        })
    }

    /// Whether the argument `at`, written at `span`, and the word before
    /// it both lack quotes, as the words of one text would.
    fn splits_a_text(&self, span: ByteSpan, at: u64) -> bool {
        let bare = |word: &str| {
            let value = word.rsplit('=').next().unwrap_or(word);
            let begins = value.starts_with(|ch: char| ch.is_alphabetic() || ch == '\'');
            begins && !value.contains(['"', '#', '{', '}', ';'])
        };
        let (Some(before), Some(written)) = (
            self.text.get(..span.start as usize),
            self.text.get(span.start as usize..span.end as usize),
        ) else {
            return false;
        };
        let line = before.rsplit('\n').next().unwrap_or(before);
        let word = line.split_whitespace().next_back();
        // The word before a node's first argument is its name, unless it
        // is a property.
        bare(written.trim())
            && word.is_some_and(|word| bare(word) && (at > 0 || word.contains('=')))
    }

    /// Whether a field no diagnostic may quote reads from within a child
    /// `name` of a node of `owner`.
    fn feeds_withheld(&self, owner: NodeDeclId, name: Sym) -> bool {
        let fields = &self.tables.decls[owner.index()].fields;
        let Some(decl) = self
            .def
            .bindings
            .get(owner)
            .filter(|_| self.tables.sensitive)
        else {
            return false;
        };
        let cased = decl.cases.iter().flat_map(|case| &case.fields);
        let mut feeding = decl.fields.iter().chain(cased).filter(|held| {
            held.sources.iter().any(|source| match source {
                Source::Child { name: held, .. }
                | Source::Children { name: held, .. }
                | Source::Entries { node: held, .. } => *held == name,
                _ => false,
            })
        });
        feeding.any(|held| {
            let mut declared = fields.iter().enumerate();
            declared.any(|(at, info)| info.name == held.name && self.spells_withheld(owner, at))
        })
    }

    /// Whether `value`, which a field or a slot held, is what a codec of
    /// `ty` made of a text: `ty` reads the text, not the object.
    fn made(
        &self,
        cx: &Cx<'_>,
        ty: &TypeExpr,
        value: &Value,
        span: ByteSpan,
        how: CheckAs,
    ) -> bool {
        matches!(value, Value::Map(_) | Value::List(_))
            && self.decoded(cx, ty, value, span, how).is_none()
            && (self.decoder).stands(&self.def.types, &self.def.names, ty, value)
    }

    /// Decode a context- or fallback-fed value against field `at`'s own
    /// type, as an explicit supply is; a `list<T>` field fed one `T`
    /// holds it as its one element.
    fn fed(
        &mut self,
        cx: &mut Cx<'_>,
        owner: NodeDeclId,
        at: usize,
        info: &FieldInfo,
        value: Value,
        span: ByteSpan,
    ) -> Option<Value> {
        let Some(ty) = info.ty.as_ref() else {
            return Some(value);
        };
        let what = What::Field(owner, at);
        let how = CheckAs {
            conceal: self.unquotable(owner, at),
            qualify: info.qualify,
        };
        if self.made(cx, ty, &value, span, how) {
            return Some(value);
        }
        let mut bare = ty;
        while let TypeExpr::Optional(inner) | TypeExpr::Nullable(inner) = bare {
            bare = inner;
        }
        match (bare, &value) {
            (TypeExpr::List(_), Value::List(_)) => {
                self.check_as(cx, Some(ty), what, value, span, how)
            }
            (TypeExpr::List(inner), _) => self
                .check_as(cx, Some(inner), what, value, span, how)
                .map(|element| Value::List(vec![element])),
            _ => self.check_as(cx, Some(ty), what, value, span, how),
        }
    }

    /// Supply a raw-bound node's raw field with the text strictly
    /// between its children block's braces, at that span: the event
    /// closing the node is the block's `}`.
    fn raw(&mut self, cx: &mut Cx<'_>, frame: &mut BindFrame, open: u32) {
        let Kind::Declared { decl, .. } = frame.kind else {
            return;
        };
        let Some(raw) = self.tables.decls[decl.index()].raw.clone() else {
            return;
        };
        let close = cx.span().start.max(open);
        let Some(text) = self.text.get(open as usize..close as usize) else {
            return;
        };
        let span = ByteSpan::new(open, close);
        let subtree = kdlith_model::RawSubtree::new(
            std::sync::Arc::from(text),
            self.source,
            self.locator.locate(span),
            self.path.clone(),
        )
        .with_schema(raw.schema, raw.profile);
        self.take(cx, frame, raw.bind, Value::Raw(Box::new(subtree)), span);
    }

    /// Decode one scalar of a node's syntax and hand it to its field.
    fn take(
        &mut self,
        cx: &mut Cx<'_>,
        frame: &mut BindFrame,
        bind: Bind,
        value: Value,
        span: ByteSpan,
    ) {
        let owner = frame.owner;
        let ty = self.item_type(owner, bind);
        let what = What::Field(owner, bind.field);
        let conceal = self.unquotable(owner, bind.field);
        let qualify = self.tables.decls[owner.index()].fields[bind.field]
            .under(bind.case)
            .qualify;
        let how = CheckAs { conceal, qualify };
        match self.check_as(cx, ty, what, value, span, how) {
            Some(value) => {
                if self.decoder.reads_texts() {
                    // The qualifiers in effect here may not be those the
                    // node closes under.
                    let site = TextSite {
                        key: None,
                        qualifiers: self.text_qualifiers(cx, how),
                    };
                    frame.texts.insert(span.start, site);
                }
                self.route(cx, frame, bind, value, span);
            }
            None => frame.rejected.push(bind.field),
        }
    }

    /// Read each reference the texts of a node hold, from the value every
    /// field came to and under the type the node binds as, keeping them
    /// with the node until the item it stands in is emitted. A node
    /// within this one has read its own; a withheld value is not read.
    fn text_references(
        &mut self,
        cx: &mut Cx<'_>,
        frame: &mut BindFrame,
        values: &[Option<Value>],
        selected: Option<&'d TypeExpr>,
        extras: &[(&'d str, Value)],
    ) {
        let owner = frame.owner;
        let def = self.def;
        let tables: &'d Tables = self.tables;
        let selected = selected.and_then(|selected| Chosen::of(def, selected));
        let typed = |name: &str| selected.as_ref()?.field(name);
        let local = (selected.as_ref()).is_none_or(|selected| std::ptr::eq(selected.def, def));
        let conceals = self.concealing();
        let withheld = |field: &FieldDef| field.sensitivity.is_some_and(&conceals);
        for (at, info) in tables.decls[owner.index()].fields.iter().enumerate() {
            let Some(value) = values.get(at).and_then(Option::as_ref) else {
                continue;
            };
            let chosen = typed(self.name(info.name));
            // A type of a used schema reads no text's references here, as
            // for a field typed as one.
            let read = chosen.filter(|_| local).map(|field| &field.ty);
            let Some(ty) = read.or(info.ty.as_ref()) else {
                continue;
            };
            if self.conceals(owner, at) || chosen.is_some_and(withheld) {
                continue;
            }
            let mut bare = ty;
            while let TypeExpr::Optional(inner) | TypeExpr::Nullable(inner) = bare {
                bare = inner;
            }
            let trace = frame.traces.get(at).cloned().unwrap_or_default();
            match (bare, value) {
                (TypeExpr::List(inner), Value::List(items)) => {
                    let written = written_at(&trace, items.len());
                    for (item, written) in items.iter().zip(written) {
                        self.texts_of(cx, frame, at, (inner, item), None, written);
                    }
                }
                (
                    TypeExpr::Map(key, inner) | TypeExpr::OrderedMap(key, inner),
                    Value::Map(entries),
                ) => {
                    let written = written_at(&trace, entries.len());
                    for (entry, written) in entries.iter().zip(written) {
                        let key = Some((key.as_ref(), entry.key.as_str()));
                        self.texts_of(cx, frame, at, (inner, &entry.value), key, written);
                    }
                }
                (ty, value) => {
                    let written = written_at(&trace, 1).pop().flatten();
                    self.texts_of(cx, frame, at, (ty, value), None, written);
                }
            }
        }
        for (name, value) in extras.iter().filter(|_| local) {
            let Some(field) = typed(name).filter(|field| !withheld(field)) else {
                continue;
            };
            let mut found = Vec::new();
            let within = Texts {
                types: &def.types,
                names: &def.names,
                conceals: &conceals,
                decoded: false,
            };
            self.decoder
                .text_references(&within, &field.ty, value, true, &mut found);
            let what = format!("{}.{name}", self.name(frame.name));
            let field = (field.name, What::Named(&what), CheckAs::PLAIN);
            self.keep_texts(cx, frame, field, found, None);
        }
    }

    /// Keep what the nodes within `frame` handed it, which the type the
    /// node binds as has a say in: what a withheld value holds is
    /// withheld with it, as its nodes' names and the references in their
    /// texts would tell of it.
    fn keep_handed(&self, frame: &mut BindFrame, selected: Option<&'d TypeExpr>) {
        let selected = selected.and_then(|selected| Chosen::of(self.def, selected));
        let infos = &self.tables.decls[frame.owner.index()].fields;
        for (at, mut held) in std::mem::take(&mut frame.handed) {
            let chosen = selected
                .as_ref()
                .zip(infos.get(at))
                .and_then(|(selected, info)| selected.field(self.name(info.name)));
            let withheld = chosen.and_then(|field| field.sensitivity);
            if self.conceals(frame.owner, at) || withheld.is_some_and(self.concealing()) {
                continue;
            }
            match &mut frame.within {
                Some(within) => within.append(&mut held),
                None => frame.within = Some(held),
            }
        }
    }

    /// Read the texts of one value, or one element or entry, of the
    /// field at `at`: `written` is where the document spells
    /// it, `None` for one something else supplied.
    fn texts_of(
        &mut self,
        cx: &mut Cx<'_>,
        frame: &mut BindFrame,
        at: usize,
        (ty, value): (&TypeExpr, &Value),
        key: Option<(&TypeExpr, &str)>,
        written: Option<ByteSpan>,
    ) {
        let owner = frame.owner;
        let (def, decoder) = (self.def, self.decoder);
        let within = Texts {
            types: &def.types,
            names: &def.names,
            conceals: &self.concealing(),
            decoded: false,
        };
        let info = &self.tables.decls[owner.index()].fields[at];
        let info = info.under(self.frame_case(frame));
        let how = CheckAs {
            conceal: false,
            qualify: info.qualify,
        };
        let field = info.name;
        if let Some((ty, key)) = key {
            let mut found = Vec::new();
            decoder.key_references(&within, ty, key, &mut found);
            let spelled = written.map(|written| {
                let site = frame.texts.get(&written.start);
                let key = site.and_then(|site| site.key).unwrap_or(written);
                (written, key)
            });
            let field = (field, What::Field(owner, at), how);
            self.keep_texts(cx, frame, field, found, spelled);
        }
        let mut found = Vec::new();
        decoder.text_references(&within, ty, value, written.is_none(), &mut found);
        let field = (field, What::Field(owner, at), how);
        self.keep_texts(cx, frame, field, found, written.map(|at| (at, at)));
    }

    /// Keep each reference found in a field's texts, checked against its
    /// reference type. `spelled` is where the value holding them was
    /// written and the string among it that spells them; a value nothing
    /// in the document spells is the node's.
    fn keep_texts(
        &mut self,
        cx: &mut Cx<'_>,
        frame: &mut BindFrame,
        (field, what, how): (Sym, What<'_>, CheckAs),
        found: Vec<decode::TextMatch<'_>>,
        spelled: Option<(ByteSpan, ByteSpan)>,
    ) {
        if found.is_empty() {
            return;
        }
        let node = self
            .def
            .bindings
            .get(frame.owner)
            .map_or("", |decl| self.name(decl.name));
        let qualifiers = spelled
            .and_then(|(value, _)| Some(frame.texts.get(&value.start)?.qualifiers.clone()))
            .unwrap_or_else(|| self.text_qualifiers(cx, how));
        let mut spelling: Option<(&str, Spelling)> = None;
        for held in found {
            let place = match spelled {
                Some((_, span)) => {
                    let known = spelling
                        .take()
                        .filter(|(text, _)| std::ptr::eq(*text, held.text));
                    let (_, known) =
                        spelling.insert(known.unwrap_or_else(|| {
                            (held.text, Spelling::new(held.text, self.text, span))
                        }));
                    known.of(held.text, &held.range)
                }
                None => frame.span,
            };
            let ty = TypeExpr::Named(held.reference);
            let written = Value::String(held.text[held.range.clone()].to_owned());
            let decoded = {
                let (source, locator) = (self.source, &self.locator);
                let at = At {
                    site: &|| Location::new(source, locator.locate(place)),
                    context: qualifiers
                        .iter()
                        .find(|(ty, _)| *ty == held.reference)
                        .map(|(_, qualifier)| qualifier.as_str()),
                    depth: 0,
                    asked: None,
                    open: None,
                };
                self.decoder
                    .check(&self.def.types, &self.def.names, &ty, &written, at)
            };
            match decoded {
                Some(Decoded::Changed(Value::Reference(reference))) => {
                    let ty = self.name(held.reference);
                    let held =
                        kdlith_model::TextReference::new(ty, node, self.name(field), reference);
                    frame.within.get_or_insert_default().references.push(held);
                }
                Some(_) => {}
                None => self.mismatched_as(cx, &ty, what, &written, place, how.conceal),
            }
        }
    }

    /// Register the identity a node composes without being a
    /// declaration, keeping it with the node until the item it stands in
    /// is emitted; whether it composed one.
    fn register(
        &mut self,
        cx: &mut Cx<'_>,
        frame: &mut BindFrame,
        values: &[Option<Value>],
        typed_as: Option<&'d TypeExpr>,
        extras: &[(&'d str, Value)],
    ) -> bool {
        let tables: &'d Tables = self.tables;
        let info = &tables.decls[frame.owner.index()];
        let type_name = match typed_as {
            Some(TypeExpr::Named(typed)) => self.name(*typed).to_owned(),
            // A type of a used schema is no name of this one's.
            _ => info.type_name.clone(),
        };
        let Some(identity) = self.compose_identity(cx, frame, values, &type_name) else {
            return false;
        };
        let labels: Vec<String> = match &info.identity {
            IdentityBind::Composed { fields, .. } => fields
                .iter()
                .map(|(field, _)| self.name(*field).to_owned())
                .collect(),
            IdentityBind::Fallback(_) => Vec::new(),
        };
        let labels = if labels.len() == identity.name.0.len() {
            labels
        } else {
            Vec::new()
        };
        let selected = typed_as.and_then(|ty| Chosen::of(self.def, ty));
        let conceals = self.concealing();
        let withheld = |name: Sym| {
            let chosen = selected.as_ref()?.field(self.name(name))?;
            chosen.sensitivity.filter(|held| conceals(*held))
        };
        let origin = OriginId(frame.node.index);
        let scalar = |value: &Value| !matches!(value, Value::Map(_) | Value::Raw(_));
        let mut fields = Vec::new();
        for (at, (field, value)) in info.fields.iter().zip(values).enumerate() {
            let Some(value) = value else {
                continue;
            };
            let plain = match value {
                Value::List(items) => items.iter().all(scalar),
                value => scalar(value),
            };
            if plain && !self.conceals(frame.owner, at) && withheld(field.name).is_none() {
                fields.push(Field::new(self.name(field.name), value.clone(), origin));
            }
        }
        let site = self.location(frame.span);
        // Told here: a secret, or a value with parts, is no field above.
        let declared = self.def.bindings.get(frame.owner);
        let rule = declared.and_then(|decl| decl.identity.as_ref()?.referenced);
        let excused = rule.and_then(|rule| rule.unless).is_some_and(|unless| {
            let at = info.fields.iter().position(|field| field.name == unless);
            let supplied = || extras.iter().find(|(name, _)| *name == self.name(unless));
            at.and_then(|at| values[at].as_ref())
                .or_else(|| supplied().map(|(_, value)| value))
                .is_some_and(crate::link::holds)
        });
        let held = kdlith_model::HeldIdentity::new(identity, type_name, site, labels, fields)
            .with_until(cx.span().end)
            .with_excused(excused);
        frame.within.get_or_insert_default().identities.push(held);
        true
    }

    /// Land a value in the frame owning its field, or carry it up when
    /// `target` is a nested or scalar part of that owner.
    fn route(
        &mut self,
        cx: &mut Cx<'_>,
        target: &mut BindFrame,
        bind: Bind,
        value: Value,
        span: ByteSpan,
    ) {
        if !target.declared() {
            target.carried.push((bind, value, span));
            return;
        }
        let owner = target.owner;
        let node = self.name(target.name);
        let slot = &mut target.fields[bind.field];
        if bind.mode == Mode::Append && slot.as_ref().is_some_and(Supplied::is_empty) {
            *slot = None;
        }
        match bind.mode {
            Mode::Single => match slot {
                None => *slot = Some(Supplied::new(value, span)),
                Some(_) => {
                    let label = self.field_label(owner, bind.field);
                    self.diagnose(cx, COLLISION, span, &[&label, node]);
                }
            },
            Mode::Append => match slot {
                None => *slot = Some(Supplied::new(Value::List(vec![value]), span)),
                Some(Supplied {
                    value: Value::List(items),
                    more,
                    ..
                }) => {
                    items.push(value);
                    more.push(span);
                }
                Some(_) => {
                    let label = self.field_label(owner, bind.field);
                    self.diagnose(cx, COLLISION, span, &[&label, node]);
                }
            },
            Mode::Keyed => {
                let Value::Map(mut pair) = value else {
                    return;
                };
                let Some(entry) = pair.pop() else {
                    return;
                };
                match slot {
                    None => *slot = Some(Supplied::new(Value::Map(vec![entry]), span)),
                    Some(Supplied {
                        value: Value::Map(entries),
                        more,
                        keys,
                        ..
                    }) => {
                        if frame::repeats(entries, keys, &entry.key) {
                            let key = entry.key;
                            let label = self.field_label(owner, bind.field);
                            let conceal = self.unquotable(owner, bind.field);
                            let key = if conceal { CONCEALED } else { key.as_str() };
                            self.diagnose(cx, DUPLICATE_KEY, span, &[key, &label]);
                        } else {
                            entries.push(entry);
                            more.push(span);
                        }
                    }
                    Some(_) => {
                        let label = self.field_label(owner, bind.field);
                        self.diagnose(cx, COLLISION, span, &[&label, node]);
                    }
                }
            }
        }
    }

    /// A field's value as the header knows it: explicit, then context,
    /// then the field's fallback.
    fn header_value(&self, cx: &Cx<'_>, frame: &BindFrame, field: Sym) -> Option<Value> {
        self.header_held(cx, frame, field).map(Known::into_value)
    }

    fn header_held(&self, cx: &Cx<'_>, frame: &BindFrame, field: Sym) -> Option<Known> {
        let infos = &self.tables.decls[frame.owner.index()].fields;
        let at = infos.iter().position(|info| info.name == field)?;
        if let Some(supplied) = &frame.fields[at] {
            return Some(Known::Read(supplied.value.clone()));
        }
        let info = infos[at].under(self.frame_case(frame));
        info.context
            .and_then(|context| cx.context().get(context.slot))
            .map(|held| Known::Read(held.value.clone()))
            .or_else(|| self.fallback(cx, frame, info))
    }

    /// What fills a field nothing supplies: the fallback the type a case
    /// selects gives it, else the node's own. A field that type does not
    /// declare takes none.
    fn fallback(&self, cx: &Cx<'_>, frame: &BindFrame, info: &FieldInfo) -> Option<Known> {
        let own = || info.fallback.clone().map(Known::Read);
        let Some(chosen) = self.selects(cx, frame, info.name) else {
            return own();
        };
        let field = chosen.field(self.name(info.name))?;
        self.literal_fallback(cx, frame, &chosen, field)
            .map(Known::Made)
            .or_else(own)
    }

    /// The object type `frame`'s case selects, as what fills its field
    /// `field` asks: none where that is the node's own, the shape of a
    /// path's subject, or where the case is read from that field.
    fn selects(&self, cx: &Cx<'_>, frame: &BindFrame, field: Sym) -> Option<Chosen<'d>> {
        let tables: &'d Tables = self.tables;
        let info = &tables.decls[frame.owner.index()];
        if info.cases.is_empty()
            || info.path_value.is_some()
            || info.cases.iter().any(|case| case.property == field)
        {
            return None;
        }
        let at = frame.selected.unwrap_or_else(|| {
            (info.cases.iter()).position(|case| {
                let held = self.header_value(cx, frame, case.property);
                held.as_ref() == Some(&case.equals)
            })
        });
        let case = at.and_then(|at| info.cases.get(at));
        let ty = case.map(|case| &case.ty).or(info.otherwise.as_ref());
        self.chosen(frame.owner, ty)
    }

    /// The literal fallback of a selected type's field, decoded as the
    /// node's own are; the compiler checked that it fits.
    fn literal_fallback(
        &self,
        cx: &Cx<'_>,
        frame: &BindFrame,
        chosen: &Chosen<'d>,
        field: &FieldDef,
    ) -> Option<Value> {
        let fallback = field.fallback.as_ref()?.literal()?.clone();
        let fed = At {
            site: &|| self.location(frame.span),
            context: self.qualifier(cx, CheckAs::PLAIN),
            depth: 0,
            asked: None,
            open: None,
        };
        let (types, names) = (&chosen.def.types, &chosen.def.names);
        match (chosen.decoder()).check(types, names, &field.ty, &fallback, fed) {
            Some(Decoded::Changed(decoded)) => Some(decoded),
            _ => Some(fallback),
        }
    }

    /// Resolve every field of a closing declared node: explicit values,
    /// context under its policy, fallbacks, empty collections, and the
    /// required check. Returns the values by field position.
    fn finish_fields(
        &mut self,
        cx: &mut Cx<'_>,
        parent: Option<&BindFrame>,
        frame: &mut BindFrame,
    ) -> Vec<Option<Value>> {
        let owner = frame.owner;
        let tables: &'d Tables = self.tables;
        let infos = &tables.decls[owner.index()].fields;
        let count = infos.len();
        let mut values: Vec<Option<Value>> = vec![None; count];
        let mut traces = vec![Trace::default(); count];
        let site = self.location(frame.span);
        // A case-level field resolves only while its case matches, which the
        // node's header has settled.
        self.settle_case(cx, frame);
        let case = frame.case.flatten();
        let keyed = |info: &FieldInfo| {
            let derived = &info.under(case).derived;
            matches!(derived, Some(Derived::Ordinal { key: Some(_) }))
        };
        if infos.iter().any(keyed) {
            frame.settled = vec![false; count];
        }
        // The fields the cases select by come first: what fills the others
        // depends on the case.
        let cases = &tables.decls[owner.index()].cases;
        let selects = |at: &usize| cases.iter().any(|case| case.property == infos[*at].name);
        let (first, rest): (Vec<usize>, Vec<usize>) = (0..count).partition(selects);
        let dispatch = first.len();
        // What a tainted slot fills makes the node one to withhold, but not
        // what stands in the node itself.
        let from_slot = |cx: &Cx<'_>, info: &FieldInfo| {
            let slot = info.context.map(|context| context.slot);
            let held = slot.and_then(|slot| cx.context().get(slot));
            held.is_some_and(SlotValue::is_untold)
        };
        let withheld = self.masked || infos.iter().any(|info| from_slot(cx, info));
        for (turn, at) in first.into_iter().chain(rest).enumerate() {
            if turn == dispatch && !cases.is_empty() {
                frame.selected = Some(cases.iter().position(|case| {
                    let held = infos.iter().position(|info| info.name == case.property);
                    held.and_then(|at| values[at].as_ref()) == Some(&case.equals)
                }));
            }
            let info = &infos[at];
            if let Some(settled) = frame.settled.get_mut(at) {
                *settled = true;
            }
            if !info.admitted(case) {
                continue;
            }
            let info = info.under(case);
            let explicit = frame.fields[at].take();
            let held = explicit.as_ref().filter(|_| withheld);
            if held.is_some_and(|held| self.is_clear(frame, held)) {
                frame.clear.push(at);
            }
            // The slot's value is copied only where the field takes it.
            let slot = info.context.map(|context| context.slot);
            // A value the context got from the rest of a withheld one is told
            // no more here than there.
            if from_slot(cx, info) {
                self.masked = true;
                self.untold.place(cx.source(), frame.span.start, 0);
            }
            let explicit_trace = explicit
                .as_ref()
                .map(|supplied| self.supplied_trace(supplied));
            let (value, mut trace) = match (explicit, info.context) {
                (Some(supplied), Some(context)) => {
                    if context.policy == Some(ContextPolicy::Fixed)
                        && let Some(held) = slot.and_then(|slot| cx.context().get(slot))
                        && held.value != supplied.value
                    {
                        let field = self.field_label(owner, at);
                        let (ours, theirs) = if self.unquotable(owner, at) {
                            (CONCEALED.to_owned(), CONCEALED.to_owned())
                        } else {
                            (decode::found(&supplied.value), decode::found(&held.value))
                        };
                        let slot = self.name(context.name);
                        let values = [field.as_str(), &ours, slot, &theirs];
                        self.diagnose(cx, CONTEXT_DISAGREES, supplied.span, &values);
                    }
                    (Some(supplied.value), explicit_trace.unwrap_or_default())
                }
                (Some(supplied), None) => {
                    (Some(supplied.value), explicit_trace.unwrap_or_default())
                }
                (None, Some(context)) => {
                    let held = slot.and_then(|slot| cx.context().get(slot)).cloned();
                    if held.is_none()
                        && context.policy.is_none()
                        && info.required
                        && info.derived.is_none()
                        && info.fallback.is_none()
                        && self.fallback(cx, frame, info).is_none()
                    {
                        let slot = self.name(context.name);
                        self.diagnose(cx, CONTEXT_UNAVAILABLE, frame.span, &[slot]);
                        continue;
                    }
                    match held {
                        Some(held) => match self.fed(cx, owner, at, info, held.value, frame.span) {
                            Some(value) => (
                                Some(value),
                                Trace::derived(Derivation::Context, site, vec![held.trace]),
                            ),
                            None => {
                                frame.rejected.push(at);
                                continue;
                            }
                        },
                        None => (None, Trace::default()),
                    }
                }
                (None, None) => (None, Trace::default()),
            };
            let defaulted = value.is_none();
            // A derived source counts its ordinal for every occurrence of
            // the node, whether or not this field derives, so explicit and
            // derived siblings number together; it supplies the field only
            // when neither an explicit supply nor context did.
            let mut derived: Option<(Value, Derivation)> = None;
            if let Some(spec) = &info.derived {
                let ordinal = match spec {
                    Derived::Ordinal { key } => {
                        self.count_ordinal(cx, parent, frame, &values, *key)
                    }
                    Derived::Parent { .. } => None,
                };
                if defaulted {
                    let candidate =
                        self.derive_value(cx, parent, frame, &values, (spec.clone(), ordinal));
                    if let Some((candidate, how)) = candidate {
                        let how_to_check = CheckAs {
                            conceal: self.unquotable(owner, at),
                            qualify: info.qualify,
                        };
                        match self.check_as(
                            cx,
                            info.ty.as_ref(),
                            What::Field(owner, at),
                            candidate,
                            frame.span,
                            how_to_check,
                        ) {
                            Some(value) => {
                                derived = Some((value, how));
                                if withheld && self.is_clear_above(parent, spec) {
                                    frame.clear.push(at);
                                }
                            }
                            None => frame.rejected.push(at),
                        }
                    }
                }
            }
            let mut resolved = None;
            let value = value.or_else(|| derived.as_ref().map(|(value, _)| value.clone()));
            let value = match value {
                Some(value) => Some(value),
                None => match self.fallback(cx, frame, info) {
                    // Of the selected type already.
                    Some(Known::Made(value)) => Some(value),
                    Some(Known::Read(fallback)) => {
                        let fed = self.fed(cx, owner, at, info, fallback, frame.span);
                        if fed.is_none() {
                            frame.rejected.push(at);
                        } else if withheld && self.is_fixed(frame) && info.expand.is_empty() {
                            frame.clear.push(at);
                        }
                        fed
                    }
                    None => None,
                },
            };
            let value = match value {
                Some(value) => Some(value),
                // A value was written, and refused where it stands.
                None if frame.rejected.contains(&at) => None,
                None => match self.resolve_value(cx, frame, at, info) {
                    Resolution::Resolved(value, origin) => {
                        resolved = Some(origin);
                        Some(value)
                    }
                    Resolution::Failed => {
                        frame.rejected.push(at);
                        None
                    }
                    Resolution::NotAsked => None,
                },
            };
            let value = value.or(match info.collect {
                Collect::List => Some(Value::List(Vec::new())),
                Collect::Map => Some(Value::Map(Vec::new())),
                Collect::No => None,
            });
            if defaulted && value.is_some() {
                trace = match derived.as_ref().map(|&(_, how)| how) {
                    Some(how) => Trace::derived(how, site, Vec::new()),
                    None => resolved
                        .unwrap_or_else(|| Trace::derived(Derivation::Default, site, Vec::new())),
                };
            }
            let expands = !info.expand.is_empty();
            let value = match value {
                Some(Value::Map(entries)) if expands => {
                    let mut entries = entries;
                    let before = entries.len();
                    self.splice_expansions(cx, (owner, at), &info.expand, frame.span, &mut entries);
                    if entries.len() > before {
                        trace = Trace::derived(Derivation::Expansion, site, vec![trace]);
                    }
                    Some(Value::Map(entries))
                }
                None if expands => {
                    let mut entries = Vec::new();
                    self.splice_expansions(cx, (owner, at), &info.expand, frame.span, &mut entries);
                    if !entries.is_empty() {
                        trace = Trace::derived(Derivation::Expansion, site, Vec::new());
                    }
                    (!entries.is_empty()).then_some(Value::Map(entries))
                }
                other => other,
            };
            if value.is_some() {
                traces[at] = trace;
            }
            // One with a fallback is without it only where the selected
            // type has no such field.
            let asked = info.required && info.fallback.is_none();
            if value.is_none() && asked && !frame.rejected.contains(&at) {
                let node = self.name(frame.name);
                let field = self.written(owner, info.name);
                let note = self.unfilled(owner, self.name(info.name), frame.span);
                let notes = note.into_iter().collect();
                self.diagnose_labeled(cx, MISSING_FIELD, frame.span, &[node, &field], notes);
            }
            values[at] = value;
        }
        frame.traces = traces;
        values
    }

    /// Resolve an absent computed-default field through the registered
    /// value resolver, descriptors passed as data only. A decline is
    /// `KDLITH-BND009`, a mistyped value `KDLITH-BND003`.
    fn resolve_value(
        &mut self,
        cx: &mut Cx<'_>,
        frame: &BindFrame,
        at: usize,
        info: &FieldInfo,
    ) -> Resolution {
        let (Some(dependencies), Some(resolver)) = (&info.computed, self.resolver.clone()) else {
            return Resolution::NotAsked;
        };
        self.consulted = true;
        let def = self.def;
        let providers: Vec<&ProviderDecl> = dependencies
            .iter()
            .filter_map(|dep| def.providers.iter().find(|provider| provider.id == *dep))
            .collect();
        let mut context = BTreeMap::new();
        for (slot, slot_info) in cx.context().layout().slots().zip(self.tables.slots.iter()) {
            if let Some(held) = cx.context().get(slot) {
                context.insert(self.name(slot_info.name).to_owned(), held.value.clone());
            }
        }
        let ty = info
            .ty
            .as_ref()
            .map(|ty| summary::expr(&def.names, ty))
            .unwrap_or_default();
        let site = self.location(frame.span);
        let outcome = {
            let call = ResolutionCall {
                source: &self.path,
                site,
                node: self.name(frame.name),
                field: self.name(info.name),
                ty: &ty,
                sensitivity: info.sensitivity,
                dependencies,
                providers: &providers,
                context: &context,
            };
            resolver.resolve(&call)
        };
        let label = What::Field(frame.owner, at);
        match outcome {
            Ok(value) => {
                let conceal = self.unquotable(frame.owner, at);
                let how = CheckAs {
                    conceal,
                    qualify: info.qualify,
                };
                // Such a value stands nowhere in the document.
                self.resolving = Some(dependencies.join(", "));
                let checked = self.check_as(cx, info.ty.as_ref(), label, value, frame.span, how);
                self.resolving = None;
                match checked {
                    Some(value) => {
                        if info.sensitivity == Some(Sensitivity::Secret) {
                            self.resolved_secret = true;
                        } else {
                            let span = (frame.span.start, frame.span.end);
                            let field = self.name(info.name);
                            self.resolved.push(span, field, &value);
                        }
                        let named = providers.iter().map(|p| p.id.clone()).collect();
                        Resolution::Resolved(value, Trace::resolved(site, named))
                    }
                    None => Resolution::Failed,
                }
            }
            Err(unresolvable) => {
                let node = self.name(frame.name);
                let label = self.field_label(frame.owner, at);
                let values = [label.as_str(), node, unresolvable.reason()];
                self.diagnose(cx, UNRESOLVED_VALUE, frame.span, &values);
                Resolution::Failed
            }
        }
    }

    /// The next 1-based ordinal of a derived ordinal source: the node's
    /// close-order position among same-named siblings of one parent whose
    /// key field holds the same key text. A node with no key text counts
    /// nowhere and derives nothing.
    fn count_ordinal(
        &mut self,
        cx: &Cx<'_>,
        parent: Option<&BindFrame>,
        frame: &BindFrame,
        values: &[Option<Value>],
        key: Option<Sym>,
    ) -> Option<u64> {
        let key_text = match key {
            None => String::new(),
            Some(key) => self.ordinal_text(cx, parent, frame, values, key)?,
        };
        let node = parent.map(|parent| parent.node);
        let counter = self
            .ordinals
            .entry((node, frame.name, key_text))
            .or_insert(0);
        *counter += 1;
        Some(*counter)
    }

    /// The value a derived source supplies for a field nothing else did:
    /// an ordinal spelled through its key, or the enclosing node's bound
    /// field. `None` leaves the field absent for the required check.
    fn derive_value(
        &mut self,
        cx: &Cx<'_>,
        parent: Option<&BindFrame>,
        frame: &BindFrame,
        values: &[Option<Value>],
        (spec, ordinal): (Derived, Option<u64>),
    ) -> Option<(Value, Derivation)> {
        match spec {
            Derived::Ordinal { key } => {
                let ordinal = ordinal?;
                let text = match key {
                    None => ordinal.to_string(),
                    Some(key) => {
                        let text = self.ordinal_text(cx, parent, frame, values, key)?;
                        format!("{text}.{ordinal}")
                    }
                };
                Some((Value::String(text), Derivation::Ordinal))
            }
            Derived::Parent { field } => {
                Some((self.parent_value(parent?, field)?, Derivation::Parent))
            }
        }
    }

    /// Whether a message may tell what the enclosing node `parent` gave a
    /// field derived by `spec`.
    fn is_clear_above(&self, parent: Option<&BindFrame>, spec: &Derived) -> bool {
        let (Some(parent), Derived::Parent { field }) = (parent, spec) else {
            return false;
        };
        let fields = &self.tables.decls[parent.owner.index()].fields;
        let at = fields.iter().position(|info| info.name == *field);
        let held = at.and_then(|at| Some((at, parent.fields.get(at)?.as_ref()?)));
        held.is_some_and(|(at, held)| {
            self.is_clear(parent, held) && !self.withholds(parent.owner, at)
        })
    }

    /// What the header of the enclosing node `parent` gave its `field`.
    fn parent_value(&self, parent: &BindFrame, field: Sym) -> Option<Value> {
        let fields = &self.tables.decls[parent.owner.index()].fields;
        let at = fields.iter().position(|info| info.name == field)?;
        Some(parent.fields.get(at)?.as_ref()?.value.clone())
    }

    /// The text the field `key` counts an ordinal by: of its value where
    /// that is resolved among `values`, else of what will fill it.
    fn ordinal_text(
        &self,
        cx: &Cx<'_>,
        parent: Option<&BindFrame>,
        frame: &BindFrame,
        values: &[Option<Value>],
        key: Sym,
    ) -> Option<String> {
        let fields = &self.tables.decls[frame.owner.index()].fields;
        let at = fields.iter().position(|info| info.name == key)?;
        if !fields[at].admitted(self.frame_case(frame)) {
            return None;
        }
        if frame.settled.get(at) == Some(&true) {
            return ordinal_key(values.get(at)?.clone()?);
        }
        if let Some(supplied) = &frame.fields[at] {
            return ordinal_key(supplied.value.clone());
        }
        let info = fields[at].under(self.frame_case(frame));
        let held = info.context.is_some_and(|context| {
            let slot = cx.context().get(context.slot);
            slot.is_some()
        });
        let derived = match &info.derived {
            Some(Derived::Parent { field }) if !held => {
                parent.and_then(|parent| self.parent_value(parent, *field))
            }
            _ => None,
        };
        let held = derived.map(Known::Read);
        let value = match held.or_else(|| self.header_held(cx, frame, key))? {
            Known::Made(value) => return ordinal_key(value),
            Known::Read(value) => value,
        };
        let how = CheckAs {
            conceal: true,
            qualify: info.qualify,
        };
        let decoded = info
            .ty
            .as_ref()
            .and_then(|ty| self.decoded(cx, ty, &value, frame.span, how));
        ordinal_key(match decoded {
            Some(Decoded::Changed(decoded)) => decoded,
            _ => value,
        })
    }

    /// How an explicitly supplied value came to be: written literally
    /// at its span, or — for a collection gathered from several
    /// supplies — merged at the node from each literal supply.
    fn supplied_trace(&mut self, supplied: &Supplied) -> Trace {
        let first = Trace::literal(self.location(supplied.span));
        if supplied.more.is_empty() {
            return first;
        }
        let mut inputs = vec![first];
        for span in &supplied.more {
            inputs.push(Trace::literal(self.location(*span)));
        }
        let start = supplied.span.start;
        let end = supplied
            .more
            .iter()
            .map(|span| span.end)
            .max()
            .unwrap_or(start);
        let gathered = self.location(ByteSpan::new(start, end.max(supplied.span.end)));
        Trace::derived(Derivation::Merge, gathered, inputs)
    }

    /// Splice the entries of every expansion a field's sources declare
    /// into its collection, rejecting a key that collides with one
    /// already held.
    fn splice_expansions(
        &mut self,
        cx: &mut Cx<'_>,
        (owner, at): (NodeDeclId, usize),
        expands: &[(Sym, Sym)],
        span: ByteSpan,
        entries: &mut Vec<Entry>,
    ) {
        for &(target, member) in expands {
            let Some(spliced) = self.expanded_entries(target, member) else {
                continue;
            };
            for (key, value) in spliced {
                if entries.iter().any(|held| held.key == key) {
                    let field = self.field_label(owner, at);
                    let conceal = self.unquotable(owner, at);
                    let key = if conceal { CONCEALED } else { key.as_str() };
                    self.diagnose(cx, DUPLICATE_KEY, span, &[key, &field]);
                } else {
                    entries.push(Entry::new(key, value));
                }
            }
        }
    }

    /// The rendered entries of one declaration's keyed member, as bound
    /// children of that member's kind would carry them.
    fn expanded_entries(&self, target: Sym, member: Sym) -> Option<Vec<(String, Value)>> {
        let names = &self.def.names;
        let member = names.resolve(member);
        let decl = self
            .def
            .types
            .lookup(target)
            .and_then(|id| self.def.types.get(id))?;
        let expr = |ty: &TypeExpr| Value::String(summary::expr(names, ty));
        match &decl.kind {
            TypeKind::Object(object) if member == "fields" => Some(
                object
                    .fields
                    .iter()
                    .map(|field| {
                        let mut entries = vec![Entry::new("type".to_owned(), expr(&field.ty))];
                        if let Some(description) = &field.description {
                            entries.push(Entry::new(
                                "description".to_owned(),
                                Value::String(description.clone()),
                            ));
                        }
                        if let Some(default) = &field.documented_default {
                            entries
                                .push(Entry::new("documented-default".to_owned(), default.clone()));
                        }
                        if let Some(fallback) = &field.fallback {
                            entries.push(Entry::new("fallback".to_owned(), fallback.to_bound()));
                        }
                        if let Some(sensitivity) = field.sensitivity {
                            entries.push(Entry::new(
                                "sensitivity".to_owned(),
                                Value::String(sensitivity.name().to_owned()),
                            ));
                        }
                        (names.resolve(field.name).to_owned(), Value::Map(entries))
                    })
                    .collect(),
            ),
            TypeKind::Enum(enumeration) if member == "members" => Some(
                enumeration
                    .members
                    .iter()
                    .map(|member| {
                        let entries = member.description.clone().map(|description| {
                            vec![Entry::new(
                                "description".to_owned(),
                                Value::String(description),
                            )]
                        });
                        (member.name.clone(), Value::Map(entries.unwrap_or_default()))
                    })
                    .collect(),
            ),
            TypeKind::Union(union) if member == "variants" => Some(
                union
                    .variants
                    .iter()
                    .map(|variant| {
                        let mut entries = vec![Entry::new("type".to_owned(), expr(&variant.ty))];
                        if let Some(prefix) = &variant.prefix {
                            entries.push(Entry::new(
                                "prefix".to_owned(),
                                Value::String(prefix.clone()),
                            ));
                        }
                        (
                            names.resolve(variant.discriminator).to_owned(),
                            Value::Map(entries),
                        )
                    })
                    .collect(),
            ),
            TypeKind::Codec(codec) if member == "captures" => Some(
                codec
                    .captures
                    .iter()
                    .map(|capture| {
                        (
                            capture.name.clone(),
                            Value::Map(vec![Entry::new("type".to_owned(), expr(&capture.ty))]),
                        )
                    })
                    .collect(),
            ),
            _ => None,
        }
    }

    /// Settle the case of a node whose header is read, and bind what waited
    /// for it. Every property a case selects by is bound from the header.
    fn settle_case(&mut self, cx: &mut Cx<'_>, frame: &mut BindFrame) {
        let info = &self.tables.decls[frame.owner.index()];
        if frame.case.is_some() || !frame.declared() || info.cases.is_empty() {
            return;
        }
        let case = self.frame_case(frame);
        frame.case = Some(case);
        self.resolve_parked(cx, frame, case);
    }

    /// The case a node's header supplies select so far: the explicit
    /// values its fields hold, final wherever a case carries bindings.
    fn frame_case(&self, frame: &BindFrame) -> Option<usize> {
        if let Some(case) = frame.case {
            return case;
        }
        let info = &self.tables.decls[frame.owner.index()];
        for (at, case) in info.cases.iter().enumerate() {
            let held = info
                .fields
                .iter()
                .position(|field| field.name == case.property)
                .and_then(|at| frame.fields.get(at))
                .is_some_and(|supplied| {
                    supplied
                        .as_ref()
                        .is_some_and(|supplied| supplied.value == case.equals)
                });
            if held {
                return Some(at);
            }
        }
        None
    }

    /// Whether a supply waits for its node's case to resolve. A nested
    /// part was admitted by its owner's matched case, so its gated supplies
    /// bind at once.
    fn parks(&self, frame: &BindFrame, bind: Bind) -> bool {
        frame.declared() && bind.case.is_some()
    }

    /// Whether the parent's dispatch admits a gated child bind: a field a
    /// case declares consumes the child only while that case matches. A
    /// nested parent was itself admitted by the matched case.
    fn admits_case(&self, parent: &BindFrame, bind: Bind) -> bool {
        !parent.declared()
            || bind
                .case
                .is_none_or(|case| self.frame_case(parent) == Some(case))
    }

    /// The bind a child of `parent` takes: the one its matched case (or
    /// the common surface) declares, since alternatives may each consume
    /// the same child name.
    fn child_bind(&self, parent: &BindFrame, name: Sym) -> Option<Bind> {
        parent
            .table(self.tables)?
            .children_named(name)
            .find(|bind| self.admits_case(parent, *bind))
    }

    /// The field a failed child leaves rejected on its parent: the
    /// admitted bind's, else the first bind of its name.
    fn rejected_bind(&self, parent: &BindFrame, name: Sym) -> Option<Bind> {
        self.child_bind(parent, name)
            .or_else(|| parent.table(self.tables)?.children_named(name).next())
    }

    /// Resolve the supplies parked against a node's case-gated fields:
    /// those of the matched case bind through the ordinary take path; the
    /// rest name no binding that is in effect, exactly as a supply no
    /// binding admits at all.
    fn resolve_parked(&mut self, cx: &mut Cx<'_>, frame: &mut BindFrame, matched: Option<usize>) {
        let info = &self.tables.decls[frame.owner.index()];
        let cases = &info.cases;
        let parked = std::mem::take(&mut frame.parked);
        // A node of no case is refused as that; what a case would take is
        // no mistake of its own.
        if matched.is_none() && info.otherwise.is_none() {
            return;
        }
        for held in parked {
            let Parked {
                binds, child, span, ..
            } = held;
            // An argument's own bind stands before one that gathers the
            // rest.
            let admitted = |bind: &&Bind| bind.case.is_none() || bind.case == matched;
            if let Some(bind) = binds.iter().find(admitted).copied() {
                self.take(cx, frame, bind, held.value, span);
                continue;
            }
            let spelt = |name: Sym| self.compact_cases(frame, name);
            let spelt: Vec<usize> = child.map(spelt).unwrap_or_default();
            if let Some(name) = child
                && matched.is_some_and(|case| spelt.contains(&case))
            {
                let name = Cow::Owned(self.name(name).to_owned());
                self.compact_child(&mut cx.at(span), frame, name, held.value);
                continue;
            }
            let node = self.name(frame.name);
            let mut gates: Vec<usize> = binds.iter().filter_map(|bind| bind.case).collect();
            gates.extend(spelt);
            gates.sort_unstable();
            gates.dedup();
            let gates: Vec<_> = gates.iter().filter_map(|at| cases.get(*at)).collect();
            let notes = self.selecting(span, CASE_TAKES, frame.owner, gates);
            self.diagnose_labeled(cx, UNBOUND_ENTRY, span, &[&held.what, node], notes);
        }
    }

    /// Evaluate a node's case dispatch, top-down, first match winning:
    /// a property present and scalar-equal selects the type the node
    /// binds as; present but unequal falls through; no match and no
    /// `otherwise` rejects the node as unbound.
    fn select_case(
        &mut self,
        cx: &mut Cx<'_>,
        frame: &BindFrame,
        values: &[Option<Value>],
    ) -> CaseSelection<'d> {
        let tables: &'d Tables = self.tables;
        let info = &tables.decls[frame.owner.index()];
        if info.cases.is_empty() {
            return CaseSelection::None;
        }
        for case in &info.cases {
            let held = info
                .fields
                .iter()
                .position(|field| field.name == case.property)
                .and_then(|at| values.get(at))
                .is_some_and(|value| value.as_ref() == Some(&case.equals));
            if held {
                return CaseSelection::Selected {
                    typed: Some(&case.ty),
                    property: Some(case.property),
                };
            }
        }
        match &info.otherwise {
            Some(ty) => CaseSelection::Selected {
                typed: Some(ty),
                property: None,
            },
            None => {
                let node = self.name(frame.name);
                let mut notes =
                    self.selecting(frame.span, "a case takes", frame.owner, &info.cases);
                notes.extend(self.near_case(frame, values, &info.cases));
                self.diagnose_labeled(cx, UNKNOWN_NODE, frame.span, &[node, NO_CASE], notes);
                CaseSelection::Unmatched
            }
        }
    }

    /// Where a node no case matches holds a text near one its cases take,
    /// with what was probably meant.
    fn near_case(
        &mut self,
        frame: &BindFrame,
        values: &[Option<Value>],
        cases: &[CaseRule],
    ) -> Option<Label> {
        let owner = frame.owner;
        let fields = &self.tables.decls[owner.index()].fields;
        for case in cases {
            let at = fields.iter().position(|field| field.name == case.property);
            let Some(at) = at.filter(|at| !self.is_untold() && !self.unquotable(owner, *at)) else {
                continue;
            };
            let Some(Some(Value::String(given))) = values.get(at) else {
                continue;
            };
            let written = frame.traces.get(at).filter(|trace| !trace.is_empty());
            let span = written.and_then(|trace| written_at(trace, 1).first().copied().flatten());
            let taken = cases.iter().filter(|other| other.property == case.property);
            let taken = taken.filter_map(|other| match &other.equals {
                Value::String(text) => Some(text.as_str()),
                _ => None,
            });
            let label = self.near_miss_label(span.unwrap_or(frame.span), given, taken);
            if label.is_some() {
                return label;
            }
        }
        None
    }

    /// What a node of `owner` must hold for one of `cases` to match: each
    /// case property as a document writes it, with the values a case
    /// takes, in the schema's order, after the words `lead`. The values of
    /// a secret field stay unsaid.
    fn selecting<'c>(
        &mut self,
        span: ByteSpan,
        lead: &str,
        owner: NodeDeclId,
        cases: impl IntoIterator<Item = &'c CaseRule>,
    ) -> Vec<Label> {
        let fields = &self.tables.decls[owner.index()].fields;
        let mut taken: Vec<(Sym, Vec<String>)> = Vec::new();
        for case in cases {
            let at = fields.iter().position(|field| field.name == case.property);
            if at.is_none_or(|at| self.unquotable(owner, at)) {
                continue;
            }
            let Some(value) = case.written() else {
                continue;
            };
            match taken.iter_mut().find(|(held, _)| *held == case.property) {
                Some((_, values)) => values.push(value),
                None => taken.push((case.property, vec![value])),
            }
        }
        let at = self.locator.locate(span).start;
        taken.retain(|(_, values)| values.len() <= LISTED);
        let labels = taken.iter().map(|(property, values)| {
            let field = self.written(owner, *property);
            let field = field.strip_prefix("property ").unwrap_or(&field);
            let text = format!("{lead} {field} {}", values.join(" or "));
            Label::new(Some(self.path.clone()), span, text).with_position(at.line, at.column)
        });
        labels.collect()
    }

    /// The object type a case selected, unless it is the node's own.
    fn chosen(&self, owner: NodeDeclId, typed_as: Option<&'d TypeExpr>) -> Option<Chosen<'d>> {
        let own = self.def.bindings.get(owner).and_then(|decl| decl.ty);
        let ty = typed_as.filter(|ty| own.map(TypeExpr::Named).as_ref() != Some(*ty))?;
        Chosen::of(self.def, ty)
    }

    /// A case-selected type's literal fallbacks supply absent values as
    /// the node's own do: each fills the node's field of that name; one
    /// only the selected type declares returns as a payload extra.
    fn apply_selected_fallbacks(
        &mut self,
        cx: &Cx<'_>,
        frame: &mut BindFrame,
        values: &mut [Option<Value>],
        typed_as: Option<&'d TypeExpr>,
    ) -> Vec<(&'d str, Value)> {
        let Some(chosen) = self.chosen(frame.owner, typed_as) else {
            return Vec::new();
        };
        let site = self.location(frame.span);
        let mut extras = Vec::new();
        for field in &chosen.object.fields {
            let name = chosen.name(field.name);
            let Some(fallback) = self.literal_fallback(cx, frame, &chosen, field) else {
                continue;
            };
            let at = self.tables.decls[frame.owner.index()]
                .fields
                .iter()
                .position(|info| self.name(info.name) == name);
            match at {
                Some(at) if values[at].is_none() => {
                    values[at] = Some(fallback);
                    if let Some(trace) = frame.traces.get_mut(at) {
                        *trace = Trace::derived(Derivation::Default, site, Vec::new());
                    }
                }
                Some(_) => {}
                None => extras.push((name, fallback)),
            }
        }
        extras
    }

    /// A note on a missing field that no binding of its node, or of a case
    /// of it, fills: no document can give it, so the schema is to mend.
    fn unfilled(&mut self, owner: NodeDeclId, field: &str, span: ByteSpan) -> Option<Label> {
        let decl = self.def.bindings.get(owner)?;
        let cased = decl.cases.iter().flat_map(|case| &case.fields);
        let mut bound = decl.fields.iter().chain(cased);
        if bound.any(|held| self.name(held.name) == field) {
            return None;
        }
        let node = self.name(decl.name);
        let message = format!("nothing in the schema fills it: node {node} binds no field {field}");
        let at = self.locator.locate(span).start;
        let label = Label::new(Some(self.path.clone()), span, message);
        Some(label.with_position(at.line, at.column))
    }

    /// The field `name` of a declaration as a message names it: with how a
    /// document writes it, where the one source that supplies it is
    /// spelled otherwise.
    fn written(&self, owner: NodeDeclId, name: Sym) -> String {
        let field = self.name(name);
        let decl = self.def.bindings.get(owner);
        let mut bound = decl.iter().flat_map(|decl| &decl.fields);
        let sources = (bound.find(|held| held.name == name)).map(|held| &*held.sources);
        let (kind, spelled) = match sources {
            Some([Source::Property(spelled)]) => ("property", *spelled),
            Some([Source::Child { name, .. } | Source::Children { name, .. }]) => ("child", *name),
            // The first is where a reader looks; a later one is counted
            // from 0, as `arg=` and an unbound argument are.
            Some([Source::Argument(at)]) if *at > 0 => {
                return format!("{field} (argument {at})");
            }
            _ => return field.to_owned(),
        };
        if spelled == name {
            return format!("{kind} {field}");
        }
        format!("{field} ({kind} {})", self.name(spelled))
    }

    /// A case-selected type's required fields, checked as the node's
    /// own are (`KDLITH-BND004`); the selected type's fallbacks have
    /// already supplied the fields that declare one.
    fn selected_required(
        &mut self,
        cx: &mut Cx<'_>,
        frame: &BindFrame,
        values: Held<'_>,
        typed_as: Option<&'d TypeExpr>,
    ) {
        let Some(chosen) = self.chosen(frame.owner, typed_as) else {
            return;
        };
        for field in chosen.object.fields.iter().filter(|f| !optional(&f.ty)) {
            let name = chosen.name(field.name);
            if self.held(frame, values, name) {
                continue;
            }
            let node = self.name(frame.name);
            let missing = format!("{}.{name}", chosen.shown);
            let note = self.unfilled(frame.owner, name, frame.span);
            let notes = note.into_iter().collect();
            self.diagnose_labeled(cx, MISSING_FIELD, frame.span, &[node, &missing], notes);
        }
    }

    /// A case-selected object type's closed shape: a field holding a value
    /// the selected type does not declare is refused (`KDLITH-BND014`),
    /// however it got one. The case selector is dispatch input, not
    /// payload, so it is always admitted.
    fn selected_off_type(
        &mut self,
        cx: &mut Cx<'_>,
        frame: &BindFrame,
        values: &[Option<Value>],
        typed_as: Option<&'d TypeExpr>,
        selected_on: Option<Sym>,
    ) {
        let Some(chosen) = self.chosen(frame.owner, typed_as) else {
            return;
        };
        let off_type: Vec<(Sym, ByteSpan)> = self.tables.decls[frame.owner.index()]
            .fields
            .iter()
            .zip(values)
            .enumerate()
            .filter(|(_, (info, value))| value.is_some() && Some(info.name) != selected_on)
            .filter(|(_, (info, _))| chosen.field(self.name(info.name)).is_none())
            .map(|(at, (info, _))| (info.name, frame.written_at(at)))
            .collect();
        let node = self.name(frame.name);
        let type_name = &chosen.shown;
        for (field, span) in off_type {
            let field = self.name(field);
            self.diagnose(cx, OFF_TYPE_FIELD, span, &[node, field, type_name]);
        }
    }

    /// Check the values the node read as its own type has them against the
    /// types a case-selected type gives the same fields, where they
    /// differ. The value stands as it was read.
    fn selected_values(
        &mut self,
        cx: &mut Cx<'_>,
        frame: &BindFrame,
        values: &[Option<Value>],
        typed_as: Option<&'d TypeExpr>,
        selected_on: Option<Sym>,
    ) {
        let Some(chosen) = self.chosen(frame.owner, typed_as) else {
            return;
        };
        let tables: &'d Tables = self.tables;
        let infos = &tables.decls[frame.owner.index()].fields;
        for (at, (info, value)) in infos.iter().zip(values).enumerate() {
            let Some(value) = value.as_ref().filter(|_| Some(info.name) != selected_on) else {
                continue;
            };
            let declared = chosen.field(self.name(info.name));
            let differs = |field: &&FieldDef| {
                *value == Value::Null
                    || !std::ptr::eq(chosen.def, self.def)
                    || info.ty.as_ref().map(present) != Some(present(&field.ty))
            };
            let Some(field) = declared.filter(differs) else {
                continue;
            };
            let whole = value;
            let Some((ty, value)) = standing_out(chosen.def, &field.ty, value) else {
                continue;
            };
            let conceal = self.unquotable(frame.owner, at);
            let what = What::Field(frame.owner, at);
            // An element of a list stands where it was written, not where the
            // list begins.
            let span = match whole {
                Value::List(items) => {
                    let of = items.iter().position(|item| *item == *value);
                    frame.element_at(at, (of.unwrap_or(0), items.len()))
                }
                _ => frame.written_at(at),
            };
            self.mismatched_in(cx, (chosen.def, ty), what, &value, span, conceal);
        }
    }

    /// Whether the node holds a value for the field named `name`. `#null`
    /// and an empty collection are values; only a field holding none is
    /// absent.
    fn held(&self, frame: &BindFrame, values: Held<'_>, name: &str) -> bool {
        self.valued(frame, values, name).is_some()
    }

    /// The value the node, or the type a case selects, holds for a field.
    fn valued<'v>(&self, frame: &BindFrame, values: Held<'v>, name: &str) -> Option<&'v Value> {
        let fields = &self.tables.decls[frame.owner.index()].fields;
        let sym = self.def.names.get(name);
        let at = fields.iter().position(|info| Some(info.name) == sym);
        let own = at.and_then(|at| values.own.get(at)?.as_ref());
        own.or_else(|| {
            let extra = values.extras.iter().find(|(held, _)| *held == name);
            extra.map(|(_, value)| value)
        })
    }

    /// Enforce the object constraints of the node's declared and
    /// case-selected types: `requires`, `all-or-none` (`KDLITH-BND011`),
    /// `bound` (`KDLITH-BND012`), and the held counts of `at-most-one`
    /// `exactly-one-field` and `at-least-one-field` (`KDLITH-BND013`).
    fn constraints(
        &mut self,
        cx: &mut Cx<'_>,
        frame: &BindFrame,
        values: Held<'_>,
        typed_as: Option<&'d TypeExpr>,
    ) {
        let own = self.def.bindings.get(frame.owner).and_then(|decl| decl.ty);
        let own = own.and_then(|own| Chosen::of(self.def, &TypeExpr::Named(own)));
        let selected = self.chosen(frame.owner, typed_as);
        for ty in own.iter().chain(&selected) {
            for constraint in &ty.object.constraints {
                if !constraint.applies(|field| self.valued(frame, values, ty.name(field))) {
                    continue;
                }
                let message = constraint.message();
                let when = summary::when(&ty.def.names, constraint, |field| {
                    self.unshown(frame, ty, ty.name(field))
                });
                let (constraint, severity) = constraint.severity();
                let of = RuleOf {
                    ty,
                    severity,
                    message,
                    when: &when,
                };
                if let Constraint::Bound { field, range } = constraint {
                    self.bound(cx, frame, values, of, *field, range);
                    continue;
                }
                if let Constraint::TextLength { field, .. }
                | Constraint::Matches { field, .. }
                | Constraint::Excludes { field, .. } = constraint
                {
                    self.text_rule(cx, frame, values, of, *field, constraint);
                    continue;
                }
                if let Constraint::Length { field, min, max } = constraint {
                    self.length(cx, frame, values, of, *field, (*min, *max));
                    continue;
                }
                if let Constraint::Distinct { field } = constraint {
                    self.distinct(cx, frame, values, of, *field);
                    continue;
                }
                if let Constraint::AtMostOne(fields)
                | Constraint::ExactlyOneField(fields)
                | Constraint::AtLeastOneField(fields) = constraint
                {
                    let kind = match constraint {
                        Constraint::AtMostOne(_) => "at-most-one",
                        Constraint::ExactlyOneField(_) => "exactly-one-field",
                        _ => "at-least-one-field",
                    };
                    self.exclusive(cx, frame, values, of, fields, kind);
                    continue;
                }
                let (spelled, unmet) = match constraint {
                    Constraint::Requires { field, required } => {
                        let spelled =
                            format!("requires {} {}", ty.name(*field), ty.name(*required));
                        let unmet = (self.held(frame, values, ty.name(*field))
                            && !self.held(frame, values, ty.name(*required)))
                        .then(|| (*field, vec![*required]));
                        (spelled, unmet)
                    }
                    Constraint::AllOrNone(fields) => {
                        let names: Vec<&str> = fields.iter().map(|f| ty.name(*f)).collect();
                        let spelled = format!("all-or-none {}", names.join(" "));
                        let (held, absent): (Vec<Sym>, Vec<Sym>) = fields
                            .iter()
                            .partition(|field| self.held(frame, values, ty.name(**field)));
                        let unmet = held
                            .first()
                            .filter(|_| !absent.is_empty())
                            .map(|first| (*first, absent));
                        (spelled, unmet)
                    }
                    _ => continue,
                };
                let Some((trigger, absent)) = unmet else {
                    continue;
                };
                let node = self.name(frame.name);
                let constraint = of.named(&spelled);
                let trigger = ty.name(trigger);
                let told = self.told(frame, values, of, None);
                // The author's message is of the rule, not of each field
                // that is missing.
                let each = if told.is_some() { 1 } else { absent.len() };
                for missing in absent.into_iter().take(each) {
                    let missing = ty.name(missing);
                    let values = [node, constraint.as_str(), trigger, missing];
                    let rule = (CONSTRAINT_VIOLATED, severity, told.clone());
                    self.breach(cx, rule, frame.span, &values);
                }
            }
        }
    }

    /// Where each of the `count` values the node holds in `field` was
    /// written, as far as that is known.
    fn written_of(&self, frame: &BindFrame, field: &str, count: usize) -> Vec<Option<ByteSpan>> {
        let fields = &self.tables.decls[frame.owner.index()].fields;
        let mut fields = fields.iter();
        let trace = fields
            .position(|info| self.name(info.name) == field)
            .and_then(|at| frame.traces.get(at));
        match trace.filter(|trace| !trace.is_empty()) {
            Some(trace) => written_at(trace, count),
            None => vec![None; count],
        }
    }

    /// Report each text a field holds, per element of a list, that a
    /// `text-length`, a `matches` or an `excludes` refuses
    /// (`KDLITH-BND017`).
    fn text_rule(
        &mut self,
        cx: &mut Cx<'_>,
        frame: &BindFrame,
        values: Held<'_>,
        of: RuleOf<'_, 'd>,
        field: Sym,
        constraint: &Constraint,
    ) {
        let RuleOf { ty, severity, .. } = of;
        let held: &[Value] = match self.valued(frame, values, ty.name(field)) {
            Some(Value::List(items)) => items,
            Some(value) => std::slice::from_ref(value),
            None => return,
        };
        // How long a text is, or the part of it that is refused.
        let judged = |text: &str| match constraint {
            Constraint::TextLength { min, max, unit, .. } => {
                let count = unit.count(text);
                let short = min.is_some_and(|min| count < min);
                (short || max.is_some_and(|max| count > max)).then(|| {
                    let found = format!("{count} {}", unit.name());
                    (text.to_owned(), Some(count), found)
                })
            }
            Constraint::Matches { pattern, .. } => (!pattern.covers(text)).then(|| {
                let found = decode::found(&Value::String(text.to_owned()));
                (text.to_owned(), None, found)
            }),
            Constraint::Excludes { pattern, .. } => pattern.found(text).map(|part| {
                let found = decode::found(&Value::String(part.to_owned()));
                (part.to_owned(), None, found)
            }),
            _ => None,
        };
        let refused: Vec<_> = held
            .iter()
            .enumerate()
            .filter_map(|(at, item)| match item {
                Value::String(text) => Some((at, judged(text)?)),
                _ => None,
            })
            .collect();
        if refused.is_empty() {
            return;
        }
        let field_name = ty.name(field);
        let written = self.written_of(frame, field_name, held.len());
        let constraint = of.named(&summary::constraint(&ty.def.names, constraint));
        let node = self.name(frame.name);
        let conceal = self.unshown(frame, ty, field_name);
        for (at, (text, count, found)) in refused {
            let refused = Refused {
                of: field_name,
                text: &text,
                count,
            };
            let told = self.told(frame, values, of, Some(refused));
            let found = if conceal { CONCEALED } else { found.as_str() };
            let span = written.get(at).copied().flatten().unwrap_or(frame.span);
            let values = [node, constraint.as_str(), field_name, found];
            self.breach(cx, (TEXT_REFUSED, severity, told), span, &values);
        }
    }

    /// Report each number a bounded field holds outside its range, per
    /// element of a list. Every value here has passed its
    /// field's type however it bound, so only numbers compare.
    fn bound(
        &mut self,
        cx: &mut Cx<'_>,
        frame: &BindFrame,
        values: Held<'_>,
        of: RuleOf<'_, 'd>,
        field: Sym,
        range: &Range,
    ) {
        let RuleOf { ty, severity, .. } = of;
        let held: &[Value] = match self.valued(frame, values, ty.name(field)) {
            Some(Value::List(items)) => items,
            Some(value) => std::slice::from_ref(value),
            None => &[],
        };
        let written = self.written_of(frame, ty.name(field), held.len());
        let outside: Vec<(String, ByteSpan)> = held
            .iter()
            .zip(written)
            .filter_map(|(item, span)| match item {
                Value::Number(text) if !range.holds(text) => {
                    Some((text.clone(), span.unwrap_or(frame.span)))
                }
                _ => None,
            })
            .collect();
        if outside.is_empty() {
            return;
        }
        let field_name = ty.name(field);
        let constraint = of.named(&format!("bound {field_name} {}", range.spelled(" ")));
        let node = self.name(frame.name);
        let conceal = self.unshown(frame, ty, field_name);
        for (text, span) in outside {
            let found = if conceal { CONCEALED } else { text.as_str() };
            let refused = Refused {
                of: field_name,
                text: &text,
                count: None,
            };
            let told = self.told(frame, values, of, Some(refused));
            let values = [node, constraint.as_str(), field_name, found];
            self.breach(cx, (OUT_OF_BOUND, severity, told), span, &values);
        }
    }

    /// Report a list field whose element count lies outside the inclusive
    /// range of a `length` (`KDLITH-BND012`). A field holding no list, as
    /// an absent or `#null` one, is not checked.
    fn length(
        &mut self,
        cx: &mut Cx<'_>,
        frame: &BindFrame,
        values: Held<'_>,
        of: RuleOf<'_, 'd>,
        field: Sym,
        (min, max): (Option<u64>, Option<u64>),
    ) {
        let RuleOf { ty, severity, .. } = of;
        let Some(Value::List(items)) = self.valued(frame, values, ty.name(field)) else {
            return;
        };
        let count = items.len() as u64;
        let below = min.is_some_and(|min| count < min);
        let above = max.is_some_and(|max| count > max);
        if !below && !above {
            return;
        }
        let field_name = ty.name(field);
        // The first value too many; one too few stands nowhere.
        let first = max.and_then(|max| usize::try_from(max).ok());
        let first = first.filter(|_| above).and_then(|at| {
            let written = self.written_of(frame, field_name, items.len());
            written.get(at).copied().flatten()
        });
        let span = first.unwrap_or(frame.span);
        let constraint = of.named(&format!("length {field_name} {}", summary::ends(min, max)));
        let node = self.name(frame.name);
        let found = format!("{count} elements");
        let told = self.told(frame, values, of, None);
        let values = [node, constraint.as_str(), field_name, found.as_str()];
        self.breach(cx, (OUT_OF_BOUND, severity, told), span, &values);
    }

    /// Report each value a list field holds more than once, where it is
    /// held a second time (`KDLITH-BND018`).
    fn distinct(
        &mut self,
        cx: &mut Cx<'_>,
        frame: &BindFrame,
        values: Held<'_>,
        of: RuleOf<'_, 'd>,
        field: Sym,
    ) {
        let RuleOf { ty, severity, .. } = of;
        let field_name = ty.name(field);
        let Some(Value::List(items)) = self.valued(frame, values, field_name) else {
            return;
        };
        let repeated = distinct::repeated(items);
        if repeated.is_empty() {
            return;
        }
        let written = self.written_of(frame, field_name, items.len());
        let constraint = of.named(&format!("distinct {field_name}"));
        let node = self.name(frame.name);
        let conceal = self.unshown(frame, ty, field_name);
        for (first, second) in repeated {
            let item = &items[second];
            let text = message::shown(item).unwrap_or_default();
            let refused = Refused {
                of: field_name,
                text: &text,
                count: None,
            };
            let told = self.told(frame, values, of, Some(refused));
            let found = match conceal {
                true => CONCEALED.to_owned(),
                false => decode::found(item),
            };
            let place = |at: usize| written.get(at).copied().flatten();
            let span = place(second).unwrap_or(frame.span);
            let first = place(first).filter(|first| *first != span);
            let notes =
                first.map(|first| self.rule_label(first, Some("first held here".to_owned())));
            let values = [node, constraint.as_str(), field_name, found.as_str()];
            let rule = (REPEATED, severity, told);
            self.report(cx, rule, span, &values, notes.unwrap_or_default());
        }
    }

    /// Report an exclusivity list whose held fields number more than one
    /// (`at-most-one`, `exactly-one-field`), or none (`exactly-one-field`,
    /// `at-least-one-field`). Presence is a held value, so a default, a
    /// context value, and `#null` all count.
    fn exclusive(
        &mut self,
        cx: &mut Cx<'_>,
        frame: &BindFrame,
        values: Held<'_>,
        of: RuleOf<'_, 'd>,
        fields: &[Sym],
        kind: &str,
    ) {
        let RuleOf { ty, severity, .. } = of;
        let held: Vec<&str> = fields
            .iter()
            .filter(|field| self.held(frame, values, ty.name(**field)))
            .map(|field| ty.name(*field))
            .collect();
        let satisfied = match kind {
            "at-most-one" => held.len() <= 1,
            "at-least-one-field" => !held.is_empty(),
            _ => held.len() == 1,
        };
        if satisfied {
            return;
        }
        let names: Vec<&str> = fields.iter().map(|f| ty.name(*f)).collect();
        let constraint = of.named(&format!("{kind} {}", names.join(" ")));
        let found = if held.is_empty() {
            "none".to_owned()
        } else {
            held.join(" ")
        };
        let told = self.told(frame, values, of, None);
        let values = [self.name(frame.name), constraint.as_str(), found.as_str()];
        let rule = (EXCLUSIVITY_VIOLATED, severity, told);
        self.breach(cx, rule, frame.span, &values);
    }

    /// Validate a node's dependent payload against its `against` target's
    /// member type, never promoting a scalar to a list. A payload whose
    /// codec or target type this reading lacks stays a pending binding;
    /// an absent target field binds nothing.
    fn dependent_payload(
        &mut self,
        cx: &mut Cx<'_>,
        frame: &mut BindFrame,
        values: &[Option<Value>],
    ) -> Option<PendingBinding> {
        let dep = self.tables.decls[frame.owner.index()].dependent.clone()?;
        let infos = &self.tables.decls[frame.owner.index()];
        let at = infos
            .fields
            .iter()
            .position(|field| field.name == dep.target)?;
        let Some(Some(Value::Reference(reference))) = values.get(at) else {
            return None;
        };
        let target = declared_target(&infos.fields[at]);
        let Some(target) = target.or_else(|| self.def.names.get(&reference.domain)) else {
            return Some(self.pending(cx, frame, &dep, reference, &[]));
        };
        let Some(TypeKind::Object(object)) = self
            .def
            .types
            .lookup(target)
            .and_then(|id| self.def.types.get(id))
            .map(|decl| &decl.kind)
        else {
            return None;
        };
        let field = object
            .fields
            .iter()
            .find(|field| field.name == dep.member)?;
        let expected = field.ty.clone();
        // The reference may as well name a declaration of another target,
        // whose member says for itself what is secret.
        let also = infos.fields[at].reference.iter();
        let also = also.flat_map(|decl| &decl.also_targets);
        let named = also.filter_map(|name| {
            let object = crate::withhold::object_of(self.def, &TypeExpr::Named(*name))?;
            Some(object.1)
        });
        let targets: Vec<&ObjectType> = std::iter::once(object).chain(named).collect();
        let conceals = self.concealing();
        let conceal = targets.iter().any(|object| {
            let mut fields = object.fields.iter();
            let member = fields.find(|field| field.name == dep.member);
            member.is_some_and(|field| field.sensitivity.is_some_and(&conceals))
        });
        if dep.codec != BindingCodec::ArgumentTail {
            return Some(self.pending(cx, frame, &dep, reference, &targets));
        }
        let node = self.name(frame.name);
        let payload = std::mem::take(&mut frame.payload);
        let what = format!("the payload of {node}");
        match &expected {
            TypeExpr::List(inner) => {
                for (value, span) in payload {
                    self.check_payload(cx, (self.def, inner), &what, value, span, conceal);
                }
            }
            _ => match payload.len() {
                0 => {}
                1 => {
                    let (value, span) = payload.into_iter().next().expect("one payload value");
                    self.check_payload(cx, (self.def, &expected), &what, value, span, conceal);
                }
                count => {
                    let expected = summary::expr(&self.def.names, &expected);
                    self.diagnose(
                        cx,
                        crate::diag::CARDINALITY,
                        frame.span,
                        &[
                            &what,
                            &count.to_string(),
                            &format!("at most 1 for {expected}"),
                        ],
                    );
                }
            },
        }
        None
    }

    /// The node's payload kept raw against its bound reference: the one
    /// value it holds, or a list of every value, with the node and its
    /// origin as the source locator.
    fn pending(
        &mut self,
        cx: &Cx<'_>,
        frame: &mut BindFrame,
        dep: &DependentBinding,
        against: &Reference,
        targets: &[&ObjectType],
    ) -> PendingBinding {
        let policy = self.pending_policy(dep, targets);
        let mut payload: Vec<Value> = std::mem::take(&mut frame.payload)
            .into_iter()
            .map(|(value, _)| value)
            .collect();
        let raw = match payload.len() {
            1 => payload.remove(0),
            _ => Value::List(payload),
        };
        let node = cx.node();
        let field = self.name(dep.target);
        let against_at = against.site.span.start.offset;
        if self.masked {
            self.untold.place(node.source, against_at, 0);
        }
        let pending = PendingBinding::new(node, field, against.clone(), raw, OriginId(node.index))
            .with_dependent(
                self.name(frame.name),
                self.name(dep.member),
                dep.codec.name(),
            )
            .with_choices(dep.choices.map(|choices| self.name(choices)));
        match policy {
            None => pending,
            Some(policy) => withheld_whole(pending, policy),
        }
    }

    /// The types of the declarations a payload's reference may name, as its
    /// field declares them; none where only the written reference says.
    fn payload_targets(&self, info: &DeclInfo, dep: &DependentBinding) -> Vec<&'d ObjectType> {
        let mut fields = info.fields.iter();
        let Some(field) = fields.find(|field| field.name == dep.target) else {
            return Vec::new();
        };
        let also = field.reference.iter().flat_map(|decl| &decl.also_targets);
        let target = declared_target(field);
        let named = target.into_iter().chain(also.copied());
        let object = |name| crate::withhold::object_of(self.def, &TypeExpr::Named(name));
        named.filter_map(object).map(|held| held.1).collect()
    }

    /// How much of a pending payload may be shown: the payload is of the
    /// type a member of one of `targets` has or names, which the link stage
    /// reads, so what any such type may withhold withholds the payload
    /// whole; `None` where none may.
    fn pending_policy(
        &self,
        dep: &DependentBinding,
        targets: &[&ObjectType],
    ) -> Option<OutputPolicy> {
        if !self.tables.sensitive && !self.hidden {
            return None;
        }
        let whole = self.output_policy.unwrap_or(OutputPolicy::Redact);
        if self.hidden {
            return Some(whole);
        }
        let conceals = self.concealing();
        let mut members = targets.iter().flat_map(|object| &object.fields);
        let withheld = match dep.codec {
            // A choice is one of those another member lists.
            BindingCodec::FromKind if !targets.is_empty() => {
                let set = dep.choices.map_or(CHOICES, |set| self.name(set));
                members.any(|field| {
                    self.name(field.name) == set && field.sensitivity.is_some_and(&conceals)
                })
            }
            // The type is one the declaration names, so any there is.
            _ if dep.codec == BindingCodec::FromTypeName || targets.is_empty() => {
                crate::withhold::any_holds(self.def, &conceals)
            }
            _ => members.any(|field| {
                field.name == dep.member
                    && (field.sensitivity.is_some_and(&conceals)
                        || crate::withhold::holds(self.def, &field.ty, &conceals))
            }),
        };
        withheld.then_some(whole)
    }

    /// Whether a type one of the node's cases selects, as the subject of a
    /// path, may hold what the policy withholds.
    fn subjects_withhold(&self, owner: NodeDeclId) -> bool {
        if self.hidden {
            return true;
        }
        let info = &self.tables.decls[owner.index()];
        let subjects = info.cases.iter().map(|case| &case.ty);
        let mut subjects = subjects.chain(&info.otherwise);
        self.tables.sensitive
            && subjects.any(|ty| crate::withhold::holds(self.def, ty, &self.concealing()))
    }

    /// The item of a path-typed payload no field's type was found for: the
    /// payload is shown as written unless a subject has a sensitive field,
    /// which it may be for.
    fn untyped_path_item(
        &mut self,
        cx: &Cx<'_>,
        frame: &BindFrame,
        field: Sym,
        raw: Value,
        path: &str,
    ) -> PendingBinding {
        let item = self.path_item(cx, frame, field, raw, None, path);
        if !self.subjects_withhold(frame.owner) {
            return item;
        }
        let policy = self.output_policy.unwrap_or(OutputPolicy::Redact);
        withheld_whole(item, policy)
    }

    /// Bind a value-from-path node's payload: the case-selected subject
    /// type, the path resolved against its object, and the payload
    /// checked in the resolved field's type (63_path_typed_payloads.md).
    fn path_value_payload(
        &mut self,
        cx: &mut Cx<'_>,
        frame: &mut BindFrame,
        values: &[Option<Value>],
        typed_as: Option<&'d TypeExpr>,
    ) -> Option<PendingBinding> {
        let binding = self.tables.decls[frame.owner.index()].path_value.clone()?;
        let infos = &self.tables.decls[frame.owner.index()];
        let at = infos
            .fields
            .iter()
            .position(|info| info.name == binding.field)?;
        let held = values
            .get(at)
            .and_then(Option::as_ref)
            .and_then(|value| match value {
                Value::String(path) => Some(path.clone()),
                _ => None,
            });
        let structured = std::mem::take(&mut frame.structured);
        let payload = std::mem::take(&mut frame.payload);
        if structured.is_empty() && payload.is_empty() {
            return None;
        }
        let raw = Self::raw_path_payload(&structured, &payload);
        let first = payload.first().map(|(_, span)| span.start);
        let Some(path) = held else {
            // No path to resolve: the payload is preserved raw.
            return Some(self.untyped_path_item(cx, frame, binding.field, raw, ""));
        };
        let subject = typed_as.filter(|ty| Chosen::of(self.def, ty).is_some());
        let Some(subject) = subject else {
            // No subject type: the payload is preserved raw, pending.
            return Some(self.untyped_path_item(cx, frame, binding.field, raw, &path));
        };
        let named = self.resolve_path_value(subject, &path);
        let PathField {
            def,
            ty: expected,
            withheld,
            conceal,
        } = match named {
            Ok(expected) => expected,
            Err(what) => {
                // What stands before the payload is no part of it.
                let told = match first {
                    Some(first) if frame.by_payload && frame.written_at(at).start < first => {
                        !self.withholds(frame.owner, at)
                    }
                    _ => !self.unquotable(frame.owner, at),
                };
                let what = if !told {
                    format!("its path is {CONCEALED} that names no field of the type")
                } else {
                    what
                };
                self.diagnose(
                    cx,
                    UNRESOLVED_PATH_VALUE,
                    frame.span,
                    &[self.name(frame.name), &what],
                );
                return None;
            }
        };
        let decoded = self.path_payload_value(
            cx,
            frame,
            (def, &expected, conceal),
            structured,
            payload,
            &path,
        )?;
        let written = match (list_of(&expected), &decoded) {
            (Some(inner), decoded) if !matches!(decoded, Value::List(_)) => inner,
            _ => &expected,
        };
        let public = self.without_secrets(&decoded, conceal, std::iter::once((def, written)));
        // The payload is the value of the field its path names: that
        // field's policy, and those of the fields within, decide it.
        let decoded = match withheld {
            Some(policy) => policy.apply(decoded)?,
            None if self.tables.sensitive => {
                let policy = |held| self.policy_for(held);
                withhold(def, written, decoded, &policy)
            }
            None => decoded,
        };
        let item = self.path_item(cx, frame, binding.field, decoded, Some(subject), &path);
        Some(match public {
            Some(public) => item.with_public(public),
            None => item,
        })
    }

    /// A path-typed payload as the item preserves it: the structured map
    /// when its payload children supplied one, else the one argument
    /// value or the list of every one.
    fn raw_path_payload(
        structured: &[(String, Value, ByteSpan)],
        payload: &[(Value, ByteSpan)],
    ) -> Value {
        if !structured.is_empty() {
            return Value::Map(
                structured
                    .iter()
                    .map(|(name, value, _)| Entry::new(name.clone(), value.clone()))
                    .collect(),
            );
        }
        let values: Vec<Value> = payload.iter().map(|(value, _)| value.clone()).collect();
        match values.len() {
            1 => values.into_iter().next().expect("one payload value"),
            _ => Value::List(values),
        }
    }

    /// The typed-binding item a path-typed payload leaves at its node's
    /// stream position: against a reference naming the subject type and
    /// the path, kept raw for a payload that resolved nothing.
    fn path_item(
        &mut self,
        cx: &Cx<'_>,
        frame: &BindFrame,
        field: Sym,
        raw: Value,
        subject: Option<&TypeExpr>,
        path: &str,
    ) -> PendingBinding {
        let node = cx.node();
        let site = self.location(frame.span);
        let domain = subject
            .map(|ty| ty.render(&self.def.names))
            .unwrap_or_default();
        let against = Reference::new(
            domain,
            QualifiedName(path.split('.').map(str::to_owned).collect()),
            path.to_owned(),
            site,
        );
        PendingBinding::new(
            node,
            self.name(field).to_owned(),
            against,
            raw,
            OriginId(node.index),
        )
        .with_dependent(self.name(frame.name), path, "value-from-path")
    }

    /// Resolve a dotted path against a subject type's object fields:
    /// each segment names a field, an intermediate segment's field must
    /// name an object type, and the final field's declared type is the
    /// payload's expected type, with the policy withholding it where a
    /// field on the path is sensitive.
    fn resolve_path_value(&self, subject: &TypeExpr, path: &str) -> Result<PathField<'d>, String> {
        let segments: Vec<&str> = path.split('.').collect();
        if segments.iter().any(|segment| segment.is_empty()) {
            return Err(format!("its path {path:?} spells an empty segment"));
        }
        let mut def = self.def;
        let mut ty = subject.clone();
        let mut withheld = None;
        let mut conceal = false;
        for (at, segment) in segments.iter().enumerate() {
            let last = at + 1 == segments.len();
            if !matches!(ty, TypeExpr::Named(_) | TypeExpr::Foreign(..)) {
                return Err(format!(
                    "its path {path:?} reaches field {segment}, whose type is not an object"
                ));
            }
            let spelled = ty.render(&def.names);
            let Some((used, object)) = crate::withhold::object_of(def, &ty) else {
                return Err(format!(
                    "its path {path:?} names {spelled}, which is not an object type"
                ));
            };
            def = used;
            let Some(field) = def
                .names
                .get(segment)
                .and_then(|sym| object.fields.iter().find(|field| field.name == sym))
            else {
                return Err(format!(
                    "its path {path:?} names no field {segment} of {spelled}"
                ));
            };
            let policy = field.sensitivity.map(|held| self.policy_for(held));
            withheld = withheld.or(policy.filter(|policy| *policy != OutputPolicy::Emit));
            conceal |= field.sensitivity.is_some_and(self.concealing());
            ty = field.ty.clone();
            while let TypeExpr::Optional(inner) = &ty {
                ty = (**inner).clone();
            }
            if !last && !matches!(ty, TypeExpr::Named(_) | TypeExpr::Foreign(..)) {
                return Err(format!(
                    "its path {path:?} reaches field {segment}, whose type is not an object"
                ));
            }
        }
        Ok(PathField {
            def,
            ty,
            withheld,
            conceal,
        })
    }

    /// Check a resolved path's payload: the structured form composes the
    /// payload children's properties as the object's fields; the
    /// argument form binds as a static binding, never promoting a scalar.
    fn path_payload_value(
        &mut self,
        cx: &mut Cx<'_>,
        frame: &BindFrame,
        (def, expected, conceal): (&'d Definition, &TypeExpr, bool),
        structured: Vec<(String, Value, ByteSpan)>,
        payload: Vec<(Value, ByteSpan)>,
        path: &str,
    ) -> Option<Value> {
        let node = self.name(frame.name);
        let what = format!("the payload of {node}");
        if structured.is_empty() {
            return match expected {
                TypeExpr::List(inner) => {
                    // One value stays one: a scalar is no list.
                    let one = payload.len() == 1;
                    let mut held: Vec<Value> = Vec::with_capacity(payload.len());
                    for (value, span) in payload {
                        // What fails its type stays as written, unless
                        // no diagnostic may quote it either.
                        let quotable = !conceal
                            && !(self.tables.sensitive
                                && crate::withhold::holds(def, inner, &self.concealing()));
                        let written = quotable.then(|| value.clone());
                        let checked =
                            self.check_payload(cx, (def, inner), &what, value, span, conceal);
                        held.extend(checked.or(written));
                    }
                    Some(match held.pop() {
                        Some(only) if one => only,
                        last => {
                            held.extend(last);
                            Value::List(held)
                        }
                    })
                }
                _ => match payload.len() {
                    0 => Some(Value::Null),
                    1 => {
                        let (value, span) = payload.into_iter().next().expect("one payload value");
                        self.check_payload(cx, (def, expected), &what, value, span, conceal)
                    }
                    count => {
                        let spelled = summary::expr(&def.names, expected);
                        self.diagnose(
                            cx,
                            crate::diag::CARDINALITY,
                            frame.span,
                            &[
                                &what,
                                &count.to_string(),
                                &format!("at most 1 for {spelled}"),
                            ],
                        );
                        None
                    }
                },
            };
        }
        // The structured form: compose the payload children's properties
        // as the resolved object's fields.
        let mut bare = expected;
        while let TypeExpr::Optional(inner) = bare {
            bare = inner;
        }
        let Some((used, object)) = crate::withhold::object_of(def, bare) else {
            let raw = Self::raw_path_payload(&structured, &[]);
            return self.check_payload(cx, (def, expected), &what, raw, frame.span, conceal);
        };
        // Any argument tail beside the structured payload is checked
        // against the resolved object type, where it cannot fit.
        for (value, span) in payload {
            self.check_payload(cx, (def, expected), &what, value, span, conceal);
        }
        let mut entries: Vec<Entry> = Vec::new();
        // Every name the payload supplied, whatever became of its value:
        // a supplied value the type rejected is not also missing.
        let mut supplied: Vec<String> = Vec::new();
        for (name, value, span) in structured {
            let field = used
                .names
                .get(&name)
                .and_then(|sym| object.fields.iter().find(|field| field.name == sym));
            let Some(field) = field else {
                let reason = if self.is_untold() || conceal {
                    format!("its payload names field {UNNAMED}, which its path does not declare")
                } else {
                    format!("its payload names field {name}, which path {path:?} does not declare")
                };
                self.diagnose(cx, UNRESOLVED_PATH_VALUE, frame.span, &[node, &reason]);
                continue;
            };
            if supplied.contains(&name) {
                self.diagnose(
                    cx,
                    DUPLICATE_KEY,
                    frame.span,
                    &[&name, "path-value payload"],
                );
                continue;
            }
            supplied.push(name.clone());
            let conceal = conceal || field.sensitivity.is_some_and(self.concealing());
            let decoded = self.check_payload(cx, (used, &field.ty), &what, value, span, conceal);
            if let Some(decoded) = decoded {
                entries.push(Entry::new(name, decoded));
            }
        }
        // A required field the payload omits is missing.
        for field in object.fields.iter().filter(|f| !optional(&f.ty)) {
            if !supplied
                .iter()
                .any(|name| name == used.names.resolve(field.name))
            {
                let name = used.names.resolve(field.name);
                let missing = if self.is_untold() {
                    name.to_owned()
                } else {
                    format!("{name}.{path}")
                };
                self.diagnose(cx, MISSING_FIELD, frame.span, &[node, &missing]);
            }
        }
        Some(Value::Map(entries))
    }

    /// Resolve effect steps into runtime effects, in declared order:
    /// declarative steps read the fields they name, and a handler step
    /// runs its installed implementation with its results spliced in at
    /// the handler's position.
    fn effects(
        &mut self,
        cx: &mut Cx<'_>,
        frame: &BindFrame,
        group: &EffectSteps,
        target: ContextTarget,
        view: FieldView<'_>,
    ) -> Vec<ContextEffect> {
        let mut out = Vec::new();
        for step in &group.steps {
            match step {
                EffectStep::Set { slot, from, layer } => {
                    let site = self.location(frame.span);
                    let (value, trace) = match from {
                        // The schema's own constant, set at this node.
                        SetFrom::Value(value) => (
                            Some(value.clone()),
                            Trace::derived(Derivation::Context, site, Vec::new()),
                        ),
                        SetFrom::Field(field) => (
                            self.field_value(cx, frame, view, *field),
                            self.field_trace(frame, view, *field)
                                .unwrap_or_else(|| Trace::literal(site)),
                        ),
                    };
                    // A set from an absent optional field leaves the slot
                    // as it was rather than inventing a removal.
                    if let Some(value) = value {
                        out.push(ContextEffect::Set {
                            slot: *slot,
                            value: SlotValue::new(value, OriginId(cx.node().index))
                                .with_untold(self.masked)
                                .with_trace(trace)
                                .with_layer(layer.map(|layer| self.name(layer).to_owned())),
                        });
                    }
                }
                EffectStep::Remove { slot } => out.push(ContextEffect::Remove { slot: *slot }),
                // The slots to remove are data: each string the field
                // holds names one, resolved against the declared slots
                // here rather than at compile time. A non-string value
                // names no slot; a string naming none fails closed.
                EffectStep::RemoveArgs { field } => {
                    let value = self.field_value(cx, frame, view, *field);
                    let names = match value.as_ref() {
                        Some(Value::String(name)) => vec![name.to_owned()],
                        Some(Value::List(items)) => items
                            .iter()
                            .filter_map(|item| match item {
                                Value::String(name) => Some(name.to_owned()),
                                _ => None,
                            })
                            .collect(),
                        _ => Vec::new(),
                    };
                    for name in names {
                        match self
                            .def
                            .names
                            .get(&name)
                            .and_then(|sym| self.def.plan.context.slot(sym))
                        {
                            Some(slot) => out.push(ContextEffect::Remove { slot }),
                            None => {
                                let told = if self.is_untold() { CONCEALED } else { &name };
                                let values = [REMOVE_ARGS, "removes context slot", told];
                                self.diagnose(cx, HANDLER_UNDECLARED, frame.span, &values);
                            }
                        }
                    }
                }
                EffectStep::Clear { namespace } => out.push(ContextEffect::Clear {
                    namespace: *namespace,
                }),
                EffectStep::Handler { name } => {
                    self.run_handler(cx, frame, name, target, view, &mut out)
                }
            }
        }
        out
    }

    /// How one field of the node an effect runs for came to be, when
    /// its timing knows: a bound field's resolved trace.
    fn field_trace(&self, frame: &BindFrame, view: FieldView<'_>, field: Sym) -> Option<Trace> {
        match view {
            FieldView::Header => None,
            FieldView::Bound(_) => {
                let infos = &self.tables.decls[frame.owner.index()].fields;
                let at = infos.iter().position(|info| info.name == field)?;
                frame
                    .traces
                    .get(at)
                    .filter(|trace| !trace.is_empty())
                    .cloned()
            }
        }
    }

    /// One field of the node an effect runs for, as its timing knows it.
    fn field_value(
        &self,
        cx: &Cx<'_>,
        frame: &BindFrame,
        view: FieldView<'_>,
        field: Sym,
    ) -> Option<Value> {
        match view {
            FieldView::Header => self.header_value(cx, frame, field),
            FieldView::Bound(values) => {
                let infos = &self.tables.decls[frame.owner.index()].fields;
                let at = infos.iter().position(|info| info.name == field)?;
                values.get(at).cloned().flatten()
            }
        }
    }

    /// Execute one handler step through its installed implementation,
    /// splicing its effects into the running list. A missing handler
    /// or an undeclared slot fails at the site, never silently.
    fn run_handler(
        &mut self,
        cx: &mut Cx<'_>,
        frame: &BindFrame,
        name: &str,
        target: ContextTarget,
        view: FieldView<'_>,
        out: &mut Vec<ContextEffect>,
    ) {
        let Some(handler) = self.handlers.get(name) else {
            self.diagnose(cx, NOT_INSTALLED, frame.span, &["handler", name]);
            return;
        };
        let produced = {
            let mut fields = BTreeMap::new();
            for info in &self.tables.decls[frame.owner.index()].fields {
                if let Some(value) = self.field_value(cx, frame, view, info.name) {
                    fields.insert(self.name(info.name).to_owned(), value);
                }
            }
            let mut context = BTreeMap::new();
            for (slot, info) in cx.context().layout().slots().zip(self.tables.slots.iter()) {
                if let Some(held) = cx.context().get(slot) {
                    context.insert(self.name(info.name).to_owned(), held.value.clone());
                }
            }
            let call = HandlerCall {
                handler: name,
                node: self.name(frame.name),
                target,
                fields: &fields,
                context: &context,
            };
            handler(&call)
        };
        let origin = OriginId(cx.node().index);
        let provider = Trace::provided(format!("handler {name}"));
        for effect in produced {
            let resolved = match effect {
                HandlerEffect::Set { slot, value } => self
                    .def
                    .names
                    .get(&slot)
                    .and_then(|sym| self.def.plan.context.slot(sym))
                    .map(|slot| ContextEffect::Set {
                        slot,
                        value: SlotValue::new(value, origin)
                            .with_untold(self.masked)
                            .with_trace(provider.clone()),
                    })
                    .ok_or(("sets context slot", slot)),
                HandlerEffect::Remove { slot } => self
                    .def
                    .names
                    .get(&slot)
                    .and_then(|sym| self.def.plan.context.slot(sym))
                    .map(|slot| ContextEffect::Remove { slot })
                    .ok_or(("removes context slot", slot)),
                HandlerEffect::Clear { namespace } => self
                    .def
                    .names
                    .get(&namespace)
                    .and_then(|sym| self.def.plan.context.namespace(sym))
                    .map(|namespace| ContextEffect::Clear { namespace })
                    .ok_or(("clears context namespace", namespace)),
            };
            match resolved {
                Ok(effect) => out.push(effect),
                Err((effect, target)) => {
                    let told = if self.is_untold() { CONCEALED } else { &target };
                    let values = [name, effect, told];
                    self.diagnose(cx, HANDLER_UNDECLARED, frame.span, &values);
                }
            }
        }
    }

    /// Keep the sets that decode as their slot's type and pass its
    /// duplicate policy, reporting the others. Each set meets the held
    /// value as the effects before it in the list leave it.
    fn typed(
        &mut self,
        cx: &mut Cx<'_>,
        effects: Vec<ContextEffect>,
        replace: bool,
        span: ByteSpan,
    ) -> Vec<ContextEffect> {
        let mut kept = Vec::with_capacity(effects.len());
        // The slots the effects kept so far have written, as they leave
        // them: `None` is unset by a remove or a clear.
        let mut written: BTreeMap<SlotId, Option<SlotValue>> = BTreeMap::new();
        for effect in effects {
            let (slot, value) = match effect {
                ContextEffect::Set { slot, value } => (slot, value),
                ContextEffect::Remove { slot } => {
                    written.insert(slot, None);
                    kept.push(ContextEffect::Remove { slot });
                    continue;
                }
                ContextEffect::Clear { namespace } => {
                    for &member in cx.context().layout().members(namespace) {
                        written.insert(member, None);
                    }
                    kept.push(ContextEffect::Clear { namespace });
                    continue;
                }
                other => {
                    kept.push(other);
                    continue;
                }
            };
            let Some(info) = self.tables.slots.get(slot.index()).cloned() else {
                written.insert(slot, Some(value.clone()));
                kept.push(ContextEffect::Set { slot, value });
                continue;
            };
            let what = format!("context {}", self.name(info.name));
            let how = CheckAs {
                conceal: info.sensitivities.iter().copied().any(self.concealing()),
                ..CheckAs::PLAIN
            };
            let value_of = value.value.clone();
            let ty = Some(&info.ty);
            let decoded = if self.made(cx, &info.ty, &value_of, span, how) {
                value_of
            } else {
                let what = What::Named(&what);
                let Some(decoded) = self.check_as(cx, ty, what, value_of, span, how) else {
                    continue;
                };
                decoded
            };
            let held = match written.get(&slot) {
                Some(held) => held.clone(),
                None => cx.context().get(slot).cloned(),
            };
            let incoming = SlotValue::new(decoded, value.origin)
                .with_untold(value.is_untold())
                .with_trace(value.trace)
                .with_layer(value.layer);
            let Some(placed) = self.combine(cx, &info, held.as_ref(), incoming, replace, span)
            else {
                continue;
            };
            written.insert(slot, Some(placed.clone()));
            kept.push(ContextEffect::Set {
                slot,
                value: placed,
            });
        }
        kept
    }

    /// Place a set under the slot's accumulation or duplicate policy.
    /// `Some` is the slot's new value; `None` leaves it unchanged (rejected
    /// and reported, or outranked by a held layer). Under `replace`, a
    /// duplicate set places its value.
    fn combine(
        &mut self,
        cx: &mut Cx<'_>,
        info: &SlotInfo,
        held: Option<&SlotValue>,
        incoming: SlotValue,
        replace: bool,
        span: ByteSpan,
    ) -> Option<SlotValue> {
        let Some(held) = held else {
            return self.first_value(cx, info, incoming, span);
        };
        match info.accumulate {
            Some(op) => {
                let untold = held.is_untold() || incoming.is_untold();
                let combined = self.accumulate(cx, info, op, &held.value, incoming.value, span)?;
                let site = self.location(span);
                let trace = Trace::derived(
                    Derivation::Merge,
                    site,
                    vec![held.trace.clone(), incoming.trace],
                );
                let combined = SlotValue::new(combined, incoming.origin);
                Some(combined.with_untold(untold).with_trace(trace))
            }
            None => match info.duplicates {
                SlotDuplicates::Reject => {
                    if replace {
                        return Some(incoming);
                    }
                    self.duplicate_set(cx, info, held, &incoming, span);
                    None
                }
                // An equal repeat is a no-op success: the slot keeps its
                // held value, so the effective context is unchanged. A
                // different one is rejected exactly as `reject` rejects.
                SlotDuplicates::RejectDifferent => {
                    if held.value == incoming.value {
                        Some(held.clone())
                    } else if replace {
                        Some(incoming)
                    } else {
                        self.duplicate_set(cx, info, held, &incoming, span);
                        None
                    }
                }
                SlotDuplicates::LastWins => Some(incoming),
                SlotDuplicates::Layered => self.layered(cx, info, held, incoming, replace, span),
            },
        }
    }

    /// A set reaching an unset slot: the value it carries. A layered
    /// slot first checks the set's layer, as every layered set does.
    fn first_value(
        &mut self,
        cx: &mut Cx<'_>,
        info: &SlotInfo,
        incoming: SlotValue,
        span: ByteSpan,
    ) -> Option<SlotValue> {
        if info.duplicates == SlotDuplicates::Layered
            && !self.layer_declared(cx, info, &incoming, span)
        {
            return None;
        }
        Some(incoming)
    }

    /// Whether a set on a layered slot names a layer the slot declares.
    /// The compiler rejects declarative sets that do not; a handler's set
    /// cannot name one, so it fails closed (`KDLITH-DLC005`) rather than
    /// landing outside the layer order.
    fn layer_declared(
        &mut self,
        cx: &mut Cx<'_>,
        info: &SlotInfo,
        incoming: &SlotValue,
        span: ByteSpan,
    ) -> bool {
        let slot = self.name(info.name);
        let reason = match &incoming.layer {
            Some(layer) if info.layers.contains(layer) => return true,
            Some(layer) => format!("layer {layer} is not declared by layered slot {slot}"),
            None => format!("a set on layered slot {slot} names no layer"),
        };
        self.diagnose(cx, MALFORMED, span, &["set", &reason]);
        false
    }

    /// The layered arm, highest layer first: a higher layer replaces, a
    /// lower one keeps the held value, so order never matters. Same layer,
    /// or a held value without one, rejects; a replace group's set passes
    /// that check by placing its value.
    fn layered(
        &mut self,
        cx: &mut Cx<'_>,
        info: &SlotInfo,
        held: &SlotValue,
        incoming: SlotValue,
        replace: bool,
        span: ByteSpan,
    ) -> Option<SlotValue> {
        let rank = |layer: &Option<String>| {
            layer
                .as_ref()
                .and_then(|layer| info.layers.iter().position(|declared| declared == layer))
        };
        if !self.layer_declared(cx, info, &incoming, span) {
            return None;
        }
        match (rank(&incoming.layer), rank(&held.layer)) {
            (Some(ours), Some(theirs)) if ours < theirs => Some(incoming),
            (Some(ours), Some(theirs)) if ours > theirs => None,
            _ => {
                if replace {
                    return Some(incoming);
                }
                self.duplicate_set(cx, info, held, &incoming, span);
                None
            }
        }
    }

    /// Combine an incoming value with the held one under the slot's
    /// declared accumulation operation.
    fn accumulate(
        &mut self,
        cx: &mut Cx<'_>,
        info: &SlotInfo,
        op: AccumulateOp,
        held: &Value,
        incoming: Value,
        span: ByteSpan,
    ) -> Option<Value> {
        match (op, held.clone(), incoming) {
            (AccumulateOp::Append, Value::List(mut held), Value::List(mut items)) => {
                held.append(&mut items);
                Some(Value::List(held))
            }
            (AccumulateOp::Merge, Value::Map(mut held), Value::Map(entries)) => {
                let label = format!("context {}", self.name(info.name));
                for entry in entries {
                    match held.iter_mut().find(|held| held.key == entry.key) {
                        // The declared treatment decides a key the held
                        // map already carries: reject keeps the
                        // duplicate-key code; last-wins replaces the
                        // value in the key's first position.
                        Some(existing) => match info.merge_duplicates {
                            MergeDuplicates::LastWins => existing.value = entry.value,
                            _ => {
                                let secret = self.is_untold()
                                    || info.sensitivities.iter().copied().any(self.concealing());
                                let key = if secret { CONCEALED } else { &entry.key };
                                self.diagnose(cx, DUPLICATE_KEY, span, &[key, &label]);
                                return None;
                            }
                        },
                        None => held.push(entry),
                    }
                }
                Some(Value::Map(held))
            }
            (_, held, _) => {
                let what = format!("context {}", self.name(info.name));
                self.mismatched(cx, &info.ty, &what, &held, span);
                None
            }
        }
    }

    /// The reject arm (`KDLITH-CTX006`): slot, policy, and both
    /// contributions by origin. Values stay out, since a slot may carry
    /// a sensitive field's value.
    fn duplicate_set(
        &mut self,
        cx: &mut Cx<'_>,
        info: &SlotInfo,
        held: &SlotValue,
        incoming: &SlotValue,
        span: ByteSpan,
    ) {
        let slot = self.name(info.name);
        let held = self.contribution(held);
        let incoming = self.contribution(incoming);
        let values = [slot, info.duplicates.name(), &incoming, &held];
        self.diagnose(cx, SLOT_DUPLICATE, span, &values);
    }

    /// One contribution to a slot, as a diagnostic names it: its layer,
    /// when it has one, and where its value was set.
    fn contribution(&self, value: &SlotValue) -> String {
        let at = if value.origin == OriginId::SOURCE_METADATA {
            "source metadata".to_owned()
        } else {
            match value.trace.origins().first() {
                Some(origin) => match origin.location() {
                    Some(location) => {
                        let start = location.span.start;
                        let place = format!("line {} column {}", start.line, start.column);
                        if location.source == self.source {
                            place
                        } else {
                            format!("source {} {place}", location.source.0)
                        }
                    }
                    None => match origin {
                        Origin::Provided { provider } => provider.clone(),
                        _ => "an untraced origin".to_owned(),
                    },
                },
                None => "an untraced origin".to_owned(),
            }
        };
        match &value.layer {
            Some(layer) => format!("layer {layer} at {at}"),
            None => at,
        }
    }

    /// Whether a node declaration of a definition bound as data of the
    /// meta-schema binds two fields to the same syntax, reported with the
    /// code the definition compiler uses for the same construct.
    fn overlapping(
        &mut self,
        cx: &mut Cx<'_>,
        frame: &BindFrame,
        values: &[Option<Value>],
    ) -> bool {
        if self.def.kind != DefinitionKind::MetaSchema
            || self.name(frame.name) != overlap::NODE_CONSTRUCT
        {
            return false;
        }
        let infos = &self.tables.decls[frame.owner.index()].fields;
        let fields: Vec<(&str, &Value)> = infos
            .iter()
            .zip(values)
            .filter_map(|(info, value)| Some((self.def.names.resolve(info.name), value.as_ref()?)))
            .collect();
        let found = overlap::in_declaration(&fields);
        for overlap in &found {
            self.diagnose(cx, CONFLICTING_BINDING, frame.span, &overlap.values());
        }
        !found.is_empty()
    }

    /// Whether a schema root of a definition read as data of the meta-schema
    /// states its `version`, with the code the compiler reports for the
    /// same construct; meta-schema roots declare theirs required already.
    fn root_without_version(
        &mut self,
        cx: &mut Cx<'_>,
        frame: &BindFrame,
        values: &[Option<Value>],
        root: bool,
    ) -> bool {
        if !root
            || self.def.kind != DefinitionKind::MetaSchema
            || self.name(frame.name) != SCHEMA_ROOT
        {
            return false;
        }
        let infos = &self.tables.decls[frame.owner.index()].fields;
        let Some((_, version)) = infos
            .iter()
            .zip(values)
            .find(|(info, _)| self.def.names.resolve(info.name) == "version")
        else {
            return false;
        };
        if version.is_some() {
            return false;
        }
        self.diagnose(cx, MISSING_FIELD, frame.span, &[SCHEMA_ROOT, "version"]);
        true
    }

    /// Emit the processing item a declared node's role calls for. The
    /// type a case dispatch selected overrides the declaration's own,
    /// and every sensitive field's value passes the output policy.
    fn emit(
        &mut self,
        cx: &mut Cx<'_>,
        frame: &BindFrame,
        role: Role,
        (values, traces, within): NodeParts,
        typed_as: Option<&'d TypeExpr>,
        extras: &[(&'d str, Value)],
    ) {
        let owner = frame.owner;
        let node = cx.node();
        let origin = OriginId(node.index);
        let tables: &'d Tables = self.tables;
        let info = &tables.decls[owner.index()];
        // A text's references wait on the link stage as a field's do.
        let linked = within
            .as_ref()
            .is_some_and(|within| !within.references.is_empty());
        let validation = if info.provisional || linked {
            ValidationState::Provisional
        } else {
            ValidationState::Valid
        };
        let type_name = match typed_as {
            Some(TypeExpr::Named(typed)) => self.name(*typed).to_owned(),
            // A type of a used schema is no name of this one's.
            _ => info.type_name.clone(),
        };
        let text_of = |at: Option<usize>| match at.and_then(|at| values.get(at)?.as_ref()) {
            Some(Value::String(text)) => Some(text.clone()),
            _ => None,
        };
        let identity = match role {
            Role::Declaration => {
                let Some(identity) = self.compose_identity(cx, frame, &values, &type_name) else {
                    return;
                };
                Some(identity)
            }
            _ => None,
        };
        // What only one role reads of the node's values is read before
        // the values move into the item's fields.
        let import = (role == Role::SourceImport).then(|| {
            let project: Vec<String> = match info.project.and_then(|at| values.get(at)?.as_ref()) {
                Some(Value::List(names)) => names
                    .iter()
                    .filter_map(|name| match name {
                        Value::String(name) => Some(name.clone()),
                        _ => None,
                    })
                    .collect(),
                _ => Vec::new(),
            };
            (
                text_of(info.path),
                text_of(info.repeated),
                text_of(info.namespace),
                project,
            )
        });
        let contribution = (role == Role::Contribution).then(|| {
            // A scope field typed as a declared reference hoists its
            // written spelling, matching the untyped string form.
            let scope = match info.scope.and_then(|at| values.get(at)?.as_ref()) {
                Some(Value::String(text)) => Some(text.clone()),
                Some(Value::Reference(reference)) => Some(reference.written.clone()),
                _ => None,
            };
            // The scope reference is the contribution's metadata, never
            // its target.
            let reference = info
                .references
                .iter()
                .filter(|at| Some(**at) != info.scope)
                .find_map(|at| match values.get(*at) {
                    Some(Some(Value::Reference(reference))) => Some(reference.clone()),
                    _ => None,
                });
            (text_of(info.layer), scope, reference)
        });
        let node_site = self.location(frame.span);
        let node_name = self.name(frame.name);
        let mut fields: Vec<Field> = Vec::with_capacity(values.len() + extras.len());
        let selected = typed_as.and_then(|typed| Chosen::of(self.def, typed));
        for ((field, value), trace) in info.fields.iter().zip(values).zip(traces) {
            let Some(value) = value else {
                continue;
            };
            // The type a case selected may ask more of a field than the
            // node's own does.
            let selected = selected.as_ref();
            let chosen = selected.and_then(|held| held.field(self.name(field.name)));
            let sensitivities = [field.sensitivity, chosen.and_then(|held| held.sensitivity)];
            let sensitivities = sensitivities.into_iter().flatten();
            let whole = sensitivities.clone().any(self.concealing());
            let policy = sensitivities
                .clone()
                .map(|sensitivity| self.policy_for(sensitivity))
                .find(|policy| *policy != OutputPolicy::Emit);
            let blocks = self
                .withheld_raw
                .as_ref()
                .map(|kept| (kept, raw_blocks(&value)));
            let keep = |shown: &[RawSubtree]| {
                if let Some((kept, blocks)) = &blocks {
                    let hidden = blocks.iter().filter(|raw| !shown.contains(raw));
                    for raw in hidden {
                        kept.keep(&self.path, frame.span, self.name(field.name), raw);
                    }
                }
            };
            let (value, redacted) = match policy {
                Some(policy) => match policy.apply(value) {
                    Some(value) => (value, policy == OutputPolicy::Redact),
                    None => {
                        keep(&[]);
                        continue;
                    }
                },
                None => (value, false),
            };
            let untold = self.masked || frame.tainted;
            // The node's own type withholds too, as it does for the same
            // node within an item.
            let chosen = selected.zip(chosen).map(|(of, held)| (of.def, &held.ty));
            let own = field.ty.as_ref().map(|ty| (self.def, ty));
            let same = |one: &(&Definition, &TypeExpr), other: &(&Definition, &TypeExpr)| {
                std::ptr::eq(one.0, other.0) && one.1 == other.1
            };
            let own = own.filter(|own| !chosen.is_some_and(|chosen| same(own, &chosen)));
            let types = chosen.into_iter().chain(own).filter(|_| tables.sensitive);
            let public = self.without_secrets(&value, whole, types.clone());
            let value = types.fold(value, |value, (def, ty)| {
                withhold(def, ty, value, &|held| self.policy_for(held))
            });
            if untold {
                keep(&[]);
            } else if blocks.as_ref().is_some_and(|(_, held)| !held.is_empty()) {
                keep(&raw_blocks(public.as_ref().unwrap_or(&value)));
            }
            fields.push(
                Field::new(self.name(field.name), value, origin)
                    .with_provenance(trace, redacted)
                    .with_public(public),
            );
        }
        // A field only the case-selected type declares rides the payload
        // after the node's own fields, carrying the fallback that
        // supplied it.
        for (name, value) in extras {
            let held = selected
                .as_ref()
                .and_then(|of| Some((of.def, of.field(name)?)));
            let policy = held
                .and_then(|(_, held)| held.sensitivity)
                .map_or(OutputPolicy::Emit, |held| self.policy_for(held));
            let Some(value) = policy.apply(value.clone()) else {
                continue;
            };
            let whole = held
                .and_then(|(_, held)| held.sensitivity)
                .is_some_and(self.concealing());
            let types = held.map(|(def, held)| (def, &held.ty)).into_iter();
            let public = self.without_secrets(&value, whole, types);
            let value = match held {
                Some((def, held)) if tables.sensitive => {
                    withhold(def, &held.ty, value, &|held| self.policy_for(held))
                }
                _ => value,
            };
            let trace = Trace::derived(Derivation::Default, node_site, Vec::new());
            fields.push(
                Field::new(*name, value, origin)
                    .with_provenance(trace, policy == OutputPolicy::Redact)
                    .with_public(public),
            );
        }
        let item = match role {
            Role::Record => BoundItem::Record(
                BoundRecord::new(
                    node, node_name, type_name, fields, origin, validation, frame.span,
                )
                .with_site(node_site)
                .with_within(within)
                .with_parent(frame.parent)
                .with_decl(u32::try_from(owner.index()).ok()),
            ),
            Role::Declaration => {
                let identity = identity.expect("a declaration composes its identity above");
                BoundItem::Declaration(
                    BoundDeclaration::from_record(
                        BoundRecord::new(
                            node, node_name, type_name, fields, origin, validation, frame.span,
                        )
                        .with_within(within)
                        .with_parent(frame.parent)
                        .with_decl(u32::try_from(owner.index()).ok()),
                        identity,
                    )
                    .with_site(node_site)
                    .with_until(cx.span().end),
                )
            }
            Role::Contribution => {
                let (layer, scope, reference) = contribution.unwrap_or_default();
                let target = reference.unwrap_or_else(|| {
                    let written = self.name(frame.name);
                    Reference::new(type_name, QualifiedName(Vec::new()), written, node_site)
                });
                let value = Value::Map(
                    fields
                        .iter()
                        .map(|f| Entry::new(f.name.clone(), f.value.clone()))
                        .collect(),
                );
                let mut contribution =
                    BoundContribution::new(node, target, value, origin, validation, frame.span)
                        .with_provenance(node_site, fields);
                // The preserved record carries its layer and application
                // scope as metadata for the registered resolver.
                contribution.layer = layer;
                contribution.scope = scope;
                contribution.within = within;
                BoundItem::Contribution(Box::new(contribution))
            }
            Role::SourceImport => {
                let (path, repeated, namespace, project) = import.unwrap_or_default();
                let expression = path.unwrap_or_default();
                if !self.literal_import(cx, frame.span, &expression) {
                    return;
                }
                let policy = match repeated.as_deref().map(Repeated::from_name) {
                    None => Repeated::default(),
                    Some(Some(policy)) => policy,
                    Some(None) => {
                        let found = self.quoted(&Value::String(repeated.unwrap_or_default()));
                        let values = ["import.repeated", "RepeatedImport", &found];
                        self.diagnose(cx, UNKNOWN_MEMBER, frame.span, &values);
                        return;
                    }
                };
                if let Some(namespace) = &namespace
                    && self.namespaces.iter().any(|(held, _)| held == namespace)
                {
                    // The request preserves `as=`; a namespace is unique
                    // in its document, on every reading path.
                    let told = if self.is_untold() { UNNAMED } else { namespace };
                    let values = [told, "the namespace of import"];
                    self.diagnose(cx, DUPLICATE_KEY, frame.span, &values);
                    return;
                }
                if let Some(namespace) = &namespace {
                    self.namespaces.push((namespace.clone(), frame.span));
                }
                let mut request = ImportRequest::new(node, expression, node_site, origin);
                request.namespace = namespace;
                BoundItem::Import(request.with_policy(project, policy))
            }
            Role::Container => {
                BoundItem::ScopeComplete(ScopeCompletion::new(self.source, Some(node)))
            }
            // A context control's result is its effects, not an item.
            _ => return,
        };
        cx.emit(item);
    }

    /// A declaration's identity. A field holding a non-string (a composed
    /// one may hold a reference), or a composed field left unbound, is
    /// reported and yields no identity: a shorter name could collide.
    fn compose_identity(
        &mut self,
        cx: &mut Cx<'_>,
        frame: &BindFrame,
        values: &[Option<Value>],
        type_name: &str,
    ) -> Option<Identity> {
        // The link stage names a declaration by where its node stands.
        let of = match &self.tables.decls[frame.owner.index()].identity {
            IdentityBind::Fallback(at) => at.iter().copied().collect(),
            IdentityBind::Composed { fields, .. } => {
                fields.iter().filter_map(|(_, at)| *at).collect::<Vec<_>>()
            }
        };
        let mut starts = of.iter().map(|at| frame.written_at(*at).start);
        if self.masked && starts.any(|at| self.untold.stands_at(cx.source(), at)) {
            self.untold.place(cx.source(), frame.span.start, 0);
        }
        self.identity_of(cx, frame, values, type_name)
    }

    /// The identity [`Self::compose_identity`] gives.
    fn identity_of(
        &mut self,
        cx: &mut Cx<'_>,
        frame: &BindFrame,
        values: &[Option<Value>],
        type_name: &str,
    ) -> Option<Identity> {
        let owner = frame.owner;
        let text = |at: Option<usize>| at.and_then(|at| values.get(at)?.as_ref());
        match &self.tables.decls[owner.index()].identity {
            IdentityBind::Fallback(at) => {
                let written = at.and_then(|at| Some((at, values.get(at)?.as_ref()?)));
                let name = match written {
                    Some((_, Value::String(segment))) => vec![segment.clone()],
                    Some((at, other)) => {
                        let field = self.tables.decls[owner.index()]
                            .fields
                            .get(at)
                            .map_or("", |field| self.name(field.name));
                        let what =
                            format!("{}.{field}, part of its identity,", self.name(frame.name));
                        let found = self.quoted(other);
                        self.diagnose(cx, VALUE_TYPE, frame.span, &[&what, "String", &found]);
                        return None;
                    }
                    // No argument-0 field, or none written: one of a kind
                    // in its scope.
                    None => Vec::new(),
                };
                Some(Identity::new(type_name.to_owned(), QualifiedName(name)))
            }
            IdentityBind::Composed { domain, fields } => {
                let (domain, fields) = (domain.clone(), fields.clone());
                let mut name = Vec::with_capacity(fields.len());
                let mut complete = true;
                for (field, at) in fields {
                    match text(at) {
                        Some(Value::String(segment)) => name.push(segment.clone()),
                        Some(Value::Reference(reference)) => {
                            name.push(reference_segment(reference));
                        }
                        Some(other) => {
                            complete = false;
                            let (node, field) = (self.name(frame.name), self.name(field));
                            let what = format!("{node}.{field}, part of its identity,");
                            let found = self.quoted(other);
                            self.diagnose(cx, VALUE_TYPE, frame.span, &[&what, "String", &found]);
                        }
                        // An absent optional component is left out of
                        // the composed name: `x` outside a namespace
                        // block, `ns.x` inside one.
                        None if at.is_some_and(|at| {
                            self.tables.decls[owner.index()]
                                .fields
                                .get(at)
                                .is_some_and(|info| !info.required)
                        }) => {}
                        None => {
                            complete = false;
                            let node = self.name(frame.name).to_owned();
                            let field = self.name(field).to_owned();
                            self.diagnose(cx, MISSING_FIELD, frame.span, &[&node, &field]);
                        }
                    }
                }
                complete.then(|| Identity::new(domain, QualifiedName(name)))
            }
        }
    }

    /// Whether a meta-schema document's import path is literal, reported
    /// as the compiler reports it when empty or not a literal location.
    /// A schema document's paths are left to its own compile.
    fn literal_import(&mut self, cx: &mut Cx<'_>, span: ByteSpan, path: &str) -> bool {
        if !self.meta_root() {
            return true;
        }
        if path.is_empty() {
            self.diagnose(cx, MALFORMED, span, &["import", "empty path"]);
            return false;
        }
        if crate::locations::is_literal(path) {
            return true;
        }
        let construct = match self.is_untold() {
            true => format!("import {CONCEALED}"),
            false => format!("import {path:?}"),
        };
        self.diagnose(
            cx,
            MALFORMED,
            span,
            &[&construct, "import paths are literal"],
        );
        false
    }

    /// Check the closing scope's conditional children rules against the
    /// bounds their when branches select from the node's bound values.
    fn conditional_bounds<'v>(
        &mut self,
        cx: &mut Cx<'_>,
        frame: &BindFrame,
        closing: Closing<'_>,
        held: impl Fn(Sym) -> Option<&'v Value>,
    ) {
        let def = self.def;
        let scope = frame.scope.and_then(|s| def.bindings.scope(s));
        let (Some(state), Some(scope)) = (closing.state, scope) else {
            return;
        };
        let owner = self.name(frame.name);
        let fields = &self.tables.decls[frame.owner.index()].fields;
        for violation in scope.rules.complete_conditional(state, &held) {
            if stands_in(closing.stood, &violation) {
                continue;
            }
            let around = Around {
                owner,
                previous: None,
                scope: frame.scope,
                within: None,
            };
            let told = self.occurrence_told(frame, &violation, |at| held(fields[at].name));
            self.violation(cx, frame.span, &violation, told, around);
        }
    }

    /// Count a refused node whose references, or with `rules` whose types'
    /// constraints, are first checked once its error is gone.
    fn unjudged(&mut self, frame: &BindFrame, values: &[Option<Value>], rules: bool) {
        let own = self.def.bindings.get(frame.owner).and_then(|decl| decl.ty);
        let own = own.map(TypeExpr::Named);
        let info = &self.tables.decls[frame.owner.index()];
        // The case it takes where that is known, else any it may take.
        let value = |case: &CaseRule| {
            let at = info.fields.iter().position(|f| f.name == case.property)?;
            values.get(at)?.as_ref()
        };
        let taken = (info.cases.iter()).find(|case| value(case) == Some(&case.equals));
        let cases = info.cases.iter().map(|case| &case.ty);
        let types: Vec<&TypeExpr> = match taken {
            Some(case) => own.iter().chain([&case.ty]).collect(),
            None => own.iter().chain(cases).chain(&info.otherwise).collect(),
        };
        let mut objects = types
            .iter()
            .filter_map(|ty| crate::withhold::object_of(self.def, ty));
        let ruled = rules && objects.any(|(_, object)| !object.constraints.is_empty());
        let texts = |ty: &TypeExpr| self.decoder.reads_texts() && reads_text(self.def, ty);
        let refer = info.fields.iter().zip(values).any(|(field, value)| {
            let read = value.as_ref().filter(|value| crate::link::holds(value));
            let typed = types.iter().find_map(|ty| {
                let chosen = Chosen::of(self.def, ty)?;
                Some(&chosen.field(self.name(field.name))?.ty)
            });
            let ty = field.ty.as_ref().or(typed);
            read.is_some_and(|value| refers(value) || ty.is_some_and(texts))
        });
        // A case that gives the node another type judges its fields by it.
        let cased = rules && (types.iter()).any(|ty| Some(*ty) != own.as_ref());
        let raw = |value: &Value| matches!(value, Value::Raw(raw) if raw.schema.is_some());
        let raw = values.iter().flatten().any(raw);
        let imports = self.imports(frame);
        self.unjudged.ruled += usize::from(ruled);
        self.unjudged.referring += usize::from(refer);
        self.unjudged.cased += usize::from(cased);
        self.unjudged.raw += usize::from(raw);
        self.unjudged.imports += usize::from(imports);
    }

    fn imports(&self, frame: &BindFrame) -> bool {
        let decl = self.def.bindings.get(frame.owner);
        decl.is_some_and(|decl| decl.role == Some(Role::SourceImport))
    }

    /// Whether the node at `span` holds anything: an entry, or a child of
    /// its own, that no comment takes away.
    fn holds_more(&self, span: ByteSpan) -> bool {
        let rest = self.text.get(span.start as usize..).unwrap_or_default();
        let mut parser = Parser::new(rest);
        let mut next = || {
            parser
                .next_event()
                .map(|event| event.map(|event| event.item))
        };
        // Its name, then what follows. Where the rest cannot be read,
        // something is there.
        let _ = next();
        match next() {
            Ok(Some(Event::End)) | Ok(None) => false,
            Ok(Some(Event::Children)) => !matches!(next(), Ok(Some(Event::End))),
            _ => true,
        }
    }

    /// Keep the names a refused node declares, and those of the nodes
    /// within it that go with it, as far as they are known: under every
    /// type it may bind as where the type names the domain.
    fn refuse(&mut self, frame: &BindFrame, values: &[Option<Value>]) {
        let handed = frame.handed.iter().map(|(_, within)| within);
        for within in frame.within.iter().chain(handed) {
            let held = within.identities.iter().map(|held| held.identity.clone());
            self.refused.extend(held);
        }
        let info = &self.tables.decls[frame.owner.index()];
        let Some(node) = self.def.bindings.get(frame.owner) else {
            return;
        };
        if node.role != Some(Role::Declaration) && !info.registers {
            return;
        }
        let text = |at: Option<usize>| match values.get(at?)?.as_ref()? {
            Value::String(text) => Some(text.clone()),
            _ => None,
        };
        match &info.identity {
            IdentityBind::Fallback(at) => {
                let Some(name) = text(*at) else {
                    return;
                };
                let mut domains = node.bound_types();
                domains.extend(domains.is_empty().then_some(node.name));
                let name = QualifiedName(vec![name]);
                let named = domains.into_iter();
                let names = &self.def.names;
                let named = named.map(|domain| Identity::new(names.resolve(domain), name.clone()));
                self.refused.extend(named);
            }
            IdentityBind::Composed { domain, fields } => {
                let absent = |at: Option<usize>| {
                    let field = at.and_then(|at| info.fields.get(at));
                    field.is_some_and(|field| !field.required)
                };
                let mut name = Vec::with_capacity(fields.len());
                for (_, at) in fields {
                    match text(*at) {
                        Some(segment) => name.push(segment),
                        None if absent(*at) => {}
                        None => return,
                    }
                }
                let name = QualifiedName(name);
                self.refused.push(Identity::new(domain.clone(), name));
            }
        }
    }

    fn close_declared(
        &mut self,
        cx: &mut Cx<'_>,
        parent: Option<&mut BindFrame>,
        frame: &mut BindFrame,
        closing: Closing<'_>,
        mut following: Option<&mut FollowingEffects<'_>>,
    ) {
        let owner = frame.owner;
        let key = closing.key;
        if key.is_some() && frame.key.is_none() && !frame.key_rejected {
            let node = self.name(frame.name);
            self.diagnose(cx, MISSING_FIELD, frame.span, &[node, "key argument"]);
        }
        let values = self.finish_fields(cx, parent.as_deref(), frame);
        // Branch bounds are selected from the values the node holds once
        // every field is resolved — explicit, context-filled, or
        // defaulted — the same values the case dispatch reads.
        let tables: &'d Tables = self.tables;
        let infos = &tables.decls[owner.index()].fields;
        let held = |property: Sym| {
            let at = infos.iter().position(|info| info.name == property)?;
            values.get(at)?.as_ref()
        };
        self.conditional_bounds(cx, frame, closing, held);
        if self.errors - frame.mark > frame.excluded {
            self.unjudged(frame, &values, true);
            self.refuse(frame, &values);
            // A part that failed is reported already; its owner's field
            // is not also missing.
            let bind = parent
                .as_deref()
                .and_then(|p| self.rejected_bind(p, frame.name));
            if let (Some(parent), Some(bind)) = (parent, bind) {
                parent.rejected.push(bind.field);
            }
            return;
        }
        let def = self.def;
        if self.overlapping(cx, frame, &values) {
            self.unjudged(frame, &values, true);
            self.refuse(frame, &values);
            return;
        }
        let root = parent.is_none() && self.window.is_none();
        if self.root_without_version(cx, frame, &values, root) {
            return;
        }
        // A case dispatch selects the type a node binds as on every
        // reading path: an item's type, or the union member a part
        // spells. No match and no otherwise rejects the node outright.
        let selection = self.select_case(cx, frame, &values);
        if matches!(selection, CaseSelection::Unmatched) {
            self.unjudged(frame, &values, true);
            self.refuse(frame, &values);
            return;
        }
        let (typed_as, selected_on) = match selection {
            CaseSelection::Selected { typed, property } => (typed, property),
            CaseSelection::None => (None, None),
            CaseSelection::Unmatched => unreachable!("an unmatched case returned above"),
        };
        let errors = self.errors;
        // A path-typed value's case dispatch selects the subject type the
        // payload resolves against, not the type the node binds as: the
        // subject's shape stays the subject's, so the selected-type
        // checks keep off the node.
        let binding_type = match self.tables.decls[owner.index()].path_value {
            Some(_) => None,
            None => typed_as,
        };
        // A case-selected type's literal fallbacks supply the fields it
        // declares before its checks read them: each fallback-filled
        // value rides the matched instance's payload.
        let mut values = values;
        let extras = self.apply_selected_fallbacks(cx, frame, &mut values, binding_type);
        self.selected_required(cx, frame, Held::new(&values, &extras), binding_type);
        self.selected_off_type(cx, frame, &values, binding_type, selected_on);
        self.selected_values(cx, frame, &values, binding_type, selected_on);
        self.constraints(cx, frame, Held::new(&values, &extras), binding_type);
        if self.errors > errors {
            self.unjudged(frame, &values, false);
            self.refuse(frame, &values);
            let bind = parent
                .as_deref()
                .and_then(|p| self.rejected_bind(p, frame.name));
            if let (Some(parent), Some(bind)) = (parent, bind) {
                parent.rejected.push(bind.field);
            }
            return;
        }
        self.keep_handed(frame, binding_type);
        if self.decoder.reads_texts() {
            self.text_references(cx, frame, &values, binding_type, &extras);
            if self.errors > errors {
                self.refuse(frame, &values);
                let bind = parent
                    .as_deref()
                    .and_then(|p| self.rejected_bind(p, frame.name));
                if let (Some(parent), Some(bind)) = (parent, bind) {
                    parent.rejected.push(bind.field);
                }
                return;
            }
        }
        let role = def.bindings.get(owner).and_then(|decl| decl.role);
        if self.tables.decls[owner.index()].registers
            && !self.register(cx, frame, &values, typed_as, &extras)
        {
            let bind = parent
                .as_deref()
                .and_then(|p| self.rejected_bind(p, frame.name));
            if let (Some(parent), Some(bind)) = (parent, bind) {
                parent.rejected.push(bind.field);
            }
            return;
        }
        let path_item = self.path_value_payload(cx, frame, &values, typed_as);
        if let Some(role) = role {
            let pending = self.dependent_payload(cx, frame, &values);
            if let Some(plan) = def.plan.node(owner) {
                let effects = self.effects(
                    cx,
                    frame,
                    &plan.following_effects,
                    ContextTarget::FollowingSiblings,
                    FieldView::Bound(&values),
                );
                for effect in self.typed(cx, effects, plan.following_effects.replace, frame.span) {
                    if let Some(following) = following.as_mut() {
                        following.push(effect);
                    }
                }
            }
            let errors = self.errors;
            let traces = std::mem::take(&mut frame.traces);
            let mut within = frame.within.take();
            if let Some(within) = &mut within {
                // A node ends after those within it: in the order
                // written, the first of two equal names is the first read.
                within
                    .identities
                    .sort_by_key(|held| held.site.span.start.offset);
                within
                    .references
                    .sort_by_key(|held| held.reference.site.span.start.offset);
            }
            self.emit(cx, frame, role, (values, traces, within), typed_as, &extras);
            // The pending binding follows the item holding its reference;
            // a node rejected while emitting leaves nothing to defer.
            if let Some(pending) = pending.filter(|_| self.errors == errors) {
                cx.emit(BoundItem::PendingBinding(pending));
            }
            if let Some(item) = path_item.filter(|_| self.errors == errors) {
                cx.emit(BoundItem::PendingBinding(item));
            }
            return;
        }
        let Some(parent) = parent else {
            return;
        };
        let bind = self.child_bind(parent, frame.name);
        let Some(bind) = bind else {
            if !self.expansion_point(cx, parent, frame, &values) {
                self.reject_unconsumed(cx, parent, frame);
            }
            return;
        };
        let infos = &self.tables.decls[owner.index()].fields;
        if self.value_sites {
            let traces = std::mem::take(&mut frame.traces);
            let site = self.location(frame.span);
            let supplied = extras.iter().map(|(name, _)| {
                let trace = Trace::derived(Derivation::Default, site, Vec::new());
                (*name, trace)
            });
            let fields = infos
                .iter()
                .map(|info| self.name(info.name))
                .zip(traces)
                .chain(supplied)
                .filter(|(_, trace)| !trace.is_empty())
                .map(|(name, trace)| (name.to_owned(), trace))
                .collect();
            let held = kdlith_model::HeldNode::new(self.location(frame.span), fields);
            frame.within.get_or_insert_default().nodes.push(held);
        }
        // A part's case selector is dispatch input, not payload: the
        // variant it lands under says it. When the case-selected type
        // declares the selector, the payload must carry it to conform to
        // that type, as an item keeps it among its fields.
        let stripped = selected_on.filter(|on| {
            !binding_type
                .and_then(|selected| Chosen::of(def, selected))
                .is_some_and(|chosen| chosen.field(self.name(*on)).is_some())
        });
        let entries = infos
            .iter()
            .zip(values)
            .filter(|(info, _)| Some(info.name) != stripped)
            .filter_map(|(info, value)| Some(Entry::new(self.name(info.name), value?)))
            .collect::<Vec<_>>();
        // A field only the case-selected type declares rides the part's
        // payload like an item's, after the fields the node declares.
        let mut entries = entries;
        for (name, value) in extras {
            entries.push(Entry::new(name, value));
        }
        let mut value = Value::Map(entries);
        if let Some(variants) = self.union_of(parent.owner, bind) {
            // A case dispatch selected a variant's type; else the node
            // names its variant. Of two variants of the selected type,
            // the one the node names comes first.
            let named = |variant: &&Variant| variant.discriminator == frame.name;
            let typed = |variant: &&Variant| Some(&variant.ty) == typed_as;
            let spelled = variants
                .iter()
                .find(|variant| named(variant) && typed(variant))
                .or_else(|| variants.iter().find(typed))
                .or_else(|| variants.iter().find(named))
                .map(|variant| variant.discriminator);
            let Some(spelled) = spelled else {
                let what = self.field_label(parent.owner, bind.field);
                let ty = self.item_type(parent.owner, bind);
                let expected = ty.map_or_else(String::new, |ty| summary::expr(&self.def.names, ty));
                let found = format!("node {}", self.name(frame.name));
                self.diagnose(cx, VALUE_TYPE, frame.span, &[&what, &expected, &found]);
                parent.rejected.push(bind.field);
                return;
            };
            value = Value::Map(vec![Entry::new(self.name(spelled), value)]);
        }
        if bind.mode == Mode::Keyed {
            let Some((key, span)) = frame.key.take() else {
                return;
            };
            let ty = self.key_type(parent.owner, bind);
            let what = What::KeyOf(self.name(frame.name));
            let qualify = self.tables.decls[parent.owner.index()].fields[bind.field]
                .under(bind.case)
                .qualify;
            let conceal = self.unquotable(parent.owner, bind.field);
            let how = CheckAs { conceal, qualify };
            let entry = match self.check_as(cx, ty, what, Value::String(key.clone()), span, how) {
                None => return,
                Some(Value::String(key)) => Entry::new(key, value),
                // The link stage resolves a referenced key like any
                // reference a field holds.
                Some(Value::Reference(reference)) => Entry::referenced(reference, value),
                Some(other) => {
                    let field = self.field_label(parent.owner, bind.field);
                    let expected =
                        ty.map_or_else(String::new, |ty| summary::expr(&self.def.names, ty));
                    let found = decode::found(&other);
                    let key = if conceal { CONCEALED } else { key.as_str() };
                    let found = if conceal { CONCEALED } else { found.as_str() };
                    let values = [key, field.as_str(), &expected, found];
                    self.diagnose(cx, UNSUPPORTED_KEY, span, &values);
                    return;
                }
            };
            if self.decoder.reads_texts() {
                let site = TextSite {
                    key: Some(span),
                    qualifiers: self.text_qualifiers(cx, how),
                };
                parent.texts.insert(frame.span.start, site);
            }
            value = Value::Map(vec![entry]);
        }
        let span = frame.span;
        if let Some(within) = frame.within.take() {
            parent.handed.push((bind.field, within));
        }
        self.route(cx, parent, bind, value, span);
        // A withheld value withholds the payloads within it.
        if let Some(item) = path_item.filter(|_| !frame.hidden) {
            cx.emit(BoundItem::PendingBinding(item));
        }
    }

    /// Emit an `include` child's expansion request at its position among
    /// the owner's like members; whether the node was consumed as one.
    fn expansion_point(
        &mut self,
        cx: &mut Cx<'_>,
        parent: &BindFrame,
        frame: &BindFrame,
        values: &[Option<Value>],
    ) -> bool {
        let info = &self.tables.decls[frame.owner.index()];
        if self.def.kind != DefinitionKind::MetaSchema || info.type_name != INCLUDE_TYPE {
            return false;
        }
        // The keyed members bound before the include: its splice point
        // among the owner's members. Every declaring container admits
        // exactly one keyed member group.
        let members = parent
            .table(self.tables)
            .map(|table| {
                table
                    .children
                    .iter()
                    .filter(|(_, bind)| bind.mode == Mode::Keyed)
                    .map(|(_, bind)| {
                        parent
                            .fields
                            .get(bind.field)
                            .and_then(|held| held.as_ref())
                            .map_or(0, |held| match &held.value {
                                Value::Map(entries) => entries.len(),
                                _ => 0,
                            })
                    })
                    .sum::<usize>()
            })
            .unwrap_or(0);
        let infos = &self.tables.decls[frame.owner.index()].fields;
        let target = infos
            .iter()
            .zip(values)
            .find(|(info, _)| self.name(info.name) == INCLUDE_TARGET)
            .and_then(|(_, value)| value.as_ref())
            .and_then(|value| match value {
                Value::String(text) => Some(text.clone()),
                _ => None,
            });
        // An include with no usable target or no named owner is rejected
        // loudly as unconsumed, never dropped.
        let Some(target) = target else {
            return false;
        };
        let Some(owner) = self.held_value(parent, INCLUDE_NAME) else {
            return false;
        };
        let Some(Value::String(owner)) = owner else {
            return false;
        };
        let site = self.location(frame.span);
        let domain = self.tables.decls[parent.owner.index()].type_name.clone();
        let reference = Reference::new(domain, QualifiedName(vec![target.clone()]), target, site);
        let node = cx.node();
        let request = ExpansionRequest::new(node, reference, site, OriginId(node.index))
            .among(owner, members);
        cx.emit(BoundItem::Expansion(request));
        true
    }

    /// The value `frame` holds so far for its owner's field `field`:
    /// `None` when the owner declares no such field.
    fn held_value(&self, frame: &BindFrame, field: &str) -> Option<Option<Value>> {
        let infos = &self.tables.decls[frame.owner.index()].fields;
        let at = infos
            .iter()
            .position(|info| self.name(info.name) == field)?;
        Some(
            frame
                .fields
                .get(at)
                .and_then(|held| held.as_ref())
                .map(|held| held.value.clone()),
        )
    }

    /// A child rule admitted the node, but neither a role nor a field of
    /// its owner consumes it: a node binding fields is rejected rather
    /// than dropped with its values.
    fn reject_unconsumed(&mut self, cx: &mut Cx<'_>, parent: &BindFrame, frame: &BindFrame) {
        // A field-less marker carries nothing; its structural rules
        // answer for it.
        if self.tables.decls[frame.owner.index()].fields.is_empty() {
            return;
        }
        let node = self.name(frame.name);
        let place = format!(
            "{}, where no role or field binding consumes its value",
            self.name(parent.name)
        );
        self.diagnose(cx, UNKNOWN_NODE, frame.span, &[node, &place]);
    }

    fn close_frame(
        &mut self,
        cx: &mut Cx<'_>,
        mut parent: Option<&mut BindFrame>,
        mut frame: BindFrame,
        following: Option<&mut FollowingEffects<'_>>,
    ) -> Completion {
        if let Some(parent) = parent.as_deref_mut() {
            parent.mixed |= frame.mixed;
        }
        self.unended |= frame.tainted;
        self.read_whole(&frame);
        for (span, text) in std::mem::take(&mut frame.waiting) {
            if self.masked {
                self.untold.place(cx.source(), span.start, span.end);
                self.untold.words(&text);
            }
        }
        let end = frame.tail.map_or(frame.span.end, |(end, _)| end);
        let after = self.text.get(end as usize..).unwrap_or_default();
        let after = after.trim_start_matches([' ', '\t']);
        // Most nodes end with their line.
        if !after.is_empty() && !after.starts_with(is_newline) && self.awaits_withheld(&frame) {
            self.taint_line(end);
        }
        let def = self.def;
        let state = frame.state.take();
        let stood = self.settle_misspelt(&mut frame, state.as_ref());
        let subtree = state
            .as_ref()
            .map(|state| {
                let compiled = frame
                    .scope
                    .and_then(|scope| def.bindings.scope(scope))
                    .map(|scope| scope.rules.complete(state));
                if let Some(violations) = compiled {
                    let owner = self.name(frame.name);
                    let mut lacking: BTreeSet<Sym> = BTreeSet::new();
                    lacking.extend(violations.iter().filter_map(|held| match held {
                        Violation::TooFew {
                            child,
                            count: 0,
                            severity: Severity::Error,
                            ..
                        } => Some(*child),
                        _ => None,
                    }));
                    self.reported_absent(&mut frame, &lacking);
                    for violation in violations {
                        if stands_in(&stood, &violation) {
                            continue;
                        }
                        let around = Around {
                            owner,
                            previous: None,
                            scope: frame.scope,
                            within: None,
                        };
                        let told = self.group_told(&frame, &violation);
                        self.violation(cx, frame.span, &violation, told, around);
                    }
                }
                ScopeRules::subtree(state).clone()
            })
            .unwrap_or_default();
        // Occurrences anywhere below count toward every enclosing scope's
        // descendant rules; an import is a separate invocation with its
        // own scopes, so the counts never cross that boundary.
        match parent.as_deref_mut() {
            Some(parent) => {
                if let Some(state) = parent.state.as_mut() {
                    ScopeRules::bubble(state, &subtree);
                }
            }
            None => ScopeRules::bubble(&mut self.root, &subtree),
        }
        let item = match frame.kind {
            Kind::Declared { decl, key } => {
                let closing = Closing {
                    key,
                    state: state.as_ref(),
                    stood: &stood,
                };
                self.close_declared(cx, parent.as_deref_mut(), &mut frame, closing, following);
                def.bindings.get(decl).is_some_and(|d| d.role.is_some())
            }
            Kind::Nested => {
                // A nested scope's node holds no values of its own, so no
                // branch can match: its base bounds apply.
                let closing = Closing {
                    key: None,
                    state: state.as_ref(),
                    stood: &stood,
                };
                self.conditional_bounds(cx, &frame, closing, |_| None);
                let gathers = frame.table(self.tables).and_then(|table| table.gathers);
                if let Some(field) = gathers
                    && frame.carried.is_empty()
                    && !frame.rejected.contains(&field)
                {
                    frame.empty.push((field, frame.span));
                }
                if let Some(parent) = parent.as_deref_mut() {
                    for (field, span) in std::mem::take(&mut frame.empty) {
                        gathered_none(parent, field, span);
                    }
                    for (bind, value, span) in std::mem::take(&mut frame.carried) {
                        self.route(cx, parent, bind, value, span);
                    }
                    parent.rejected.append(&mut frame.rejected);
                    parent.texts.append(&mut frame.texts);
                    parent.handed.append(&mut frame.handed);
                }
                false
            }
            Kind::Scalar => {
                self.close_scalar(cx, parent.as_deref_mut(), &mut frame);
                false
            }
            Kind::Payload => {
                // The raw payload child's properties join its owner's
                // structured payload.
                if let Some(parent) = parent.as_deref_mut() {
                    if frame.structured.is_empty() && self.errors == frame.mark {
                        self.empty_payload(cx, parent, frame.span);
                    }
                    parent.structured.append(&mut frame.structured);
                }
                false
            }
        };
        let total = self.errors - frame.mark;
        if let Some(parent) = parent {
            // An item answers for its own errors; a part's errors are
            // its owner's.
            parent.excluded += if item { total } else { frame.excluded };
        }
        if total > frame.excluded {
            Completion::Failed
        } else {
            Completion::Complete
        }
    }

    /// Report the payload child at `span`, a child of `parent`, that gives
    /// no property and so nothing of the payload.
    fn empty_payload(&mut self, cx: &mut Cx<'_>, parent: &BindFrame, span: ByteSpan) {
        let written = self.text.get(span.start as usize..span.end as usize);
        let node = written
            .filter(|_| !self.veiled && !self.masked)
            .unwrap_or(UNNAMED);
        let owner = self.name(parent.name);
        let message = "a child here gives the payload by its properties: NAME=VALUE";
        let notes = vec![self.labelled(span, message.to_owned())];
        self.diagnose_labeled(cx, UNKNOWN_NODE, span, &[node, owner], notes);
    }

    /// Whether `frame`'s scope admits a property named `name` as the
    /// compact spelling of a child.
    fn admits_compact(&self, frame: &BindFrame, name: Sym) -> bool {
        frame
            .scope
            .and_then(|scope| self.def.bindings.scope(scope))
            .is_some_and(|scope| scope.admits_compact(name))
    }

    /// The cases that let a property named `name` spell a child of
    /// `frame`'s node.
    fn compact_cases(&self, frame: &BindFrame, name: Sym) -> Vec<usize> {
        let scope = frame.scope.and_then(|scope| self.def.bindings.scope(scope));
        scope.map_or_else(Vec::new, |scope| scope.compact_cases(name).collect())
    }

    /// Whether `frame`'s node may carry a children block at all: some
    /// child is admitted in it, by the node or by the case it matched, its
    /// text or payload is bound, or the node is a container, which holds
    /// nothing but its block.
    fn admits_block(&self, frame: &BindFrame) -> bool {
        if let Kind::Declared { decl, .. } = frame.kind {
            let info = &self.tables.decls[decl.index()];
            let role = self.def.bindings.get(decl).and_then(|decl| decl.role);
            if info.raw.is_some() || info.path_value.is_some() || role == Some(Role::Container) {
                return true;
            }
        }
        frame
            .scope
            .and_then(|scope| self.def.bindings.scope(scope))
            .is_some_and(|scope| {
                !scope.plans.is_empty()
                    || self.frame_case(frame).is_some_and(|at| {
                        scope
                            .case_plans
                            .values()
                            .any(|cases| cases.contains_key(&at))
                    })
            })
    }

    /// Bind a compact property as the child it spells: a `name` child
    /// carrying `value` as its one argument, opened and closed at the
    /// property's position, so it binds exactly as the block form does.
    fn compact_child(
        &mut self,
        cx: &mut Cx<'_>,
        frame: &mut BindFrame,
        name: Cow<'s, str>,
        value: Value,
    ) {
        let child = Processor::open(self, cx, Some(&mut *frame), NodeStart::new(name, false));
        let Disposition::Bind(mut child) = child else {
            return;
        };
        Processor::entry(self, cx, &mut child, EntryValue::new(None, false, value));
        self.close_frame(cx, Some(&mut *frame), child, None);
        self.read_in(Some(frame), cx.span());
    }

    fn close_scalar(
        &mut self,
        cx: &mut Cx<'_>,
        parent: Option<&mut BindFrame>,
        frame: &mut BindFrame,
    ) {
        let Some(parent) = parent else {
            return;
        };
        let bind = self.child_bind(parent, frame.name);
        let Some(bind) = bind else {
            return;
        };
        match frame.scalar.take() {
            Some((value, span)) => self.take(cx, parent, bind, value, span),
            None => {
                let node = self.name(parent.name);
                let child = self.name(frame.name);
                let what = if self.admits_compact(parent, frame.name) {
                    format!("{child} (expected property {child}=VALUE or child {child} VALUE)")
                } else {
                    format!("{child} (expected child {child} VALUE)")
                };
                self.diagnose(cx, MISSING_FIELD, frame.span, &[node, &what]);
            }
        }
    }

    /// What becomes of a node as it opens. One skipped is refused, or stands
    /// where the reading can not say what it is.
    fn open_node(
        &mut self,
        cx: &mut Cx<'_>,
        mut parent: Option<&mut BindFrame>,
        node: NodeStart<'s>,
    ) -> Disposition<BindFrame> {
        if self.tables.sensitive {
            if let Some(frame) = parent.as_deref_mut()
                && !frame.tainted
                && self.withheld_before(frame, cx.span())
            {
                frame.tainted = true;
                self.taint_line(frame.span.end);
            }
            // What is commented out is not read either: entries before the
            // block, or a node.
            let start = cx.span().start;
            let text = self.text;
            let between = text.get(self.read_to as usize..start as usize);
            let mut between = between.unwrap_or_default();
            if let Some(frame) = parent.as_deref_mut()
                && !std::mem::replace(&mut frame.begun, true)
            {
                let (header, block) = commented_entries(between);
                // Without a block it is what follows the node before.
                if let Some(block) = block {
                    between = block;
                }
                if (block.is_some() || header.last().is_some_and(|last| last.block))
                    && self.passes_over_withheld(frame, &header)
                {
                    frame.tainted = true;
                    self.taint_line(start);
                }
            }
            let commented = comments_out(between);
            if (std::mem::take(&mut self.unended) || commented) && self.goes_on(start) {
                self.taint_line(start);
            }
            self.read_to = self.read_to.max(cx.span().end);
        }
        self.read_in(parent.as_deref(), cx.span());
        if self.masked {
            self.untold.place(cx.source(), cx.span().start, 0);
            let scope = parent.as_deref().and_then(|frame| frame.scope);
            if self.def.names.get(&node.name).is_none() && !self.near_child(scope, &node.name) {
                self.untold.words(&node.name);
            }
            if let Some(frame) = parent.as_deref_mut() {
                frame.mixed = true;
            }
        }
        // A raw-bound node's children are its text, never bound: each is
        // passed over, numbered as binding it would number it.
        if parent
            .as_ref()
            .is_some_and(|frame| frame.raw_open.is_some())
        {
            if parent.is_some_and(|frame| self.holds_raw_secret(frame)) {
                self.taint_line(cx.span().end);
                self.unended = true;
            }
            return Disposition::Pass;
        }
        // A node inside a leaf's block answers for itself.
        if let Some(frame) = parent.as_deref_mut() {
            frame.leaf_block = None;
        }
        let span = cx.span();
        let mark = self.errors;
        let def = self.def;
        let owner_label = parent.as_ref().map_or(DOCUMENT_ROOT, |p| self.name(p.name));
        // Only a node that binds becomes the sibling the next one is
        // compared against.
        let previous = match parent.as_deref_mut() {
            Some(frame) => frame.last_child.take(),
            None => self.root_last.take(),
        };
        let scope = match parent.as_ref() {
            Some(frame) => frame.scope,
            None => Some(self.window.unwrap_or(def.bindings.root_scope())),
        };
        let around = Around {
            owner: owner_label,
            previous,
            scope,
            within: (parent.as_deref())
                .filter(|frame| frame.declared())
                .map(|frame| frame.owner),
        };
        let end = span.end as usize;
        let bare = |text: &str| {
            text.get(..end)
                .is_some_and(|text| !text.ends_with(['"', '#']))
        };
        if bare(self.text) {
            self.comment_in_word(cx, end);
        }
        if parent.is_none() && self.root_name.is_none() {
            self.root_name = Some(node.name.to_string());
            self.title_pending = true;
        } else {
            self.title_pending = false;
        }
        if parent.is_none() && self.unselected {
            return Disposition::Skip;
        }
        if parent.is_none() && !self.profile_reported {
            // A schema that declares profiles must have exactly one
            // selected from invocation context — never from document
            // content. A name that selected nothing reports itself; no
            // selection at all reports the missing one.
            self.profile_reported = true;
            self.unselected = true;
            let named = self.profile_named.as_deref().unwrap_or("(none)");
            let shown = format!("profile {named}");
            let values = [shown.as_str(), &def.name];
            let declared = def.profiles.iter().map(|held| self.name(held.name));
            let declared = declared.collect::<Vec<_>>().join(", ");
            let message = if declared.is_empty() {
                "the schema has no profiles: leave the name out".to_owned()
            } else if self.profile_named.is_some() {
                format!("the profiles are {declared}")
            } else {
                format!(
                    "none was named, and none is the default or matches this path; the profiles are {declared}"
                )
            };
            let at = self.locator.locate(span).start;
            let note = Label::new(Some(self.path.clone()), span, message)
                .with_position(at.line, at.column);
            self.diagnose_labeled(cx, PROFILE_NOT_SELECTED, span, &values, vec![note]);
            return Disposition::Skip;
        }
        // An undeclared child of a node declaring value-from-path is its
        // structured payload: the child block form. It opens through no
        // declaration of its own, and no scope is consulted for it.
        let payload_parent = parent.as_deref().and_then(|frame| {
            let owner = frame.owner;
            (frame.declared() && self.tables.decls[owner.index()].path_value.is_some())
                .then_some(owner)
        });
        let in_case = |scope: &Scope, name: Sym| {
            let case = parent.as_deref().and_then(|frame| self.frame_case(frame));
            case.is_some_and(|case| scope.case_child(name, case).is_some())
        };
        if let Some(owner) = payload_parent
            && parent
                .as_deref()
                .and_then(|frame| frame.scope)
                .and_then(|scope| def.bindings.scope(scope))
                .and_then(|scope| {
                    def.names
                        .get(&node.name)
                        .filter(|sym| scope.child(*sym).is_some() || in_case(scope, *sym))
                })
                .is_none()
        {
            let name = def.names.get(&node.name).unwrap_or_else(|| {
                parent
                    .as_deref()
                    .expect("a payload child has a parent")
                    .name
            });
            let enclosing = parent.as_deref().and_then(|frame| frame.enclosing());
            // The path that says whether the payload is withheld may not
            // be read yet.
            let hidden = self.subjects_withhold(owner);
            return Disposition::Bind(BindFrame::new(Opened {
                name,
                node: cx.node(),
                yields: false,
                parent: enclosing,
                hidden,
                veiled: hidden,
                owner,
                kind: Kind::Payload,
                scope: None,
                state: None,
                span,
                width: 0,
                mark,
            }));
        }
        let (Some(sym), Some(scope_id)) = (def.names.get(&node.name), scope) else {
            let near = self.unknown(cx, span, &node.name, around);
            if let Some(parent) = parent {
                Self::misspelt(parent, Meant::Child(near));
            }
            return Disposition::Skip;
        };
        let Some(scope) = def.bindings.scope(scope_id) else {
            return Disposition::Skip;
        };
        if self.undecided(scope_id, parent.as_deref(), sym) {
            return Disposition::Skip;
        }
        let admitted = match parent.as_deref_mut() {
            Some(frame) => match frame.state.as_mut() {
                Some(state) => scope.rules.admit(state, sym),
                None => Ok(()),
            },
            None if self.window.is_some() => Ok(()),
            None => scope.rules.admit(&mut self.root, sym),
        };
        if let Err(violation) = admitted {
            if parent.is_none() {
                self.order_broken |= matches!(
                    violation,
                    Violation::FirstNotAllowed { .. } | Violation::NotFollowing { .. }
                );
            }
            let told = parent
                .as_deref()
                .and_then(|frame| self.group_told(frame, &violation));
            let near = self.violation(cx, span, &violation, told, around);
            if let Some(parent) = parent {
                Self::misspelt(parent, Meant::Child(near));
            }
            return Disposition::Skip;
        }
        let parent_owner = parent.as_ref().map(|p| p.owner);
        // A child no common binding admits may be one a case of the
        // parent declares: the header's dispatch has resolved by the time
        // children arrive, and only the matched case's plan admits it.
        let case_plan = match (scope.child(sym), parent.as_deref()) {
            (None, Some(frame)) => self
                .frame_case(frame)
                .and_then(|at| scope.case_child(sym, at)),
            _ => None,
        };
        let (kind, owner, inner) = match (scope.child(sym).or(case_plan), parent_owner) {
            (Some(ChildPlan::Declared { decl, key }), _) => (
                Kind::Declared { decl, key },
                decl,
                def.bindings.decl_scope(decl),
            ),
            (Some(ChildPlan::Nested(inner)), Some(owner)) => (Kind::Nested, owner, Some(inner)),
            (Some(ChildPlan::Scalar), Some(owner)) => (Kind::Scalar, owner, None),
            _ => {
                let near = self.unknown(cx, span, &node.name, around);
                if let Some(parent) = parent {
                    Self::misspelt(parent, Meant::Child(near));
                }
                return Disposition::Skip;
            }
        };
        // Dispatch consults the active profile as part of position: a
        // declaration no profile on the active chain owns, or a root the
        // profile's effective roots do not allow, is rejected as unbound.
        if let Kind::Declared { decl, .. } = kind {
            let declared = def.bindings.get(decl);
            if declared.is_some_and(|d| d.profile.is_some_and(|p| !self.profile_chain.contains(&p)))
                || (parent.is_none()
                    && self.window.is_none()
                    && self.profile_roots.as_ref().is_some_and(|roots| {
                        declared
                            .and_then(|d| d.ty)
                            .is_none_or(|ty| !roots.contains(&ty))
                    }))
            {
                let near = self.unknown(cx, span, &node.name, around);
                if let Some(parent) = parent {
                    Self::misspelt(parent, Meant::Child(near));
                }
                return Disposition::Skip;
            }
        }
        // Under a demand, a node nothing demanded can come from is
        // admitted and counted where it stands, then passed over, its
        // nodes numbered so every later node keeps its number.
        if let Kind::Declared { decl, .. } = kind
            && self
                .skips
                .as_ref()
                .is_some_and(|skips| skips.get(decl.index()).copied().unwrap_or(false))
        {
            if self.tables.sensitive {
                self.taint_line(span.end);
                self.unended = true;
            }
            return Disposition::Pass;
        }
        if node.annotated {
            self.diagnose(
                cx,
                UNBOUND_ENTRY,
                span,
                &["the type annotation", &node.name],
            );
        }
        let width = match kind {
            Kind::Declared { decl, .. } => self.tables.decls[decl.index()].fields.len(),
            Kind::Nested | Kind::Scalar | Kind::Payload => 0,
        };
        let state = inner
            .and_then(|id| def.bindings.scope(id))
            .map(|scope| scope.rules.start());
        let yields = match kind {
            Kind::Declared { decl, .. } => yields_item(def, decl),
            Kind::Nested | Kind::Scalar | Kind::Payload => false,
        };
        let enclosing = match parent.as_deref() {
            Some(frame) => frame.enclosing(),
            None => self.window_parent,
        };
        // What a node yields as an item of its own is shown as that item.
        let hidden = !yields
            && parent.as_deref().is_some_and(|frame| {
                frame.hidden
                    || frame.table(self.tables).is_some_and(|table| {
                        let mut fed = table.children.iter().filter(|(name, _)| *name == sym);
                        fed.any(|(_, bind)| self.withholds(frame.owner, bind.field))
                    })
            });
        let veiled = !yields
            && parent.as_deref().is_some_and(|frame| {
                frame.veiled || kind == Kind::Nested && self.feeds_withheld(frame.owner, sym)
            });
        let bound = Some(Sibling {
            name: sym,
            span,
            scope: inner,
        });
        match parent {
            Some(frame) => frame.last_child = bound,
            None => self.root_last = bound,
        }
        Disposition::Bind(BindFrame::new(Opened {
            name: sym,
            node: cx.node(),
            yields,
            parent: enclosing,
            hidden,
            veiled,
            owner,
            kind,
            scope: inner,
            state,
            span,
            width,
            mark,
        }))
    }
}

impl<'s> Processor for Binder<'_, 's> {
    type Node = NodeStart<'s>;
    type Entry = EntryValue<'s>;
    type Frame = BindFrame;

    fn open(
        &mut self,
        cx: &mut Cx<'_>,
        parent: Option<&mut BindFrame>,
        node: NodeStart<'s>,
    ) -> Disposition<BindFrame> {
        let span = cx.span();
        let mut opened = self.open_node(cx, parent, node);
        if let Disposition::Bind(frame) = &mut opened {
            frame.tainted = self.masked;
            frame.mixed = self.masked;
        }
        // What a node passed over holds is not read, and may be a secret.
        if matches!(opened, Disposition::Skip) && self.tables.sensitive {
            self.taint_line(span.end);
            self.unended = true;
        }
        if matches!(opened, Disposition::Skip) && self.holds_more(span) {
            self.unjudged.passed += 1;
        }
        opened
    }

    fn entry(&mut self, cx: &mut Cx<'_>, frame: &mut BindFrame, entry: EntryValue<'s>) {
        let span = cx.span();
        if self.tables.sensitive {
            let text = self.text;
            let between = text.get(self.read_to as usize..span.start as usize);
            let entries = commented_entries(between.unwrap_or_default()).0;
            if self.passes_over_withheld(frame, &entries) {
                frame.tainted = true;
                self.taint_line(span.start);
            }
        }
        self.read_in(Some(frame), span);
        if self.title_pending && entry.name.is_none() {
            self.title_pending = false;
            if let Value::String(title) = &entry.value {
                self.root_title = Some(title.clone());
            }
        }
        // The span of a property ends with its value; that of an argument
        // goes on over what may stand between two entries.
        let start = past_annotation(self.text, span.start as usize);
        let end = match (&entry.name, &entry.value) {
            (Some(_), _) => span.end as usize,
            (None, Value::String(text)) => {
                quoted_end(self.text, start).unwrap_or(start + text.len())
            }
            // A number or a keyword ends where no word goes on.
            (None, _) => {
                let rest = self.text.get(start..).unwrap_or_default();
                let word =
                    |ch: char| !matches!(ch, '/' | ';' | '{' | '}' | '\\') && !ch.is_whitespace();
                start + rest.find(|ch| !word(ch)).unwrap_or(rest.len())
            }
        };
        self.read_to = self.read_to.max(u32::try_from(end).unwrap_or(span.end));
        let bare = |held: &str| match &entry.value {
            Value::String(text) => held
                .get(..end)
                .is_some_and(|held| held.ends_with(&**text) && !held.ends_with(['"', '#'])),
            _ => true,
        };
        if self.text.as_bytes().get(end) == Some(&b'/') && bare(self.text) {
            self.comment_in_word(cx, end);
        }
        if self.tables.sensitive {
            self.taint(frame, &entry, span);
        }
        if self.masked {
            frame.mixed = true;
            self.keep_untold(cx.source(), frame, &entry, span);
        }
        let node = self.name(frame.name);
        if entry.annotated {
            let what = match &entry.name {
                Some(_) if self.veiled || self.masked => {
                    format!("the type annotation of property {UNNAMED}")
                }
                Some(name) => format!("the type annotation of property {name}"),
                None => format!("the type annotation of argument {}", frame.args),
            };
            self.diagnose(cx, UNBOUND_ENTRY, span, &[&what, node]);
        }
        let Some(name) = entry.name else {
            let at = frame.args;
            frame.args = frame.args.saturating_add(1);
            if frame.kind == Kind::Scalar && at == 0 {
                frame.scalar = Some((entry.value, span));
                return;
            }
            if let Kind::Declared { key: Some(key), .. } = frame.kind
                && at == key
            {
                match entry.value {
                    Value::String(text) => frame.key = Some((text, span)),
                    other => {
                        let what = format!("the key of {node}");
                        let found = self.quoted(&other);
                        self.diagnose(cx, VALUE_TYPE, span, &[&what, "String", &found]);
                        frame.key_rejected = true;
                    }
                }
                return;
            }
            match frame.table(self.tables).and_then(|table| table.arg(at)) {
                Some(bind) => {
                    // What follows a waiting argument waits too: a list
                    // gathers its arguments in their order.
                    if self.parks(frame, bind) || !frame.parked.is_empty() {
                        let what = format!("argument {at}");
                        let table = frame.table(self.tables);
                        let binds = table.map(|table| table.args_at(at).collect());
                        frame.parked.push(Parked {
                            binds: binds.unwrap_or_default(),
                            child: None,
                            value: entry.value,
                            span,
                            what,
                        });
                        return;
                    }
                    self.take(cx, frame, bind, entry.value, span);
                }
                None => {
                    // A node with a dependent or path-typed value binding
                    // keeps its remaining arguments as its payload.
                    if frame.declared() && frame.payload.len() < MAX_PAYLOAD && {
                        let info = &self.tables.decls[frame.owner.index()];
                        info.dependent.is_some() || info.path_value.is_some()
                    } {
                        frame.payload.push((entry.value, span));
                        return;
                    }
                    let meant = self.meant_label(frame, span, &entry.value);
                    let first = !std::mem::replace(&mut frame.overfull, true);
                    if !first && meant.is_none() {
                        return;
                    }
                    let what = format!("argument {at}");
                    let words = first && meant.is_none() && self.splits_a_text(span, at);
                    let words = words.then(|| {
                        let message = "a text of several words is written in double quotes";
                        self.labelled(span, message.to_owned())
                    });
                    let notes = meant.into_iter().chain(words).collect();
                    self.diagnose_labeled(cx, UNBOUND_ENTRY, span, &[&what, node], notes);
                }
            }
            return;
        };
        if frame.kind == Kind::Payload {
            // A raw payload child of a path-typed value node: its
            // properties compose the structured payload.
            let owned = name.to_string();
            if frame.structured.iter().any(|(held, _, _)| *held == owned) {
                let hidden = self.veiled || self.masked;
                let key = if hidden { UNNAMED } else { owned.as_str() };
                self.diagnose(cx, DUPLICATE_KEY, span, &[key, "path-value payload"]);
                return;
            }
            frame.structured.push((owned, entry.value, span));
            return;
        }
        let sym = self.def.names.get(&name);
        if let Some(sym) = sym
            && frame.props.contains(&sym)
        {
            self.diagnose(cx, DUPLICATE_PROPERTY, span, &[&name]);
            return;
        }
        let bind = sym.and_then(|sym| frame.table(self.tables)?.prop(sym));
        match (sym, bind) {
            (Some(sym), Some(bind)) => {
                frame.props.push(sym);
                if self.parks(frame, bind) {
                    let what = format!("property {name}");
                    let table = frame.table(self.tables);
                    let binds = table.map(|table| table.props_named(sym).collect());
                    let spelt = !self.compact_cases(frame, sym).is_empty();
                    frame.parked.push(Parked {
                        binds: binds.unwrap_or_default(),
                        child: spelt.then_some(sym),
                        value: entry.value,
                        span,
                        what,
                    });
                    return;
                }
                self.take(cx, frame, bind, entry.value, span);
            }
            (Some(sym), None) if self.admits_compact(frame, sym) => {
                frame.props.push(sym);
                self.compact_child(cx, frame, name, entry.value);
            }
            (Some(sym), None) if frame.declared() && !self.compact_cases(frame, sym).is_empty() => {
                frame.props.push(sym);
                frame.parked.push(Parked {
                    binds: Vec::new(),
                    child: Some(sym),
                    value: entry.value,
                    span,
                    what: format!("property {name}"),
                });
            }
            _ if self.veiled
                || frame.declared()
                    && self.tables.decls[frame.owner.index()].path_value.is_some()
                    && self.subjects_withhold(frame.owner) =>
            {
                let what = format!("property {UNNAMED}");
                self.diagnose(cx, UNBOUND_ENTRY, span, &[&what, node]);
            }
            _ => {
                let compact = frame
                    .scope
                    .and_then(|scope| self.def.bindings.scope(scope))
                    .map(|scope| scope.compact.as_slice())
                    .unwrap_or_default();
                let bound: Vec<&str> = frame
                    .table(self.tables)
                    .map_or(&[][..], |table| table.props.as_slice())
                    .iter()
                    .map(|(sym, _)| *sym)
                    .chain(compact.iter().copied())
                    .map(|sym| self.name(sym))
                    .collect();
                let child_form = self.child_form_label(frame.scope, span, &name);
                let spelt = child_form.as_ref().and(self.def.names.get(&name));
                let meant = meant_names(&name, &bound);
                let near = self.meant_note(frame, &meant);
                let near = near.map(|message| self.labelled(span, message));
                // One that only starts as a name does may be a value that does.
                let told = is_near(&name, bound.iter().copied());
                let mut notes: Vec<Label> = child_form.into_iter().collect();
                let named = !self.masked || told || !notes.is_empty();
                notes.extend(near);
                let what = format!("property {}", if named { &*name } else { UNNAMED });
                if !named {
                    notes.push(self.labelled(span, PART_OF_VALUE.to_owned()));
                    if meant.is_empty() {
                        let taken = properties_note(&bound);
                        notes.extend(taken.map(|message| self.labelled(span, message)));
                    }
                }
                self.diagnose_labeled(cx, UNBOUND_ENTRY, span, &[&what, node], notes);
                let meant = meant.iter().filter_map(|name| self.def.names.get(name));
                let meant: Vec<Sym> = meant.collect();
                Self::misspelt(
                    frame,
                    match spelt {
                        Some(child) => Meant::Child(vec![child]),
                        None => Meant::Property(meant),
                    },
                );
            }
        }
    }

    fn header(
        &mut self,
        cx: &mut Cx<'_>,
        frame: &mut BindFrame,
        has_children: bool,
        children: &mut HeaderEffects<'_>,
    ) {
        self.settle_case(cx, frame);
        if has_children && !self.admits_block(frame) {
            frame.leaf_block = Some(cx.span());
        }
        let Kind::Declared { decl, .. } = frame.kind else {
            return;
        };
        if has_children && self.tables.decls[decl.index()].raw.is_some() {
            frame.raw_open = Some(cx.span().end);
        }
        let def = self.def;
        let Some(plan) = def.plan.node(decl).filter(|_| has_children) else {
            return;
        };
        let effects = self.effects(
            cx,
            frame,
            &plan.children_effects,
            ContextTarget::Children,
            FieldView::Header,
        );
        for effect in self.typed(cx, effects, plan.children_effects.replace, frame.span) {
            children.push(effect);
        }
    }

    fn close(
        &mut self,
        cx: &mut Cx<'_>,
        parent: Option<&mut BindFrame>,
        mut frame: BindFrame,
        following: &mut FollowingEffects<'_>,
    ) -> Completion {
        self.read_whole(&frame);
        if let Some(open) = frame.raw_open.take() {
            self.raw(cx, &mut frame, open);
        }
        if let Some(block) = frame.leaf_block.take() {
            let node = self.name(frame.name);
            self.diagnose(cx, UNBOUND_ENTRY, block, &["the children block", node]);
        }
        self.close_frame(cx, parent, frame, Some(following))
    }

    fn finish(&mut self, cx: &mut Cx<'_>) {
        self.left = Some(cx.context().snapshot_values());
        if self.window.is_some() || self.unselected {
            return;
        }
        let def = self.def;
        if let Some(scope) = def.bindings.scope(def.bindings.root_scope()) {
            let span = cx.span();
            for violation in scope.rules.complete(&self.root) {
                if self.order_broken && violation == Violation::FirstMissing {
                    continue;
                }
                let around = Around {
                    owner: DOCUMENT_ROOT,
                    previous: None,
                    scope: None,
                    within: None,
                };
                self.violation(cx, span, &violation, None, around);
            }
        }
    }

    fn refused(&mut self) -> Vec<Identity> {
        std::mem::take(&mut self.refused)
    }

    fn unjudged(&self) -> Unjudged {
        self.unjudged
    }
}

/// Whether a text of the type holds references.
fn reads_text(def: &Definition, ty: &TypeExpr) -> bool {
    match ty {
        TypeExpr::Optional(inner) | TypeExpr::Nullable(inner) | TypeExpr::List(inner) => {
            reads_text(def, inner)
        }
        TypeExpr::Map(_, value) | TypeExpr::OrderedMap(_, value) => reads_text(def, value),
        TypeExpr::Named(name) => {
            let decl = def.types.lookup(*name).and_then(|id| def.types.get(id));
            matches!(decl.map(|decl| &decl.kind), Some(TypeKind::String(string)) if !string.references.is_empty())
        }
        _ => false,
    }
}

/// Whether a value is a reference or holds one.
fn refers(value: &Value) -> bool {
    match value {
        Value::Reference(_) => true,
        Value::List(items) => items.iter().any(refers),
        Value::Map(entries) => entries
            .iter()
            .any(|entry| entry.reference.is_some() || refers(&entry.value)),
        _ => false,
    }
}

/// The text the context slot `slot` holds in effect.
fn text_in<'c>(cx: &'c Cx<'_>, slot: SlotId) -> Option<&'c str> {
    match &cx.context().get(slot)?.value {
        Value::String(text) => Some(text.as_str()),
        _ => None,
    }
}

/// Whether `name` is near one of `known`, and long enough that this says
/// something: such a name is told where nothing else is.
fn is_near<'a>(name: &str, known: impl IntoIterator<Item = &'a str>) -> bool {
    name.chars().count() > SHORT_NAME && !nearest_names(name, known).is_empty()
}

/// The names of the properties and children `sources` read, added to `names`.
fn source_names(sources: &[Source], names: &mut Vec<Sym>) {
    for source in sources {
        match source {
            Source::Property(name) => names.push(*name),
            Source::Child { name, sources, .. } | Source::Children { name, sources, .. } => {
                names.push(*name);
                source_names(sources, names);
            }
            Source::Entries { node, .. } => names.push(*node),
            _ => {}
        }
    }
}

/// The field a path names, through the objects it passes.
struct PathField<'d> {
    def: &'d Definition,
    ty: TypeExpr,
    /// What the output policy leaves of the field's value, unless it hands
    /// it over.
    withheld: Option<OutputPolicy>,
    /// Whether no message may quote the value, whatever the policy.
    conceal: bool,
}

/// The meta-schema's type of the path a schema is used by.
const USE_PATH: &str = "UsePath";

/// Where the document spells each of the `count` values a field gathered
/// as `trace` tells: `None` for one something else supplied.
pub(super) fn written_at(trace: &Trace, count: usize) -> Vec<Option<ByteSpan>> {
    let records = trace.origins();
    let literal = |origin: &Origin| match origin {
        Origin::Literal { location } => {
            let span = location.span;
            Some(ByteSpan::new(span.start.offset, span.end.offset))
        }
        _ => None,
    };
    let mut root = records.first();
    let mut expanded = false;
    // An expansion's entries follow those the node was given.
    if let Some(Origin::Derived {
        operation: Derivation::Expansion,
        inputs,
        ..
    }) = root
    {
        root = inputs
            .first()
            .and_then(|input| records.get(input.0 as usize));
        expanded = true;
    }
    let mut written: Vec<Option<ByteSpan>> = match root {
        Some(Origin::Derived {
            operation: Derivation::Merge,
            inputs,
            ..
        }) => inputs
            .iter()
            .map(|input| records.get(input.0 as usize).and_then(literal))
            .collect(),
        // One supply is every value of a field it alone filled, and the
        // first of those an expansion went on from.
        Some(origin) if expanded => vec![literal(origin)],
        Some(origin) => vec![literal(origin); count],
        None => Vec::new(),
    };
    written.resize(count, None);
    written
}

/// The type an object constraint belongs to, and the severity and the
/// author's own message its breach reports.
#[derive(Clone, Copy)]
struct RuleOf<'a, 'd> {
    ty: &'a Chosen<'d>,
    severity: Severity,
    message: Option<&'a str>,
    /// When it applies, after a space; nothing where it always does.
    when: &'a str,
}

impl RuleOf<'_, '_> {
    /// The constraint as a diagnostic names it.
    fn named(&self, constraint: &str) -> String {
        format!("{constraint} of {}{}", self.ty.shown, self.when)
    }
}

/// What of a field a constraint refuses: the number, the text, or the
/// part of it that is found.
#[derive(Clone, Copy)]
struct Refused<'a> {
    of: &'a str,
    text: &'a str,
    /// How long the text is.
    count: Option<u64>,
}

/// An ordinal key's text: a string as written, a reference as the
/// segment it composes into an identity, so the same target keys one
/// counter however it is spelled.
fn ordinal_key(value: Value) -> Option<String> {
    match value {
        Value::String(text) => Some(text),
        Value::Reference(reference) => Some(reference_segment(&reference)),
        _ => None,
    }
}

/// A reference's identity segment: explicit qualifiers, else the context
/// namespace, then its parsed name parts, dot-joined. Parts, not the
/// spelling, so codec punctuation never leaks into identities.
fn reference_segment(reference: &Reference) -> String {
    let context = if reference.qualifiers.is_empty() {
        reference.context.as_deref()
    } else {
        None
    };
    reference
        .qualifiers
        .iter()
        .map(|(_, value)| value.as_str())
        .chain(context)
        .chain(reference.name.0.iter().map(String::as_str))
        .collect::<Vec<_>>()
        .join(".")
}

/// The member names of the enum a type expression names, through any
/// optional or nullable wrapping.
/// The members an unknown-member refusal lists when no near miss is
/// found: all of them up to a bound, then how many more there are.
fn members_note(members: &[&str]) -> Option<String> {
    const SHOWN: usize = 24;
    match members.len() {
        0 => None,
        n if n <= SHOWN => Some(format!("the members are {}", members.join(", "))),
        n => Some(format!(
            "the members include {} and {} more",
            members[..SHOWN].join(", "),
            n - SHOWN
        )),
    }
}

fn enum_members<'d>(def: &'d Definition, ty: &TypeExpr) -> Vec<&'d str> {
    let mut ty = ty;
    while let TypeExpr::Optional(inner) | TypeExpr::Nullable(inner) = ty {
        ty = inner;
    }
    let decl = match ty {
        TypeExpr::Named(name) => def.types.lookup(*name).and_then(|id| def.types.get(id)),
        // A used schema's enum names its own members.
        TypeExpr::Foreign(namespace, name) => def
            .foreign_type(*namespace, *name)
            .and_then(|(foreign, id)| foreign.types.get(id)),
        _ => return Vec::new(),
    };
    match decl {
        Some(decl) => match &decl.kind {
            TypeKind::Enum(enumeration) => enumeration
                .members
                .iter()
                .map(|member| member.name.as_str())
                .collect(),
            _ => Vec::new(),
        },
        None => Vec::new(),
    }
}

/// Whether a declared node's role yields an item of its own: every role
/// but a context control, whose result is its effects.
fn yields_item(def: &Definition, decl: NodeDeclId) -> bool {
    def.bindings
        .get(decl)
        .and_then(|d| d.role)
        .is_some_and(|role| role != Role::ContextControl)
}

/// Whether a field of a node declared so may be read from the nodes around
/// it.
fn reads_around(def: &Definition, decl: NodeDeclId) -> bool {
    let decl = def.bindings.get(decl);
    let own = decl.into_iter().flat_map(|decl| &decl.fields);
    let cases = decl.into_iter().flat_map(|decl| &decl.cases);
    let mut fields = own.chain(cases.flat_map(|case| &case.fields));
    fields.any(|field| {
        let mut sources = field.sources.iter();
        sources.any(|source| matches!(source, Source::Ordinal { .. } | Source::Parent { .. }))
    })
}

/// Where the `node`th node of `text`, in document order, is dispatched:
/// its parent's children scope, or the document's root scope, with the
/// index of the nearest enclosing node whose role yields an item.
/// `None` when the text holds fewer nodes, the node sits where nothing
/// binds or where a case of the node around it admits it, or a field of
/// it is read from what stands around it: a field of the node it is
/// written in, or its place among its siblings.
pub(crate) fn dispatch_scope(
    def: &Definition,
    text: &str,
    node: u32,
) -> Option<(ScopeId, Option<u32>)> {
    let mut parser = Parser::new(text);
    // Each open node's children scope and the enclosing item node its
    // children belong under.
    let mut open: Vec<(Option<ScopeId>, Option<u32>)> = Vec::new();
    let mut seen: u32 = 0;
    while let Ok(Some(event)) = parser.next_event() {
        match event.item {
            Event::Node { name, .. } => {
                let (parent, enclosing) = match open.last() {
                    Some(open) => *open,
                    None => (Some(def.bindings.root_scope()), None),
                };
                let plan = parent
                    .zip(def.names.get(&name))
                    .and_then(|(scope, sym)| def.bindings.child(scope, sym));
                if seen == node {
                    return match plan {
                        // What a case of the node around it admits.
                        None => None,
                        Some(ChildPlan::Declared { decl, .. }) if reads_around(def, decl) => None,
                        Some(_) => parent.map(|scope| (scope, enclosing)),
                    };
                }
                let inner = plan.and_then(|plan| match plan {
                    ChildPlan::Declared { decl, .. } => def.bindings.decl_scope(decl),
                    ChildPlan::Nested(inner) => Some(inner),
                    ChildPlan::Scalar => None,
                });
                let yields = matches!(
                    plan,
                    Some(ChildPlan::Declared { decl, .. }) if yields_item(def, decl)
                );
                open.push((inner, if yields { Some(seen) } else { enclosing }));
                seen = seen.saturating_add(1);
            }
            Event::End => {
                open.pop();
            }
            _ => {}
        }
    }
    None
}

/// The admission an active selection composes: every active profile
/// with every profile it extends, and the union of their effective
/// roots — `None`, every declared root, when any active profile admits
/// every root or none is active.
fn active_profiles(def: &Definition, members: &[Sym]) -> (Vec<Sym>, Option<Vec<Sym>>) {
    let mut chain: Vec<Sym> = Vec::new();
    let mut roots: Option<Vec<Sym>> = (!members.is_empty()).then(Vec::new);
    for member in members {
        for profile in def.profile_chain(*member) {
            if !chain.contains(&profile.name) {
                chain.push(profile.name);
            }
        }
        roots = match (roots, def.effective_roots(*member)) {
            (Some(mut union), Some(own)) => {
                for root in own {
                    if !union.contains(&root) {
                        union.push(root);
                    }
                }
                Some(union)
            }
            _ => None,
        };
    }
    (chain, roots)
}

/// Give the owner's `field` the empty list the node at `span` was written
/// to hold, where nothing else fills it, or carry that up when `target` is
/// a nested part of the owner.
fn gathered_none(target: &mut BindFrame, field: usize, span: ByteSpan) {
    if !target.declared() {
        target.empty.push((field, span));
        return;
    }
    let slot = &mut target.fields[field];
    if slot.is_none() {
        *slot = Some(Supplied::new(Value::List(Vec::new()), span));
    }
}

/// What asking the value resolver for one absent field came to.
enum Resolution {
    /// No resolver is registered, or the field's fallback is not
    /// computed: the field stays absent.
    NotAsked,
    /// The resolver supplied a value that decoded as the field's type,
    /// with the origin it records.
    Resolved(Value, Trace),
    /// The resolver declined, or its value failed the field's type; the
    /// failure is reported already.
    Failed,
}

/// The knobs a binding session applies beyond its definition: the
/// profile the invocation named, one explicit output policy, and the
/// installed context handlers.
struct Knobs<'a> {
    profile: Option<&'a str>,
    /// A selection the reading already resolved; when absent, the
    /// session selects for its own path as an entry document.
    selection: Option<ProfileSelection>,
    output_policy: Option<OutputPolicy>,
    handlers: Handlers,
}

impl Knobs<'_> {
    fn plain() -> Self {
        Self {
            profile: None,
            selection: None,
            output_policy: None,
            handlers: Handlers::new(),
        }
    }
}

/// A binding session over one data document: parse events, structural
/// match, typed binding, and a `BoundItem` stream. A parse failure or a
/// session limit ends the stream with its diagnostic as the last item.
pub struct BindingSession<'d, 's> {
    session: Session<ParseEvents<'s>, Binder<'d, 's>>,
    /// Diagnostics the source-context application produced before the
    /// stream began, yielded ahead of every bound item.
    pending: Vec<BoundItem>,
    ended: bool,
    stopped: bool,
}

impl<'d, 's> BindingSession<'d, 's> {
    /// Bind `text`, read from `path`, against `def` as source `source`.
    pub fn new(def: &'d Definition, source: SourceId, path: &str, text: &'s str) -> Self {
        let context = Context::new(def.plan.context.layout.clone());
        Self::with_context(def, source, path, text, context)
    }

    /// Bind starting from `context`, such as an import's projection of
    /// its caller's context.
    pub fn with_context(
        def: &'d Definition,
        source: SourceId,
        path: &str,
        text: &'s str,
        context: Context,
    ) -> Self {
        Self::with_context_and_policy(def, source, path, text, context, None)
    }

    /// Bind starting from `context` and applying one explicit output
    /// policy to every sensitive field.
    pub fn with_context_and_policy(
        def: &'d Definition,
        source: SourceId,
        path: &str,
        text: &'s str,
        context: Context,
        output_policy: Option<OutputPolicy>,
    ) -> Self {
        Self::with_all(
            def,
            source,
            path,
            text,
            context,
            Knobs {
                output_policy,
                ..Knobs::plain()
            },
        )
    }

    /// Bind starting from `context` and applying the profile the
    /// invocation named. `None` against a definition that declares
    /// profiles fails closed (`KDLITH-SCH011`).
    pub fn with_context_and_profile(
        def: &'d Definition,
        source: SourceId,
        path: &str,
        text: &'s str,
        context: Context,
        profile: Option<&str>,
    ) -> Self {
        Self::with_all(
            def,
            source,
            path,
            text,
            context,
            Knobs {
                profile,
                ..Knobs::plain()
            },
        )
    }

    /// Bind applying one explicit output policy to every sensitive
    /// field; `None` redacts a secret and emits a reference.
    pub fn with_policy(
        def: &'d Definition,
        source: SourceId,
        path: &str,
        text: &'s str,
        output_policy: OutputPolicy,
    ) -> Self {
        Self::with_context_and_policy(
            def,
            source,
            path,
            text,
            Context::new(def.plan.context.layout.clone()),
            Some(output_policy),
        )
    }

    /// Bind starting from `context` under a profile selection the
    /// reading resolved once for the document's entry, with the context
    /// handlers the reading processor installed: a handler effect
    /// executes at its declared timing through `handlers`, and one the
    /// registry lacks fails at its site.
    pub fn with_handlers(
        def: &'d Definition,
        source: SourceId,
        path: &str,
        text: &'s str,
        context: Context,
        selection: ProfileSelection,
        handlers: Handlers,
    ) -> Self {
        Self::with_all(
            def,
            source,
            path,
            text,
            context,
            Knobs {
                selection: Some(selection),
                handlers,
                ..Knobs::plain()
            },
        )
    }

    /// Every binding-session knob at once.
    fn with_all(
        def: &'d Definition,
        source: SourceId,
        path: &str,
        text: &'s str,
        mut context: Context,
        knobs: Knobs<'_>,
    ) -> Self {
        let events = ParseEvents::new(Parser::new(text), text, path);
        let selection = knobs
            .selection
            .unwrap_or_else(|| def.select_profile(knobs.profile, &[], path));
        let mut binder =
            Binder::with_selection(def, source, path, text, &selection, knobs.output_policy);
        binder.handlers = knobs.handlers;
        // Source-context values apply before the document's first
        // semantic node — before the stream begins — under their declared
        // mode, with failures surfacing as the stream's first items.
        let (_, records) = crate::source_context::apply(def, &mut context, path);
        let pending = records
            .into_iter()
            .map(|record| BoundItem::Diagnostic(Box::new(record)))
            .collect();
        Self {
            session: Session::with_context(source, events, binder, context),
            pending,
            ended: false,
            stopped: false,
        }
    }

    /// Bind only the `node`th node of `text` in document order, with its
    /// subtree, starting from a restored `context` and dispatched in
    /// `scope`, its parent's scope. Source-context values are not
    /// applied again: the restored context already holds them. The node
    /// keeps the source id and node index it had in its whole document.
    pub(crate) fn restored(
        def: &'d Definition,
        (source, path, text): (SourceId, &str, &'s str),
        context: Context,
        selection: &ProfileSelection,
        handlers: Handlers,
        (node, scope, enclosing): (u32, ScopeId, Option<u32>),
    ) -> Self {
        let events = ParseEvents::new(Parser::new(text), text, path).windowed(node);
        let mut binder = Binder::with_selection(def, source, path, text, selection, None);
        binder.handlers = handlers;
        binder.window = Some(scope);
        binder.window_parent = enclosing.map(|index| NodeId::new(source, index));
        Self {
            session: Session::with_context(source, events, binder, context).starting_at(node),
            pending: Vec::new(),
            ended: false,
            stopped: false,
        }
    }

    /// The session applying one explicit output policy to every
    /// sensitive field; `None` keeps each sensitivity's fail-closed
    /// default. Set before the first item is taken.
    #[must_use]
    pub fn under_policy(mut self, output_policy: Option<OutputPolicy>) -> Self {
        self.session.processor_mut().output_policy = output_policy;
        self
    }

    /// The session skipping, where they open, the nodes of every node
    /// declaration `skips` marks: a reading's demand, as
    /// [`crate::ReadOptions::with_demand`] derives it. Set before the
    /// first item is taken.
    #[must_use]
    pub(crate) fn skipping(mut self, skips: Option<std::sync::Arc<[bool]>>) -> Self {
        self.session.processor_mut().skips = skips;
        self
    }

    /// The session keeping where each value of a node within an item was
    /// written, when `keep` asks for it. Set before the first item is
    /// taken.
    #[must_use]
    pub(crate) fn keeping_sites(mut self, keep: bool) -> Self {
        self.session.processor_mut().value_sites = keep;
        self
    }

    /// The session adding to `untold` what no message may tell. Set before
    /// the first item is taken.
    #[must_use]
    pub(crate) fn telling_not(mut self, untold: Untold) -> Self {
        self.session.processor_mut().untold = untold;
        self
    }

    /// The session leaving the raw text of every withheld field in `kept`.
    /// Set before the first item is taken.
    #[must_use]
    pub(crate) fn leaving_raw(mut self, kept: Option<WithheldRaw>) -> Self {
        self.session.processor_mut().withheld_raw = kept;
        self
    }

    /// The session resolving absent computed-default fields through the
    /// value resolver the consuming program registered; `None` leaves
    /// them absent. Set before the first item is taken.
    #[must_use]
    pub fn with_resolver(mut self, resolver: Option<SharedResolver>) -> Self {
        self.session.processor_mut().resolver = resolver;
        self
    }

    /// The context as the latest item left it: at an import request, the
    /// context of the import site.
    pub fn context(&self) -> &Context {
        self.session.context()
    }

    /// The next bound item. `Ok(None)` ends the stream; an `Err` is a
    /// broken event-source or context contract, never a document error.
    pub fn next_item(&mut self) -> Result<Option<BoundItem>, SessionError> {
        if self.ended {
            return Ok(None);
        }
        if let Some(item) = self.pending.first().cloned() {
            self.pending.remove(0);
            return Ok(Some(item));
        }
        loop {
            match self.session.next_item() {
                Ok(Some(item)) => {
                    // The binder emits only bound items.
                    if let Ok(item) = BoundItem::try_from(item) {
                        return Ok(Some(item));
                    }
                }
                Ok(None) => {
                    self.ended = true;
                    return Ok(None);
                }
                Err(error) => {
                    let Some(record) = error.diagnostic() else {
                        return Err(error);
                    };
                    self.ended = true;
                    self.stopped = true;
                    return Ok(Some(BoundItem::Diagnostic(Box::new(record.clone()))));
                }
            }
        }
    }

    /// The name of the document's first root node, once it has opened.
    pub fn root_name(&self) -> Option<&str> {
        self.session.processor().root_name()
    }

    /// Whether the document's first root node declares the meta-schema.
    pub fn meta_root(&self) -> bool {
        self.session.processor().meta_root()
    }

    /// Whether binding put any field to the registered value resolver,
    /// whether or not it resolved: such a result depends on values
    /// outside the document, its context, and its schema.
    pub fn consulted_resolver(&self) -> bool {
        self.session.processor().consulted
    }

    /// The fingerprint of the non-secret values the resolver supplied,
    /// in resolution order, or `None` when it supplied a value for a
    /// `secret` field: a result carrying a resolved secret has no
    /// cacheable identity.
    pub fn resolved_fingerprint(&self) -> Option<u64> {
        let binder = self.session.processor();
        (!binder.resolved_secret).then(|| binder.resolved.fingerprint())
    }

    /// Whether the document failed: an error diagnostic was emitted, or
    /// the stream stopped early.
    pub fn failed(&self) -> bool {
        self.stopped || !self.pending.is_empty() || self.session.processor().errors() > 0
    }

    /// The context the document's root level left once its stream ended;
    /// for a stream that stopped early, the context as it stopped.
    pub(crate) fn left_context(&self) -> Vec<Option<SlotValue>> {
        self.session
            .processor()
            .left
            .clone()
            .unwrap_or_else(|| self.context().snapshot_values())
    }
}

/// A sequence's steps as a note reads them, each with what it admits
/// beyond exactly one.
fn ordered(names: &Names, steps: &[SequenceStep]) -> String {
    let step = |step: &SequenceStep| {
        let spelled: Vec<&str> = step
            .alternatives
            .iter()
            .map(|a| names.resolve(*a))
            .collect();
        let count = match (step.min, step.max) {
            (1, Some(1)) => String::new(),
            (0, Some(1)) => " (optional)".to_owned(),
            (0, None) => " (any number)".to_owned(),
            (min, None) => format!(" ({min} or more)"),
            (min, Some(max)) if min == max => format!(" ({min})"),
            (min, Some(max)) => format!(" ({min} to {max})"),
        };
        format!("{}{count}", spelled.join(" or "))
    };
    steps.iter().map(step).collect::<Vec<_>>().join(", then ")
}

/// An object type a case selected, with the schema declaring it: this
/// one's own, or one it uses.
struct Chosen<'d> {
    def: &'d Definition,
    object: &'d ObjectType,
    /// The type as this schema writes it.
    shown: String,
}

impl<'d> Chosen<'d> {
    fn of(def: &'d Definition, ty: &TypeExpr) -> Option<Self> {
        let (used, object) = crate::withhold::object_of(def, ty)?;
        let shown = ty.render(&def.names);
        Some(Self {
            def: used,
            object,
            shown,
        })
    }

    fn name(&self, sym: Sym) -> &'d str {
        self.def.names.resolve(sym)
    }

    /// The field of this name, the names of two schemas being compared as
    /// texts.
    fn field(&self, name: &str) -> Option<&'d FieldDef> {
        let sym = self.def.names.get(name)?;
        self.object.fields.iter().find(|field| field.name == sym)
    }

    fn decoder(&self) -> &'d Decoder {
        &self.def.runtime.get(self.def).decoder
    }
}

/// A value a field takes that no document wrote as it stands.
enum Known {
    /// Still to be read as the field's type.
    Read(Value),
    /// Of the type a case selects already.
    Made(Value),
}

impl Known {
    fn into_value(self) -> Value {
        match self {
            Self::Read(value) | Self::Made(value) => value,
        }
    }
}

/// The part of a bound value that is not of the type, with the type it
/// should have: an element of a list, a key or a value of a map, else
/// the value itself.
fn standing_out<'d, 'v>(
    def: &'d Definition,
    ty: &'d TypeExpr,
    value: &'v Value,
) -> Option<(&'d TypeExpr, Cow<'v, Value>)> {
    let decoder = &def.runtime.get(def).decoder;
    if decoder.stands(&def.types, &def.names, ty, value) {
        return None;
    }
    let within = match (present(ty), value) {
        (TypeExpr::List(inner), Value::List(items)) => {
            items.iter().find_map(|item| standing_out(def, inner, item))
        }
        (TypeExpr::Map(key, inner) | TypeExpr::OrderedMap(key, inner), Value::Map(entries)) => {
            entry_out(def, key, inner, entries)
        }
        (TypeExpr::Named(name), Value::Map(entries)) => {
            let decl = (def.types.lookup(*name)).and_then(|id| def.types.get(id));
            match decl.map(|decl| &decl.kind) {
                Some(TypeKind::Map(map)) => entry_out(def, &map.key, &map.value, entries),
                _ => None,
            }
        }
        _ => None,
    };
    Some(within.unwrap_or((ty, Cow::Borrowed(value))))
}

/// The first key or value of a map that is not of its type.
fn entry_out<'d, 'v>(
    def: &'d Definition,
    key: &'d TypeExpr,
    inner: &'d TypeExpr,
    entries: &'v [Entry],
) -> Option<(&'d TypeExpr, Cow<'v, Value>)> {
    entries.iter().find_map(|entry| {
        let held = entry.key_value();
        let off = standing_out(def, key, &held);
        let off = off.map(|(ty, value)| (ty, Cow::Owned(value.into_owned())));
        off.or_else(|| standing_out(def, inner, &entry.value))
    })
}

/// The values a node holds: its own fields', in their order, and those a
/// case-selected type's fallbacks supply for fields the node has not.
#[derive(Clone, Copy)]
struct Held<'v> {
    own: &'v [Option<Value>],
    extras: &'v [(&'v str, Value)],
}

impl<'v> Held<'v> {
    fn new(own: &'v [Option<Value>], extras: &'v [(&'v str, Value)]) -> Self {
        Self { own, extras }
    }
}

/// The most node names a note lists.
const LISTED: usize = 12;

/// The names of `admitted` that `given` was likely meant to be: those near
/// it, else the one it writes out or cuts short, as `argument` does `arg`.
fn meant_names(given: &str, admitted: &[&str]) -> Vec<String> {
    let near = nearest_names(given, admitted.iter().copied());
    if !near.is_empty() {
        return near;
    }
    let longer = |long: &str, short: &str| {
        short.chars().count() >= SHORT_NAME && long.len() > short.len() && long.starts_with(short)
    };
    let mut meant: Vec<&str> = (admitted.iter().copied())
        .filter(|name| longer(given, name) || longer(name, given))
        .collect();
    meant.sort_unstable();
    meant.dedup();
    match meant.as_slice() {
        [one] => vec![(*one).to_owned()],
        _ => Vec::new(),
    }
}

/// What to say of a property whose name is not shown.
const PART_OF_VALUE: &str = "its name is not shown, as it may be a part of a withheld value \
                             written without quotes: write such a value in quotes";

/// What to say of a value that is not shown for where it stands alone.
const VALUE_OF_VALUE: &str = "it is not shown, as it may be a part of a withheld value written \
                              without quotes: write such a value in quotes";

/// A note naming the properties a node takes, where they are few.
fn properties_note(names: &[&str]) -> Option<String> {
    let mut names = names.to_vec();
    names.sort_unstable();
    names.dedup();
    match names.as_slice() {
        [] => None,
        [one] => Some(format!("the one property here is {one}")),
        some if some.len() <= LISTED => {
            Some(format!("the properties here are {}", some.join(", ")))
        }
        _ => None,
    }
}

/// What opens the comment `text` starts with, if it starts with one.
fn comment_opener(text: &str) -> Option<&'static str> {
    ["//", "/*"]
        .into_iter()
        .find(|opener| text.starts_with(opener))
}

/// A note naming the nodes a scope admits, the first of them where they
/// are many.
fn admitted_note(names: &[&str]) -> Option<String> {
    let mut names = names.to_vec();
    names.sort_unstable();
    names.dedup();
    match names.as_slice() {
        [] => None,
        [one] => Some(format!("the one node admitted here is {one}")),
        some if some.len() <= LISTED => {
            Some(format!("the nodes admitted here are {}", some.join(", ")))
        }
        many => Some(format!(
            "{} nodes are admitted here, among them {}",
            many.len(),
            many[..LISTED].join(", ")
        )),
    }
}

/// The element type of a list type, optional or nullable too.
fn list_of(ty: &TypeExpr) -> Option<&TypeExpr> {
    match ty {
        TypeExpr::Optional(inner) | TypeExpr::Nullable(inner) => list_of(inner),
        TypeExpr::List(inner) => Some(inner),
        _ => None,
    }
}

/// The type a reference field's declarations have, by the field's declared
/// type, never by a reference's identity domain: a composed identity's
/// domain names no type.
fn declared_target(field: &FieldInfo) -> Option<Sym> {
    match (&field.reference, &field.ty) {
        (Some(decl), _) => Some(decl.target),
        (None, Some(TypeExpr::Ref(inner))) => match inner.as_ref() {
            TypeExpr::Named(target) => Some(*target),
            _ => None,
        },
        _ => None,
    }
}
