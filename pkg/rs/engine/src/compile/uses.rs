//! Schema uses: each qualified type name `ns.Name` a schema writes is
//! resolved against the schema its `use ... as=ns` names, compiled on
//! its own; nothing of that schema enters this one's catalogs. Runs
//! under complete checking, before linking, which then treats a
//! qualified name as resolved and reports a bare name only a used
//! schema declares as `KDLITH-USE003`.

use std::collections::BTreeSet;
use std::sync::Arc;

use crate::bindings::BindingCatalog;
use crate::compile::Cx;
use crate::definition::{Definition, ResolvedUse};
use crate::diag::{Site, UNKNOWN_TYPE, USE_NOT_REUSABLE, USE_UNQUALIFIED};
use crate::names::Sym;
use crate::symbols::SymbolCatalog;
use crate::types::{TypeExpr, TypeKind};
use crate::uses::{UseMode, UseRequest, UseResolver};

/// One qualified name as written: its namespace and name in this
/// definition's names, where, and whether under `ref<...>`.
struct Qualified {
    namespace: Sym,
    name: Sym,
    site: Site,
    referenced: bool,
}

pub(crate) fn run(
    cx: &mut Cx<'_>,
    bindings: &BindingCatalog,
    symbols: &SymbolCatalog,
    resolver: &mut dyn UseResolver,
    mode: UseMode,
) {
    let written = expressions(cx, bindings);
    let mut qualified = Vec::new();
    let mut bare = BTreeSet::new();
    for (site, ty, params) in &written {
        walk(ty, *site, false, params, &mut qualified, &mut bare);
    }
    // 1-2: every namespace a qualified name writes is a use's, which is
    // then typed.
    let mut known = Vec::new();
    for found in qualified {
        match cx.uses.iter_mut().find(|u| u.namespace == found.namespace) {
            Some(decl) => {
                decl.typed = true;
                known.push(found);
            }
            None => {
                let (ns, name) = (
                    cx.names.resolve(found.namespace).to_owned(),
                    cx.names.resolve(found.name).to_owned(),
                );
                let message = format!("unknown type {ns}.{name}: no use declares namespace {ns}");
                cx.diags
                    .error_with_message(UNKNOWN_TYPE, found.site, &message);
            }
        }
    }
    // 3: resolve the uses the mode selects.
    for at in 0..cx.uses.len() {
        let decl = &cx.uses[at];
        if decl.resolved.is_some() || !(decl.typed || mode == UseMode::All) {
            continue;
        }
        if let Some(resolved) = resolve(cx, resolver, at, false) {
            cx.uses[at].resolved = Some(resolved);
        }
    }
    // 4: each qualified name is a reusable type of its used schema.
    let mut reported = Vec::new();
    for found in known {
        let Some(at) = cx.uses.iter().position(|u| u.namespace == found.namespace) else {
            continue;
        };
        let Some(resolved) = cx.uses[at].resolved.clone() else {
            continue;
        };
        let key = (found.namespace, found.name, found.site);
        if reported.contains(&key) {
            continue;
        }
        reported.push(key);
        let ns = cx.names.resolve(found.namespace).to_owned();
        let name = cx.names.resolve(found.name).to_owned();
        let qualified = format!("{ns}.{name}");
        let foreign = resolved.definition.as_ref();
        let declared = foreign.names.get(&name).and_then(|sym| {
            let decl = foreign.types.get(foreign.types.lookup(sym)?)?;
            (!matches!(decl.kind, TypeKind::Builtin(_))).then_some(sym)
        });
        let Some(sym) = declared else {
            let message = format!("used schema {} declares no type {name}", foreign.name);
            cx.diags
                .error_with_message(UNKNOWN_TYPE, found.site, &message);
            continue;
        };
        if let Some(reason) = not_reusable(foreign, sym, &ns, found.referenced) {
            cx.diags
                .error(USE_NOT_REUSABLE, found.site, &[&qualified, &reason]);
            continue;
        }
        if let Some(resolved) = cx.uses[at].resolved.as_mut() {
            resolved.types.insert(found.name, sym);
        }
    }
    // 5: a bare name this schema leaves undeclared may be one a used
    // schema declares; linking reports it as such.
    let unknown: Vec<Sym> = bare
        .into_iter()
        .filter(|name| cx.types.lookup(*name).is_none() && symbols.reference(*name).is_none())
        .collect();
    if unknown.is_empty() {
        return;
    }
    let mut foreign: Vec<(Sym, Arc<Definition>)> = Vec::new();
    for at in 0..cx.uses.len() {
        let namespace = cx.uses[at].namespace;
        match &cx.uses[at].resolved {
            Some(resolved) => foreign.push((namespace, resolved.definition.clone())),
            // Quietly: a use that does not resolve leaves SCH001 standing.
            None if mode == UseMode::Referenced => {
                if let Some(resolved) = resolve(cx, resolver, at, true) {
                    foreign.push((namespace, resolved.definition));
                }
            }
            None => {}
        }
    }
    for name in unknown {
        let spelled = cx.names.resolve(name).to_owned();
        for (namespace, definition) in &foreign {
            let declares = definition
                .names
                .get(&spelled)
                .and_then(|sym| definition.types.get(definition.types.lookup(sym)?))
                .is_some_and(|decl| !matches!(decl.kind, TypeKind::Builtin(_)));
            if declares {
                let qualified = format!("{}.{spelled}", cx.names.resolve(*namespace));
                cx.foreign_names
                    .entry(name)
                    .or_default()
                    .push((definition.name.clone(), qualified));
            }
        }
    }
}

