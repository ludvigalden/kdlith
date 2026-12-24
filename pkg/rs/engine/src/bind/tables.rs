//! Binding tables, built once per definition from its compiled catalogs:
//! per node declaration, the logical fields a bound node produces; per
//! scope, the field each argument, property, and child supplies.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::OnceLock;

use kdlith_model::Value;
use kdlith_runtime::SlotId;

use crate::bindings::{
    CaseRule, ChildPlan, ContextPolicy, DependentBinding, Effect, FieldBinding, NodeDecl,
    NodeDeclId, PathValueBinding, Role, ScopeId, SetFrom, Source,
};
use crate::definition::{Definition, ReferenceDecl};
use crate::names::Sym;
use crate::plan::DeferredBinding;
use crate::types::{DefaultSpec, Sensitivity, TypeExpr, TypeKind};

/// How a supply lands in its field.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Mode {
    /// The field holds one value; a second supply collides.
    Single,
    /// The field collects values into a list, in document order.
    Append,
    /// The field collects keyed entries; a repeated key is rejected.
    Keyed,
}

/// The field of the owning declaration a piece of syntax supplies.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Bind {
    pub(crate) field: usize,
    pub(crate) mode: Mode,
    /// The case whose match admits it, where a case declares it.
    pub(crate) case: Option<usize>,
}

/// A field read from a context slot.
#[derive(Clone, Copy, Debug)]
pub(crate) struct ContextBind {
    pub(crate) slot: SlotId,
    pub(crate) name: Sym,
    pub(crate) policy: Option<ContextPolicy>,
}

/// What an unsupplied, non-optional collection field defaults to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Collect {
    No,
    List,
    Map,
}

/// One logical field of a declaration's bound value.
#[derive(Clone, Debug)]
pub(crate) struct FieldInfo {
    pub(crate) name: Sym,
    /// The cases whose match admits this field, when case-level bindings
    /// declare it: the field binds only under them.
    pub(crate) cases: Vec<usize>,
    /// The field as each of several such cases binds it, with that case's
    /// context slot, derivation, expansions and qualifier.
    pub(crate) variants: Vec<(usize, FieldInfo)>,
    pub(crate) ty: Option<TypeExpr>,
    pub(crate) required: bool,
    pub(crate) collect: Collect,
    pub(crate) fallback: Option<Value>,
    /// A computed fallback's declared dependencies: the descriptor the
    /// registered value resolver receives when the field is absent.
    /// The engine never computes it.
    pub(crate) computed: Option<Vec<String>>,
    pub(crate) context: Option<ContextBind>,
    /// The sensitivity the field's declaration tags it with, enforced
    /// by the output policy.
    pub(crate) sensitivity: Option<Sensitivity>,
    /// The sensitivities the types the node's cases select give the
    /// field of that name: a diagnostic quotes no value one of them
    /// withholds, as it may precede the choice.
    pub(crate) cased: Vec<Sensitivity>,
    /// The declaration-group expansions splicing into this field's
    /// collection, as (target, member) pairs.
    pub(crate) expand: Vec<(Sym, Sym)>,
    /// The declared reference type the field is typed by, whose codec
    /// parses its spelling.
    pub(crate) reference: Option<ReferenceDecl>,
    /// The context slot an unqualified reference the field holds takes
    /// its qualifier from, when the field binding or its reference type
    /// names one; `None` defers to the definition's default slot.
    pub(crate) qualify: Option<SlotId>,
    /// How the field derives its value when nothing else supplies it.
    pub(crate) derived: Option<Derived>,
}

impl FieldInfo {
    /// Whether the field binds under the matched `case`.
    pub(crate) fn admitted(&self, case: Option<usize>) -> bool {
        self.cases.is_empty() || case.is_some_and(|case| self.cases.contains(&case))
    }

    /// The field as `case` binds it.
    pub(crate) fn under(&self, case: Option<usize>) -> &Self {
        let mut variants = self.variants.iter();
        variants
            .find(|(held, _)| Some(*held) == case)
            .map_or(self, |(_, variant)| variant)
    }
}

