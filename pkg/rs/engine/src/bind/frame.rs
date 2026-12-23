//! The binding state of one open node, kept on the session's bounded
//! frame stack until the node closes.

use std::collections::{BTreeMap, HashSet};

use kdlith_diagnostic::ByteSpan;
use kdlith_model::{Entry, NodeId, Trace, Value, Within};

use crate::bindings::{NodeDeclId, ScopeId};
use crate::names::Sym;
use crate::structure::ScopeState;

use super::tables::{Bind, Table, Tables};
use super::written_at;

/// The node bound last among one open scope's children: the sibling an
/// unknown node written after it is compared against.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Sibling {
    pub(crate) name: Sym,
    pub(crate) span: ByteSpan,
    /// The scope admitting the sibling's own children.
    pub(crate) scope: Option<ScopeId>,
}

/// What a name nothing knows was likely meant to be, the nearest first, in
/// the form it was written in: a node may take a property and a child of
/// one name.
#[derive(Debug)]
pub(crate) enum Meant {
    Property(Vec<Sym>),
    Child(Vec<Sym>),
}

impl Meant {
    pub(crate) fn names(&self) -> &[Sym] {
        match self {
            Self::Property(names) | Self::Child(names) => names,
        }
    }
}

/// How an open node binds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    /// Through its own declaration; `key` is the argument an entries
    /// envelope consumes as the map key.
    Declared { decl: NodeDeclId, key: Option<u64> },
    /// Through the nested sources of the owner's fields.
    Nested,
    /// As exactly one positional value of an owner field.
    Scalar,
    /// As the structured payload of a path-typed value node: an
    /// undeclared child whose properties compose the payload map.
    Payload,
}

/// A value supplied to a field, with the span it came from and the
/// spans of every later supply a collection gathered into it.
#[derive(Clone, Debug)]
pub(crate) struct Supplied {
    pub(crate) value: Value,
    pub(crate) span: ByteSpan,
    pub(crate) more: Vec<ByteSpan>,
    /// The keys a large map holds.
    pub(crate) keys: HashSet<String>,
}

impl Supplied {
    pub(crate) fn new(value: Value, span: ByteSpan) -> Self {
        Self {
            value,
            span,
            more: Vec::new(),
            keys: HashSet::new(),
        }
    }

    /// Whether the value is a list of nothing.
    pub(crate) fn is_empty(&self) -> bool {
        matches!(&self.value, Value::List(items) if items.is_empty())
    }
}

/// Whether `entries` hold `key` already. The keys of a map large enough
/// to be slow to search are kept in `keys`, and `key` among them.
pub(crate) fn repeats(entries: &[Entry], keys: &mut HashSet<String>, key: &str) -> bool {
    /// The largest map searched entry by entry.
    const SEARCHED: usize = 32;
    if entries.len() < SEARCHED {
        return entries.iter().any(|held| held.key == key);
    }
    if keys.is_empty() {
        keys.extend(entries.iter().map(|held| held.key.clone()));
    }
    !keys.insert(key.to_owned())
}

/// A supply on its way up to the declared node owning the field.
pub(crate) type Carried = (Bind, Value, ByteSpan);

/// A supply that waits for its node's case.
#[derive(Debug)]
pub(crate) struct Parked {
    /// What each case makes of it.
    pub(crate) binds: Vec<Bind>,
    /// The child some case lets this property spell.
    pub(crate) child: Option<Sym>,
    pub(crate) value: Value,
    pub(crate) span: ByteSpan,
    /// How a message names it.
    pub(crate) what: String,
}