/// Resolve the use at `at` through `resolver`. Its failure records are
/// placed at the use, unless `quiet` drops them; the used schema's
/// notes join this compilation's.
fn resolve(
    cx: &mut Cx<'_>,
    resolver: &mut dyn UseResolver,
    at: usize,
    quiet: bool,
) -> Option<ResolvedUse> {
    let decl = &cx.uses[at];
    let (site, path, version) = (decl.site, decl.path.clone(), decl.version.clone());
    let namespace = cx.names.resolve(decl.namespace).to_owned();
    let request = UseRequest::new(&namespace, &path, &version);
    match resolver.resolve(&request) {
        Ok((definition, entry)) => {
            for note in &definition.notes {
                cx.diags.adopt_note(note.clone());
            }
            Some(ResolvedUse::new(definition, entry))
        }
        Err(records) => {
            if !quiet {
                for record in records {
                    cx.diags.adopt(record, site);
                }
            }
            None
        }
    }
}

/// Every type expression the schema writes, where, and the type
/// parameters it may name: type declarations' members, slots, and node
/// field, case, and `otherwise` types.
pub(super) fn expressions(
    cx: &Cx<'_>,
    bindings: &BindingCatalog,
) -> Vec<(Site, TypeExpr, Vec<Sym>)> {
    let mut found = Vec::new();
    for (_, decl) in cx.types.iter() {
        let Some(site) = decl.site else { continue };
        let params = &decl.parameters;
        let name = cx.names.resolve(decl.name);
        let at = |kind: &str, key: &str| cx.diags.type_part(site, name, kind, key);
        let mut push = |site: Site, ty: &TypeExpr| found.push((site, ty.clone(), params.clone()));
        match &decl.kind {
            TypeKind::Object(object) => {
                for f in &object.fields {
                    push(at("field", cx.names.resolve(f.name)), &f.ty);
                }
            }
            TypeKind::Union(union) => {
                for v in &union.variants {
                    push(at("variant", cx.names.resolve(v.discriminator)), &v.ty);
                }
            }
            TypeKind::Map(map) => {
                push(site, &map.key);
                push(site, &map.value);
            }
            TypeKind::Codec(codec) => {
                push(site, &codec.output);
                for c in &codec.captures {
                    push(at("capture", &c.name), &c.ty);
                }
            }
            _ => {}
        }
    }
    for slot in &cx.slots {
        found.push((slot.site, slot.ty.clone(), Vec::new()));
    }
    for (_, node) in bindings.iter() {
        let fields = node
            .fields
            .iter()
            .chain(node.cases.iter().flat_map(|case| &case.fields));
        for field in fields {
            if let Some(ty) = &field.ty {
                found.push((field.site, ty.clone(), Vec::new()));
            }
        }
        for case in &node.cases {
            found.push((case.site, case.ty.clone(), Vec::new()));
        }
        if let Some(ty) = &node.otherwise {
            found.push((cx.diags.otherwise(node.site), ty.clone(), Vec::new()));
        }
    }
    found
}