/// How a field derives its value when nothing else supplies it.
#[derive(Clone, Debug)]
pub(crate) enum Derived {
    /// The node's 1-based ordinal among its same-named siblings under
    /// the same parent node, spelled "<key>.<ordinal>" through the key
    /// field's value, or the bare ordinal when no key is named.
    Ordinal { key: Option<Sym> },
    /// The value the immediately enclosing node bound in the named field
    /// of its own header.
    Parent { field: Sym },
}

/// Everything the binder needs about one node declaration.
#[derive(Clone, Debug)]
pub(crate) struct DeclInfo {
    pub(crate) fields: Vec<FieldInfo>,
    pub(crate) type_name: String,
    /// How a declaration's item composes its identity.
    pub(crate) identity: IdentityBind,
    /// The node registers its identity without being a declaration.
    pub(crate) registers: bool,
    /// The fields of an import's path (argument 0), its projected slots
    /// (`project`), its repeat policy (`repeated`), and its `as=`
    /// namespace (`namespace`).
    pub(crate) path: Option<usize>,
    pub(crate) project: Option<usize>,
    pub(crate) repeated: Option<usize>,
    pub(crate) namespace: Option<usize>,
    /// The fields of a contribution's layer and application scope, which
    /// the preserved record carries as its metadata.
    pub(crate) layer: Option<usize>,
    pub(crate) scope: Option<usize>,
    /// Fields holding `ref<T>` or declared reference type values, which
    /// keep the item provisional.
    pub(crate) references: Vec<usize>,
    pub(crate) provisional: bool,
    /// The case dispatch selecting the type a node binds as.
    pub(crate) cases: Vec<CaseRule>,
    pub(crate) otherwise: Option<TypeExpr>,
    /// The dependent payload binding, when the node declares one.
    pub(crate) dependent: Option<DependentBinding>,
    /// The path-typed payload binding, when the node declares one.
    pub(crate) path_value: Option<PathValueBinding>,
    /// The raw subtree binding, when the node declares one.
    pub(crate) raw: Option<RawBind>,
}

/// A raw subtree binding as the binder supplies it: the field the text
/// of the node's children block fills, and the use namespace and
/// profile the value carries.
#[derive(Clone, Debug)]
pub(crate) struct RawBind {
    pub(crate) bind: Bind,
    pub(crate) schema: Option<String>,
    pub(crate) profile: Option<String>,
}

/// How a declaration composes its identity.
#[derive(Clone, Debug)]
pub(crate) enum IdentityBind {
    /// No identity block: the domain is the declaration's type and the
    /// name is argument 0's field, when one binds it.
    Fallback(Option<usize>),
    /// An identity block: its domain, and every field it composes, in
    /// order, with the field's position when the node declares it.
    Composed {
        domain: String,
        fields: Vec<(Sym, Option<usize>)>,
    },
}

/// The syntax of one scope's owner: which owner field each argument,
/// property, and whole or keyed child supplies.
#[derive(Clone, Debug)]
pub(crate) struct Table {
    /// The binds of each position: cases that each read the same argument
    /// into a field of their own contribute one bind apiece.
    pub(crate) args: Vec<Vec<Bind>>,
    pub(crate) rest: Vec<Bind>,
    pub(crate) props: Vec<(Sym, Bind)>,
    pub(crate) children: Vec<(Sym, Bind)>,
    /// The one field everything in the scope is gathered into, where it
    /// is: a node that holds nothing gives it an empty list.
    pub(crate) gathers: Option<usize>,
}

impl Table {
    pub(crate) fn arg(&self, at: u64) -> Option<Bind> {
        let at = usize::try_from(at).ok()?;
        let bind = self.args.get(at).and_then(|binds| binds.last());
        bind.or(self.rest.last()).copied()
    }