/// One open node's binding state.
#[derive(Debug)]
pub struct BindFrame {
    pub(crate) name: Sym,
    pub(crate) node: NodeId,
    /// Whether the node's role yields an item of its own.
    pub(crate) yields: bool,
    /// The nearest enclosing node whose role yields an item; `None` at
    /// the document's root level.
    pub(crate) parent: Option<NodeId>,
    /// The node is part of a value the output policy withholds.
    pub(crate) hidden: bool,
    /// A withheld value is read from within the node, beside others: a
    /// name no binding knows may be that value.
    pub(crate) veiled: bool,
    /// The declaration whose fields this node's syntax supplies.
    pub(crate) owner: NodeDeclId,
    pub(crate) kind: Kind,
    /// The scope admitting this node's children; `None` admits none.
    pub(crate) scope: Option<ScopeId>,
    pub(crate) state: Option<ScopeState>,
    pub(crate) span: ByteSpan,
    /// Where the last entry ends, and whether its value is withheld or
    /// may be, as no binding takes it.
    pub(crate) tail: Option<(u32, bool)>,
    /// Whether a value that is or may be part of a withheld one was read in
    /// the node without quotes: all that follows in it may be the rest.
    pub(crate) tainted: bool,
    /// Whether anything that may be the rest of such a value was read in
    /// the node, or within it: what the node holds may be that.
    pub(crate) mixed: bool,
    /// The fields of such a node that stood before that value, which a
    /// message the schema's author wrote may tell.
    pub(crate) clear: Vec<usize>,
    /// Whether the node is tainted only as its payload may be withheld,
    /// which the case it turns out to be decides.
    pub(crate) by_payload: bool,
    /// What was read since then, not to be told where the payload is not.
    pub(crate) waiting: Vec<(ByteSpan, String)>,
    /// For each unknown name within the node, those it was likely meant to
    /// be: what one of them would have filled is not also missing.
    pub(crate) misspelt: Vec<Meant>,
    /// The arguments still to come, once that was asked: from the entry it
    /// was asked at on, as [`kdlith_parse::arguments_ahead`] tells them.
    pub(crate) ahead: Option<Option<Vec<(usize, bool)>>>,
    /// Positional arguments seen so far.
    pub(crate) args: u64,
    pub(crate) props: Vec<Sym>,
    /// Whether an argument past the last bound one was reported; those
    /// after it say nothing new.
    pub(crate) overfull: bool,
    /// Declared nodes: the owner's fields, by field position.
    pub(crate) fields: Vec<Option<Supplied>>,
    /// Nested and scalar nodes: supplies carried up to the owner.
    pub(crate) carried: Vec<Carried>,
    /// Nested nodes: the owner fields whose list was written with nothing
    /// in it.
    pub(crate) empty: Vec<(usize, ByteSpan)>,
    /// Owner fields whose supplied value was rejected, so the field is
    /// not also reported missing.
    pub(crate) rejected: Vec<usize>,
    /// Which owner fields closing the node has come to, kept only where an
    /// ordinal asks for the value of its key field.
    pub(crate) settled: Vec<bool>,
    /// The entries-envelope key, once argument `key` arrives.
    pub(crate) key: Option<(String, ByteSpan)>,
    /// The key argument arrived but was rejected, so it is not also
    /// reported missing.
    pub(crate) key_rejected: bool,
    /// A scalar node's single value.
    pub(crate) scalar: Option<(Value, ByteSpan)>,
    /// The case that matched, or none, once the node's header is read.
    pub(crate) case: Option<Option<usize>>,
    /// The case the resolved values select, once those are known: a value
    /// nothing wrote selects one too, where no case binds anything.
    pub(crate) selected: Option<Option<usize>>,
    /// Supplies to case-gated fields, parked until the node's case
    /// dispatch resolves them: the value, its span, and what it spells.
    pub(crate) parked: Vec<Parked>,
    /// A declared node's dependent payload: the positional arguments no
    /// binding consumes, kept with their spans for the value block.
    pub(crate) payload: Vec<(Value, ByteSpan)>,
    /// A path-typed value node's structured payload: the properties its
    /// raw payload children carry, composed against the resolved field's
    /// object type when the node closes.
    pub(crate) structured: Vec<(String, Value, ByteSpan)>,
    /// The binder's error count when the node opened.
    pub(crate) mark: u64,
    /// Errors of descendants that are processing items of their own.
    pub(crate) excluded: u64,
    /// How each resolved field value came to be, by field position,
    /// once the node's fields are finished.
    pub(crate) traces: Vec<Trace>,
    /// The child bound last, while no later child has opened.
    pub(crate) last_child: Option<Sibling>,
    /// A raw-bound node's open children block: the offset just after
    /// its `{`, where the raw text starts.
    pub(crate) raw_open: Option<u32>,
    /// Whether a node of its block was read.
    pub(crate) begun: bool,
    /// The children block of a node that admits no child, while no node
    /// has opened inside it: reported when the node closes.
    pub(crate) leaf_block: Option<ByteSpan>,
    /// The identities and text references bound within the node, on
    /// their way to the item they stand in.
    pub(crate) within: Option<Box<Within>>,
    /// The same of the nodes within it, by the field each feeds, until
    /// the type it binds as says which are withheld.
    pub(crate) handed: Vec<(usize, Box<Within>)>,
    /// Where the texts of the node's fields were read, by the start of
    /// the value or entry each came with, where that says more than the
    /// value does.
    pub(crate) texts: BTreeMap<u32, TextSite>,
}