/// Collect the qualified names `ty` writes, and the bare names it
/// writes that are not the declaration's own parameters.
fn walk(
    ty: &TypeExpr,
    site: Site,
    referenced: bool,
    params: &[Sym],
    qualified: &mut Vec<Qualified>,
    bare: &mut BTreeSet<Sym>,
) {
    match ty {
        TypeExpr::Foreign(namespace, name) => qualified.push(Qualified {
            namespace: *namespace,
            name: *name,
            site,
            referenced,
        }),
        TypeExpr::Named(name) => {
            if !params.contains(name) {
                bare.insert(*name);
            }
        }
        TypeExpr::Instantiation(head, args) => {
            bare.insert(*head);
            for arg in args {
                walk(arg, site, false, params, qualified, bare);
            }
        }
        TypeExpr::Ref(inner) => walk(inner, site, true, params, qualified, bare),
        TypeExpr::Optional(inner) | TypeExpr::Nullable(inner) | TypeExpr::List(inner) => {
            walk(inner, site, false, params, qualified, bare);
        }
        TypeExpr::Map(key, value) | TypeExpr::OrderedMap(key, value) => {
            walk(key, site, false, params, qualified, bare);
            walk(value, site, false, params, qualified, bare);
        }
        TypeExpr::Union(members) => {
            for member in members {
                walk(member, site, false, params, qualified, bare);
            }
        }
    }
}

/// Why the type `name` of the used schema `foreign` cannot be reused as
/// a value type, if it cannot: written under `ref<...>`, generic, or,
/// itself or through a type it reaches, bound by one of the used
/// schema's nodes or a text whose references are the used schema's.
fn not_reusable(foreign: &Definition, name: Sym, ns: &str, referenced: bool) -> Option<String> {
    if referenced {
        return Some("a reference to a foreign declaration".to_owned());
    }
    let decl = foreign.types.get(foreign.types.lookup(name)?)?;
    if !decl.parameters.is_empty() {
        return Some("it is generic".to_owned());
    }
    not_reusable_reached(foreign, name, ns, 0)
}

/// The test [`not_reusable`] makes over every type `name`
/// reaches in `foreign`, continuing into the schemas `foreign` itself
/// uses through the qualified names it reaches.
fn not_reusable_reached(foreign: &Definition, name: Sym, ns: &str, depth: usize) -> Option<String> {
    let (reached, nested) = reachable(foreign, name);
    for held in &reached {
        let decl = foreign
            .types
            .lookup(*held)
            .and_then(|id| foreign.types.get(id));
        if let Some(TypeKind::String(string)) = decl.map(|decl| &decl.kind)
            && !string.references.is_empty()
        {
            let held = foreign.names.resolve(*held);
            return Some(format!(
                "a text of {ns}.{held} holds references to that schema's declarations"
            ));
        }
    }
    for (_, node) in foreign.bindings.iter() {
        // The bound type as the message spells it: this schema's own, or
        // one of a schema it uses that a case of its node selects.
        let mut bound = node
            .ty
            .filter(|ty| reached.contains(ty))
            .map(|ty| format!("{ns}.{}", foreign.names.resolve(ty)));
        let selected = node
            .cases
            .iter()
            .map(|case| &case.ty)
            .chain(node.otherwise.as_ref());
        for ty in selected {
            if bound.is_some() {
                break;
            }
            let (mut names, mut qualified) = (BTreeSet::new(), BTreeSet::new());
            leaves(ty, &mut names, &mut qualified);
            bound = names
                .into_iter()
                .find(|n| reached.contains(n))
                .map(|ty| format!("{ns}.{}", foreign.names.resolve(ty)))
                .or_else(|| {
                    qualified
                        .into_iter()
                        .find(|q| nested.contains(q))
                        .map(|(n, t)| {
                            format!("{}.{}", foreign.names.resolve(n), foreign.names.resolve(t))
                        })
                });
        }
        if let Some(ty) = bound {
            return Some(format!(
                "{ty} is bound by node {}",
                foreign.names.resolve(node.name)
            ));
        }
    }
    // A use chain is acyclic once resolved (`KDLITH-USE004`); the bound
    // only guards against a definition built some other way.
    if depth >= 32 {
        return None;
    }
    for (namespace, qualified) in nested {
        let Some(resolved) = foreign
            .uses
            .iter()
            .find(|decl| decl.namespace == namespace)
            .and_then(|decl| decl.resolved.as_ref())
        else {
            continue;
        };
        let used = resolved.definition.as_ref();
        let Some(sym) = resolved
            .types
            .get(&qualified)
            .copied()
            .or_else(|| used.names.get(foreign.names.resolve(qualified)))
        else {
            continue;
        };
        let inner = foreign.names.resolve(namespace);
        if let Some(reason) = not_reusable_reached(used, sym, inner, depth + 1) {
            return Some(reason);
        }
    }
    None
}