    /// Every bind of the argument at `at`.
    pub(crate) fn args_at(&self, at: u64) -> impl Iterator<Item = Bind> + '_ {
        let binds = usize::try_from(at).ok().and_then(|at| self.args.get(at));
        binds.into_iter().flatten().chain(&self.rest).copied()
    }

    /// Every bind of a property name.
    pub(crate) fn props_named(&self, name: Sym) -> impl Iterator<Item = Bind> + '_ {
        let named = self.props.iter().filter(move |(held, _)| *held == name);
        named.map(|(_, bind)| *bind)
    }

    pub(crate) fn prop(&self, name: Sym) -> Option<Bind> {
        self.props.iter().find(|(n, _)| *n == name).map(|(_, b)| *b)
    }

    /// Every bind of a child name, in binding order: cases that each
    /// consume the same child contribute one bind apiece.
    pub(crate) fn children_named(&self, name: Sym) -> impl Iterator<Item = Bind> + '_ {
        self.children
            .iter()
            .filter(move |(n, _)| *n == name)
            .map(|(_, b)| *b)
    }
}

/// The tables of one definition: decl infos by declaration, tables by
/// scope (the root scope has none; its nodes supply nothing).
pub(crate) struct Tables {
    pub(crate) decls: Vec<DeclInfo>,
    pub(crate) scopes: Vec<Option<Table>>,
    /// Each slot's name, type, declared accumulation operation, and
    /// declared duplicate policy, by slot index.
    pub(crate) slots: Vec<SlotInfo>,
    /// The slot named `namespace`: the default context a reference whose
    /// qualification may come from context captures where it binds, when
    /// neither its reference type nor its field names another slot
    /// through `qualify-from`.
    pub(crate) namespace: Option<SlotId>,
    /// Each reference type some string type's texts hold, with the slot
    /// its own `qualify-from` names.
    pub(crate) text_references: Vec<(Sym, Option<SlotId>)>,
    /// Whether some object a value may hold has a sensitive field.
    pub(crate) sensitive: bool,
    /// The fields of each declaration whose type may hold such an object:
    /// a text that spells one spells what it withholds.
    /// Told once asked, as the types a value may have are part of the
    /// runtime these tables are built for.
    spelling: OnceLock<Vec<BTreeSet<usize>>>,
}

impl Tables {
    /// Whether the type of a declaration's field may hold a sensitive one.
    pub(crate) fn spells_sensitive(&self, def: &Definition, owner: usize, field: usize) -> bool {
        if !self.sensitive {
            return false;
        }
        let spelling = self.spelling.get_or_init(|| {
            let spells = |info: &FieldInfo| {
                let ty = info.ty.as_ref();
                ty.is_some_and(|ty| crate::withhold::holds(def, ty, &|_| true))
            };
            let decls = self.decls.iter().map(|decl| {
                let fields = decl.fields.iter().enumerate();
                fields.filter(|(_, info)| spells(info)).map(|(at, _)| at)
            });
            decls.map(Iterator::collect).collect()
        });
        spelling[owner].contains(&field)
    }
}

/// The reference types the texts of `def`'s string types hold.
fn text_references(def: &Definition) -> Vec<(Sym, Option<SlotId>)> {
    let mut held: Vec<Sym> = def
        .types
        .iter()
        .filter_map(|(_, decl)| match &decl.kind {
            TypeKind::String(string) => Some(&string.references),
            _ => None,
        })
        .flatten()
        .map(|reference| reference.ty)
        .collect();
    held.sort_unstable();
    held.dedup();
    let slot = |ty: &Sym| {
        let named = def.symbols.reference(*ty)?.qualify_from?;
        def.plan.context.slot(named)
    };
    held.iter().map(|ty| (*ty, slot(ty))).collect()
}