/// Where and under what a value that may hold references was read.
#[derive(Clone, Debug, Default)]
pub(crate) struct TextSite {
    /// The key of an entry, spelled apart from the entry's node.
    pub(crate) key: Option<ByteSpan>,
    /// The qualifier in effect at the value, by the reference type that
    /// takes it.
    pub(crate) qualifiers: Vec<(Sym, String)>,
}

/// What a new frame is made of.
pub(crate) struct Opened {
    pub(crate) name: Sym,
    pub(crate) node: NodeId,
    pub(crate) yields: bool,
    pub(crate) parent: Option<NodeId>,
    pub(crate) hidden: bool,
    pub(crate) veiled: bool,
    pub(crate) owner: NodeDeclId,
    pub(crate) kind: Kind,
    pub(crate) scope: Option<ScopeId>,
    pub(crate) state: Option<ScopeState>,
    pub(crate) span: ByteSpan,
    pub(crate) width: usize,
    pub(crate) mark: u64,
}

impl BindFrame {
    /// Where the value of the field at `at` was written, else the node.
    pub(crate) fn written_at(&self, at: usize) -> ByteSpan {
        let trace = self.traces.get(at).filter(|trace| !trace.is_empty());
        let written = trace.and_then(|trace| written_at(trace, 1).first().copied().flatten());
        written.unwrap_or(self.span)
    }

    /// Where element `of` of the `count` a list field holds was written,
    /// else the node.
    pub(crate) fn element_at(&self, at: usize, (of, count): (usize, usize)) -> ByteSpan {
        let trace = self.traces.get(at).filter(|trace| !trace.is_empty());
        let written = trace.and_then(|trace| written_at(trace, count).get(of).copied().flatten());
        written.unwrap_or(self.span)
    }

    pub(crate) fn new(opened: Opened) -> Self {
        let mut fields = Vec::new();
        fields.resize_with(opened.width, || None);
        Self {
            name: opened.name,
            node: opened.node,
            yields: opened.yields,
            parent: opened.parent,
            hidden: opened.hidden,
            veiled: opened.veiled,
            owner: opened.owner,
            kind: opened.kind,
            scope: opened.scope,
            state: opened.state,
            span: opened.span,
            tail: None,
            tainted: false,
            mixed: false,
            clear: Vec::new(),
            by_payload: false,
            waiting: Vec::new(),
            misspelt: Vec::new(),
            ahead: None,
            args: 0,
            props: Vec::new(),
            overfull: false,
            fields,
            carried: Vec::new(),
            empty: Vec::new(),
            rejected: Vec::new(),
            settled: Vec::new(),
            key: None,
            key_rejected: false,
            scalar: None,
            case: None,
            selected: None,
            parked: Vec::new(),
            payload: Vec::new(),
            structured: Vec::new(),
            mark: opened.mark,
            excluded: 0,
            traces: Vec::new(),
            last_child: None,
            raw_open: None,
            begun: false,
            leaf_block: None,
            within: None,
            handed: Vec::new(),
            texts: BTreeMap::new(),
        }
    }

    /// The table mapping this node's syntax to owner fields.
    pub(crate) fn table<'t>(&self, tables: &'t Tables) -> Option<&'t Table> {
        tables.scopes.get(self.scope?.index())?.as_ref()
    }

    pub(crate) fn declared(&self) -> bool {
        matches!(self.kind, Kind::Declared { .. })
    }

    /// The enclosing item node a child of this node belongs under.
    pub(crate) fn enclosing(&self) -> Option<NodeId> {
        if self.yields {
            Some(self.node)
        } else {
            self.parent
        }
    }
}