/// The declared types `name` reaches in `foreign`, itself included:
/// through object fields, union variants, map keys and values, and
/// codec outputs and captures, at any depth; and the qualified names
/// (namespace, name) of the schemas `foreign` uses that they write.
fn reachable(foreign: &Definition, name: Sym) -> (BTreeSet<Sym>, BTreeSet<(Sym, Sym)>) {
    let mut seen = BTreeSet::new();
    let mut nested = BTreeSet::new();
    let mut queue = vec![name];
    while let Some(next) = queue.pop() {
        if !seen.insert(next) {
            continue;
        }
        let Some(decl) = foreign
            .types
            .lookup(next)
            .and_then(|id| foreign.types.get(id))
        else {
            continue;
        };
        let mut names = BTreeSet::new();
        let mut leaf = |ty: &TypeExpr| leaves(ty, &mut names, &mut nested);
        match &decl.kind {
            TypeKind::Object(object) => object.fields.iter().for_each(|f| leaf(&f.ty)),
            TypeKind::Union(union) => union.variants.iter().for_each(|v| leaf(&v.ty)),
            TypeKind::Map(map) => {
                leaf(&map.key);
                leaf(&map.value);
            }
            TypeKind::Codec(codec) => {
                leaf(&codec.output);
                codec.captures.iter().for_each(|c| leaf(&c.ty));
            }
            _ => {}
        }
        queue.extend(names.into_iter().filter(|n| !seen.contains(n)));
    }
    (seen, nested)
}

/// The bare names a type expression writes, and its qualified ones.
fn leaves(ty: &TypeExpr, names: &mut BTreeSet<Sym>, qualified: &mut BTreeSet<(Sym, Sym)>) {
    match ty {
        TypeExpr::Named(name) => {
            names.insert(*name);
        }
        TypeExpr::Instantiation(head, args) => {
            names.insert(*head);
            args.iter().for_each(|arg| leaves(arg, names, qualified));
        }
        TypeExpr::Ref(inner)
        | TypeExpr::Optional(inner)
        | TypeExpr::Nullable(inner)
        | TypeExpr::List(inner) => leaves(inner, names, qualified),
        TypeExpr::Map(key, value) | TypeExpr::OrderedMap(key, value) => {
            leaves(key, names, qualified);
            leaves(value, names, qualified);
        }
        TypeExpr::Union(members) => members.iter().for_each(|m| leaves(m, names, qualified)),
        TypeExpr::Foreign(namespace, name) => {
            qualified.insert((*namespace, *name));
        }
    }
}

/// Report `name`, undeclared here, as the qualified names the used
/// schemas declare it by; whether any does.
pub(crate) fn unqualified(cx: &mut Cx<'_>, site: Site, name: Sym) -> bool {
    let Some(declared) = cx.foreign_names.get(&name).cloned() else {
        return false;
    };
    let spelled = cx.names.resolve(name).to_owned();
    // One record names every spelling the used schemas offer.
    let schemas: Vec<&str> = declared.iter().map(|(schema, _)| schema.as_str()).collect();
    let spellings: Vec<&str> = declared.iter().map(|(_, q)| q.as_str()).collect();
    let (schema, qualified) = (or_list(&schemas, "and"), or_list(&spellings, "or"));
    let message = if declared.len() == 1 {
        None
    } else {
        Some(format!(
            "type {spelled} is not declared here; used schemas {schema} declare it as {qualified}"
        ))
    };
    match message {
        None => cx
            .diags
            .error(USE_UNQUALIFIED, site, &[&spelled, &schema, &qualified]),
        Some(message) => cx.diags.error_with_message(USE_UNQUALIFIED, site, &message),
    }
    true
}

/// `a`, `a and b`, `a, b and c` (with `or` in place of `and` as asked).
fn or_list(items: &[&str], last: &str) -> String {
    match items {
        [] => String::new(),
        [one] => (*one).to_owned(),
        [init @ .., tail] => format!("{} {last} {tail}", init.join(", ")),
    }
}