/// One context slot, as the binder sees it.
#[derive(Clone, Debug)]
pub(crate) struct SlotInfo {
    pub(crate) name: Sym,
    pub(crate) ty: TypeExpr,
    pub(crate) accumulate: Option<crate::definition::AccumulateOp>,
    /// How a `merge` accumulation treats a key contributed twice.
    pub(crate) merge_duplicates: crate::definition::MergeDuplicates,
    /// How a plain set reaching the occupied slot is treated.
    pub(crate) duplicates: crate::definition::SlotDuplicates,
    /// The layer order of a layered slot, highest precedence first.
    pub(crate) layers: Vec<String>,
    /// The sensitivities of the fields that set it.
    pub(crate) sensitivities: Vec<Sensitivity>,
}

/// The context slot naming the qualifier source in effect at a position
/// when nothing more specific names one: the default a reference type's
/// or a field's `qualify-from` overrides.
pub(crate) const NAMESPACE_SLOT: &str = "namespace";

/// One binding source, the owner field it supplies and the case that
/// declares it, where one does.
type Use<'d> = (usize, Option<usize>, &'d Source);

pub(crate) fn build(def: &Definition) -> Tables {
    let mut slots: Vec<(SlotId, Sym, TypeExpr)> = def
        .slots
        .iter()
        .filter_map(|slot| {
            Some((
                def.plan.context.slot(slot.name)?,
                slot.name,
                slot.ty.clone(),
            ))
        })
        .collect();
    slots.sort_by_key(|(id, ..)| *id);
    let mut tables = Tables {
        text_references: text_references(def),
        sensitive: crate::withhold::declares_sensitive(def),
        spelling: OnceLock::new(),
        namespace: def
            .names
            .get(NAMESPACE_SLOT)
            .and_then(|name| def.plan.context.slot(name)),
        decls: Vec::with_capacity(def.bindings.len()),
        scopes: vec![None; def.bindings.scopes().len()],
        slots: slots
            .into_iter()
            .map(|(_, name, ty)| {
                let decl = def.slots.iter().find(|slot| slot.name == name);
                SlotInfo {
                    name,
                    ty,
                    accumulate: decl.and_then(|slot| slot.accumulate),
                    // A slot the plan lays out always has a declaration;
                    // were one missing, the fail-closed defaults apply.
                    merge_duplicates: decl.map(|slot| slot.merge_duplicates).unwrap_or_default(),
                    duplicates: decl.map(|slot| slot.duplicates).unwrap_or_default(),
                    layers: decl
                        .map(|slot| {
                            slot.layers
                                .iter()
                                .map(|layer| def.names.resolve(*layer).to_owned())
                                .collect()
                        })
                        .unwrap_or_default(),
                    sensitivities: Vec::new(),
                }
            })
            .collect(),
    };
    for (id, decl) in def.bindings.iter() {
        let info = decl_info(def, id, decl);
        let mut uses = supplies(&info, None, &decl.fields);
        let cases: Vec<Vec<Use<'_>>> = decl
            .cases
            .iter()
            .enumerate()
            .map(|(at, case)| supplies(&info, Some(at), &case.fields))
            .collect();
        uses.extend(cases.iter().flatten().copied());
        mark(&mut tables.slots, decl, &info);
        tables.decls.push(info);
        if let Some(scope) = def.bindings.decl_scope(id) {
            fill(def, &mut tables.scopes, scope, &uses, false);
            // A case-only child is planned per case, so each case's nested
            // sources fill that case's own child scope, never a merge.
            for (case, case_uses) in cases.iter().enumerate() {
                let (_, nested) = table(case_uses, false);
                descend(def, &mut tables.scopes, nested, |name| {
                    def.bindings.scope(scope)?.case_child(name, case)
                });
            }
        }
    }
    tables
}

/// Say of each slot a field of the node sets what the field is.
fn mark(slots: &mut [SlotInfo], decl: &NodeDecl, info: &DeclInfo) {
    let mut give = |slot: Sym, field: Sym| {
        let field = info.fields.iter().find(|held| held.name == field);
        let slot = slots.iter_mut().find(|held| held.name == slot);
        if let (Some(field), Some(slot)) = (field, slot) {
            let said = field.sensitivity.iter().chain(&field.cased);
            slot.sensitivities.extend(said);
        }
    };
    for effect in decl.effects.iter().flat_map(|group| &group.effects) {
        match effect {
            Effect::Set {
                slot,
                from: SetFrom::Field(name),
                ..
            } => give(*slot, *name),
            // What a handler sets is its own to say; it is taken to set
            // the slot of each field's name, as `copy-fields` does.
            Effect::Handler { .. } => {
                for field in &info.fields {
                    give(field.name, field.name);
                }
            }
            _ => {}
        }
    }
}

/// The sources of field bindings, each with the owner field it supplies.
fn supplies<'d>(
    info: &DeclInfo,
    case: Option<usize>,
    bindings: &'d [FieldBinding],
) -> Vec<Use<'d>> {
    let mut uses = Vec::new();
    for binding in bindings {
        let Some(at) = info.fields.iter().position(|f| f.name == binding.name) else {
            continue;
        };
        uses.extend(binding.sources.iter().map(|source| (at, case, source)));
    }
    uses
}

/// Build the table of one scope from the sources that select from it,
/// then the tables of the children its nested sources select from.
fn fill(
    def: &Definition,
    scopes: &mut [Option<Table>],
    scope: ScopeId,
    uses: &[Use<'_>],
    many: bool,
) {
    let (table, nested) = table(uses, many);
    if let Some(at) = scopes.get_mut(scope.index()) {
        *at = Some(table);
    }
    descend(def, scopes, nested, |name| def.bindings.child(scope, name));
}

/// The children a scope's nested sources select from, with whether each
/// repeats and the sources selecting inside it.
type Nested<'d> = BTreeMap<Sym, (bool, Vec<Use<'d>>)>;

/// Fill the table of each nested child the plan lookup gives a scope.
fn descend(
    def: &Definition,
    scopes: &mut [Option<Table>],
    nested: Nested<'_>,
    plan: impl Fn(Sym) -> Option<ChildPlan>,
) {
    for (name, (repeated, inner)) in nested {
        if let Some(ChildPlan::Nested(child)) = plan(name) {
            fill(def, scopes, child, &inner, repeated);
        }
    }
}

/// The one field `uses` all gather a scope's arguments or children into.
fn gathers(uses: &[Use<'_>]) -> Option<usize> {
    let (field, ..) = *uses.first()?;
    let into = |&(at, _, source): &Use<'_>| {
        at == field && matches!(source, Source::Args | Source::Children { .. })
    };
    uses.iter().all(into).then_some(field)
}

/// One scope's table from the sources selecting from it, and the nested
/// sources left for its children.
fn table<'d>(uses: &[Use<'d>], many: bool) -> (Table, Nested<'d>) {
    let single = if many { Mode::Append } else { Mode::Single };
    let mut table = Table {
        args: Vec::new(),
        rest: Vec::new(),
        props: Vec::new(),
        children: Vec::new(),
        gathers: gathers(uses),
    };
    let mut nested: Nested<'d> = BTreeMap::new();
    for &(field, case, source) in uses {
        match source {
            Source::Argument(index) => {
                let Ok(at) = usize::try_from(*index) else {
                    continue;
                };
                if table.args.len() <= at {
                    table.args.resize(at + 1, Vec::new());
                }
                table.args[at].push(Bind {
                    field,
                    mode: single,
 case,
                });
            }
            Source::Args => {
                table.rest.push(Bind {
                    field,
                    mode: Mode::Append,
 case,
                });
            }
            Source::Property(name) => table.props.push((
                *name,
                Bind {
                    field,
                    mode: single,
 case,
                },
            )),
            Source::Child { name, sources, .. } | Source::Children { name, sources, .. } => {
                let repeated = many || matches!(source, Source::Children { .. });
                if sources.is_empty() {
                    let mode = if repeated { Mode::Append } else { Mode::Single };
                    table.children.push((*name, Bind { field, mode, case }));
                } else {
                    let entry = nested.entry(*name).or_insert((repeated, Vec::new()));
                    entry.0 |= repeated;
                    entry.1.extend(sources.iter().map(|inner| (field, case, inner)));
                }
            }
            Source::Entries { node, .. } => table.children.push((
                *node,
                Bind {
                    field,
                    mode: Mode::Keyed,
 case,
                },
            )),
            // Expansion splices at field finalization, not per entry.
            Source::Expand { .. }
            | Source::Context { .. }
            | Source::Ordinal { .. }
            | Source::Parent { .. }
            // A raw binding is supplied when its node closes, never by
            // a piece of syntax.
            | Source::Raw { .. } => {}
        }
    }
    (table, nested)
}

/// Give `info` what `binding` says of the field beside its syntax.
fn supply(def: &Definition, info: &mut FieldInfo, binding: &FieldBinding) {
    if info.required {
        info.collect = collect(&binding.sources);
    }
    for source in &binding.sources {
        match source {
            Source::Context { slot, policy } => {
                if let Some(id) = def.plan.context.slot(*slot) {
                    info.context = Some(ContextBind {
                        slot: id,
                        name: *slot,
                        policy: *policy,
                    });
                }
            }
            Source::Expand { target, member } => {
                info.expand.push((*target, *member));
            }
            Source::Ordinal { key } => {
                if info.derived.is_none() {
                    info.derived = Some(Derived::Ordinal { key: *key });
                }
            }
            Source::Parent { field } if info.derived.is_none() => {
                info.derived = Some(Derived::Parent { field: *field });
            }
            _ => {}
        }
    }
    // The field's own `qualify-from` wins over its reference type's;
    // either displaces the definition's default slot.
    if info.qualify.is_none() {
        let slot = binding
            .qualify_from
            .or(info.reference.as_ref().and_then(|decl| decl.qualify_from));
        if let Some(slot) = slot {
            info.qualify = def.plan.context.slot(slot);
        }
    }
}

pub(crate) fn decl_info(def: &Definition, id: NodeDeclId, decl: &NodeDecl) -> DeclInfo {
    let object = decl
        .ty
        .and_then(|ty| def.types.lookup(ty))
        .and_then(|ty| def.types.get(ty))
        .and_then(|ty| match &ty.kind {
            TypeKind::Object(object) => Some(object),
            _ => None,
        });
    let mut fields: Vec<FieldInfo> = match object {
        Some(object) => object
            .fields
            .iter()
            .map(|field| FieldInfo {
                name: field.name,
                cases: Vec::new(),
                variants: Vec::new(),
                ty: Some(field.ty.clone()),
                required: !optional(&field.ty),
                collect: Collect::No,
                // Only a literal fallback supplies an absent value; a
                // computed default is a descriptor the engine never
                // computes.
                fallback: field.fallback.as_ref().and_then(|d| d.literal().cloned()),
                computed: match &field.fallback {
                    Some(DefaultSpec::Computed { dependencies }) => Some(dependencies.clone()),
                    _ => None,
                },
                context: None,
                sensitivity: field.sensitivity,
                cased: Vec::new(),
                expand: Vec::new(),
                reference: reference_type(def, &field.ty),
                qualify: None,
                derived: None,
            })
            .collect(),
        None => decl
            .fields
            .iter()
            .map(|binding| FieldInfo {
                name: binding.name,
                cases: Vec::new(),
                variants: Vec::new(),
                ty: binding.ty.clone(),
                required: binding.ty.as_ref().is_some_and(|ty| !optional(ty)),
                collect: Collect::No,
                fallback: None,
                computed: None,
                context: None,
                sensitivity: None,
                cased: Vec::new(),
                expand: Vec::new(),
                reference: binding.ty.as_ref().and_then(|ty| reference_type(def, ty)),
                qualify: None,
                derived: None,
            })
            .collect(),
    };
    // A case-level field joins the declaration's field set once, under
    // every case binding its name; its supplies are gated by the case the
    // binding belongs to.
    for (case_at, case) in decl.cases.iter().enumerate() {
        for binding in &case.fields {
            if let Some(at) = fields.iter().position(|info| info.name == binding.name) {
                // A typed node's object supplies the field; it binds only
                // under its cases while no common binding takes it.
                if !decl.fields.iter().any(|common| common.name == binding.name)
                    && !fields[at].cases.contains(&case_at)
                {
                    fields[at].cases.push(case_at);
                }
                continue;
            }
            let from_object = object.and_then(|object| {
                object
                    .fields
                    .iter()
                    .find(|field| field.name == binding.name)
            });
            let info = match from_object {
                Some(field) => FieldInfo {
                    name: field.name,
                    cases: vec![case_at],
                    variants: Vec::new(),
                    ty: Some(field.ty.clone()),
                    required: !optional(&field.ty),
                    collect: Collect::No,
                    fallback: field.fallback.as_ref().and_then(|d| d.literal().cloned()),
                    computed: match &field.fallback {
                        Some(DefaultSpec::Computed { dependencies }) => Some(dependencies.clone()),
                        _ => None,
                    },
                    context: None,
                    sensitivity: field.sensitivity,
                    cased: Vec::new(),
                    expand: Vec::new(),
                    reference: reference_type(def, &field.ty),
                    qualify: None,
                    derived: None,
                },
                None => FieldInfo {
                    name: binding.name,
                    cases: vec![case_at],
                    variants: Vec::new(),
                    ty: binding.ty.clone(),
                    required: binding.ty.as_ref().is_some_and(|ty| !optional(ty)),
                    collect: Collect::No,
                    fallback: None,
                    computed: None,
                    context: None,
                    sensitivity: None,
                    cased: Vec::new(),
                    expand: Vec::new(),
                    reference: binding.ty.as_ref().and_then(|ty| reference_type(def, ty)),
                    qualify: None,
                    derived: None,
                },
            };
            fields.push(info);
        }
    }
    let mut path = None;
    let cased = crate::withhold::sensitivities(def, decl);
    for info in &mut fields {
        let held = cased.get(def.names.resolve(info.name));
        info.cased = held.cloned().unwrap_or_default();
    }
    for info in fields.iter_mut().filter(|info| info.cases.len() > 1) {
        let variant = |case: &usize| (*case, info.clone());
        info.variants = info.cases.iter().map(variant).collect();
    }
    let common = decl.fields.iter().map(|binding| (None, binding));
    let cased = decl.cases.iter().enumerate();
    let cased = cased.flat_map(|(at, case)| case.fields.iter().map(move |held| (Some(at), held)));
    for (case, binding) in common.chain(cased) {
        let Some(at) = fields.iter().position(|f| f.name == binding.name) else {
            continue;
        };
        let info = &mut fields[at];
        // A case-level binding never identifies an import path; the
        // import's own bindings stay common.
        if info.cases.is_empty() && binding.sources.contains(&Source::Argument(0)) {
            path = Some(at);
        }
        let mut variants = info.variants.iter_mut();
        if let Some((_, variant)) = variants.find(|(held, _)| Some(*held) == case) {
            supply(def, variant, binding);
        }
        supply(def, info, binding);
    }
    let position = |name: Sym| fields.iter().position(|f| f.name == name);
    let import = decl.role == Some(Role::SourceImport);
    let import_field = |name: &str| def.names.get(name).and_then(position).filter(|_| import);
    // The field an import's property fills, whatever it is named.
    let import_property = |property: &str, field: &str| {
        let written = |source: &Source| matches!(source, Source::Property(name) if def.names.resolve(*name) == property);
        let mut bound = decl.fields.iter().filter(|_| import);
        bound
            .find(|binding| binding.sources.iter().any(written))
            .and_then(|binding| position(binding.name))
            .or_else(|| import_field(field))
    };
    let contribution = decl.role == Some(Role::Contribution);
    let contribution_field = |name: &str| {
        def.names
            .get(name)
            .and_then(position)
            .filter(|_| contribution)
    };
    let nested = || def.symbols.nested().iter().find(|held| held.node == id);
    let identity = match def.symbols.declaration(id).or_else(nested) {
        Some(declaration) if declaration.identity.is_some() => IdentityBind::Composed {
            domain: def.names.resolve(declaration.domain).to_owned(),
            fields: declaration
                .identity_fields
                .iter()
                .map(|name| (*name, position(*name)))
                .collect(),
        },
        Some(declaration) => IdentityBind::Fallback(
            declaration
                .identity_fields
                .first()
                .copied()
                .and_then(position),
        ),
        None => IdentityBind::Fallback(None),
    };
    // Declared-reference-typed fields are added by the per-field
    // `reference_type` scan below, in field order; only `ref<T>` plan
    // entries seed the list.
    let deferred: Vec<&DeferredBinding> = def
        .plan
        .node(id)
        .map_or(&[][..], |plan| &plan.deferred)
        .iter()
        .filter(|binding| {
            !matches!(
                binding,
                DeferredBinding::Reference {
                    reference: Some(_),
                    ..
                }
            )
        })
        .collect();
    let mut references: Vec<usize> = deferred
        .iter()
        .filter_map(|binding| match binding {
            DeferredBinding::Reference { field, .. } => position(*field),
            DeferredBinding::Contribution => None,
        })
        .collect();
    for (at, field) in fields.iter().enumerate() {
        if field.reference.is_some() && !references.contains(&at) {
            references.push(at);
        }
    }
    let raw = crate::compile::raw_binding(decl).and_then(|(field, schema, profile)| {
        Some(RawBind {
            bind: Bind {
                field: position(field.name)?,
                mode: Mode::Single,
                case: None,
            },
            schema: schema.map(|sym| def.names.resolve(sym).to_owned()),
            profile: profile.map(|sym| def.names.resolve(sym).to_owned()),
        })
    });
    DeclInfo {
        raw,
        type_name: def.names.resolve(decl.ty.unwrap_or(decl.name)).to_owned(),
        identity,
        path: path.filter(|_| import),
        project: import_field("project"),
        repeated: import_property("repeated", "repeated"),
        namespace: import_property("as", "namespace"),
        layer: contribution_field("layer"),
        scope: contribution_field("scope"),
        registers: nested().is_some(),
        provisional: !deferred.is_empty() || !references.is_empty(),
        references,
        cases: decl.cases.clone(),
        otherwise: decl.otherwise.clone(),
        dependent: decl.value.clone(),
        path_value: decl.path_value.clone(),
        fields,
    }
}

/// The declared reference type a field's type names, through any
/// optional, nullable, or list wrapper, or as its map's key type.
fn reference_type(def: &Definition, ty: &TypeExpr) -> Option<ReferenceDecl> {
    match ty {
        TypeExpr::Named(name) => def.symbols.reference(*name).cloned(),
        TypeExpr::Optional(inner) | TypeExpr::Nullable(inner) | TypeExpr::List(inner) => {
            reference_type(def, inner)
        }
        TypeExpr::Map(key, _) | TypeExpr::OrderedMap(key, _) => reference_type(def, key),
        _ => None,
    }
}

pub(crate) fn optional(ty: &TypeExpr) -> bool {
    matches!(ty, TypeExpr::Optional(_))
}

/// Whether a field's sources collect, so that zero occurrences mean an
/// empty collection rather than an absent field.
fn collect(sources: &[Source]) -> Collect {
    let mut found = Collect::No;
    for source in sources {
        match source {
            Source::Entries { .. } => return Collect::Map,
            Source::Args | Source::Children { .. } => found = Collect::List,
            Source::Child { sources, .. } if collect(sources) != Collect::No => {
                found = Collect::List;
            }
            _ => {}
        }
    }
    found
}
