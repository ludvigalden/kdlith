//! What a schema does with its secret fields. A field's value is withheld
//! where its type declares it `sensitivity=secret`, so a declaration that
//! passes it on to where nothing says so, or makes of it what every
//! reading shows, is refused here: a context slot a plain field reads, a
//! child's plain field, a name, the parts of an import.

use crate::bind::tables::{self, DeclInfo, Derived, FieldInfo, IdentityBind};
use crate::bindings::{Effect, NodeDecl, Role, SetFrom, Source};
use crate::definition::Definition;
use crate::diag::{Diagnostics, MALFORMED, Site};
use crate::names::Sym;
use crate::types::{Sensitivity, TypeExpr, TypeKind};
use crate::withhold;

pub(crate) fn run(diags: &mut Diagnostics<'_>, def: &Definition) {
    if !withhold::any_holds(def, &secret) {
        return;
    }
    let infos: Vec<(&NodeDecl, DeclInfo)> = def
        .bindings
        .iter()
        .map(|(id, node)| (node, tables::decl_info(def, id, node)))
        .collect();
    let check = Check { def, infos };
    let mut found = Vec::new();
    check.references(diags, &mut found);
    for (node, info) in &check.infos {
        check.sets(node, info, &mut found);
        check.children(node, info, &mut found);
        check.shown(node, info, &mut found);
    }
    for (site, construct, reason) in found {
        diags.error(MALFORMED, site, &[&construct, &reason]);
    }
}

type Found = Vec<(Site, String, String)>;

fn secret(held: Sensitivity) -> bool {
    held == Sensitivity::Secret
}

/// What of a field's value is secret.
enum Secrecy {
    /// All of it.
    Whole,
    /// The secret fields of these object types, anywhere within it; of
    /// none where it holds no secret.
    Within(Vec<withhold::Holder>),
}

struct Check<'d> {
    def: &'d Definition,
    infos: Vec<(&'d NodeDecl, DeclInfo)>,
}

impl<'d> Check<'d> {
    fn name(&self, name: Sym) -> &'d str {
        self.def.names.resolve(name)
    }

    fn label(&self, node: &NodeDecl) -> String {
        format!("node {}", self.name(node.name))
    }

    /// What of `field` is secret under any type `node` may bind as.
    fn secrecy(&self, node: &NodeDecl, field: &FieldInfo) -> Secrecy {
        if field
            .sensitivity
            .iter()
            .chain(&field.cased)
            .any(|s| secret(*s))
        {
            return Secrecy::Whole;
        }
        let mut held = Vec::new();
        if let Some(ty) = &field.ty {
            held.extend(withhold::holders(self.def, ty, &secret));
        }
        let cases = node.cases.iter().map(|case| &case.ty);
        for ty in cases.chain(&node.otherwise) {
            let Some((used, object)) = withhold::object_of(self.def, ty) else {
                continue;
            };
            let name = self.name(field.name);
            let mut fields = object.fields.iter();
            if let Some(field) = fields.find(|held| used.names.resolve(held.name) == name) {
                held.extend(withhold::holders(used, &field.ty, &secret));
            }
        }
        Secrecy::Within(held)
    }

    /// Whether `taking`, a field of `taker`, withholds what of a value is
    /// `held` secret.
    fn withholds(&self, held: &Secrecy, taker: &NodeDecl, taking: &FieldInfo) -> bool {
        match (held, self.secrecy(taker, taking)) {
            (Secrecy::Within(held), _) if held.is_empty() => true,
            (_, Secrecy::Whole) => true,
            (Secrecy::Whole, Secrecy::Within(_)) => false,
            (Secrecy::Within(held), Secrecy::Within(own)) => {
                held.iter().all(|holder| own.contains(holder))
            }
        }
    }

    /// The field `name` of a node, and what of it is secret, where some is.
    fn held<'i>(
        &self,
        node: &NodeDecl,
        info: &'i DeclInfo,
        name: Sym,
    ) -> Option<(&'i FieldInfo, Secrecy)> {
        let field = info.fields.iter().find(|field| field.name == name)?;
        match self.secrecy(node, field) {
            Secrecy::Within(held) if held.is_empty() => None,
            held => Some((field, held)),
        }
    }

    /// A slot set from a secret field is read only by fields that withhold
    /// it, and qualifies no reference.
    fn sets(&self, node: &NodeDecl, info: &DeclInfo, found: &mut Found) {
        for group in &node.effects {
            for effect in &group.effects {
                match effect {
                    Effect::Set {
                        slot,
                        from: SetFrom::Field(name),
                        ..
                    } => {
                        let Some((_, held)) = self.held(node, info, *name) else {
                            continue;
                        };
                        let what = format!(
                            "sets the slot {} from the secret field {}",
                            self.name(*slot),
                            self.name(*name)
                        );
                        if let Some(why) = self.told(*slot, &held) {
                            found.push((group.site, self.label(node), format!("{what}, {why}")));
                        }
                    }
                    Effect::RemoveArgs { field } if self.held(node, info, *field).is_some() => {
                        let reason = format!(
                            "removes the slots the secret field {} names, and what is \
                             removed shows the names",
                            self.name(*field)
                        );
                        found.push((group.site, self.label(node), reason));
                    }
                    _ => {}
                }
            }
        }
    }

    /// How the value of `slot`, of which `held` is secret, would be shown.
    fn told(&self, slot: Sym, held: &Secrecy) -> Option<String> {
        for (node, info) in &self.infos {
            for (binding, taking) in bindings(node, info) {
                let mut sources = binding.sources.iter();
                let reads = sources.any(
                    |source| matches!(source, Source::Context { slot: read, .. } if *read == slot),
                );
                if reads && !self.withholds(held, node, taking) {
                    return Some(format!(
                        "and the field {} of node {} reads the slot without being secret: \
                         give it sensitivity=secret too",
                        self.name(taking.name),
                        self.name(node.name)
                    ));
                }
            }
        }
        self.qualifies(slot).then(|| {
            "and the slot qualifies references, whose qualified names are shown".to_owned()
        })
    }

    /// Whether some reference takes its qualifier from `slot`.
    fn qualifies(&self, slot: Sym) -> bool {
        let references = self.def.symbols.references();
        if references.is_empty() {
            return false;
        }
        let mut own = references.iter().map(|reference| reference.qualify_from);
        let mut fields = self
            .infos
            .iter()
            .flat_map(|(node, info)| bindings(node, info))
            .filter_map(|(binding, _)| binding.qualify_from);
        own.any(|from| match from {
            Some(from) => from == slot,
            None => self.name(slot) == tables::NAMESPACE_SLOT,
        }) || fields.any(|from| from == slot)
    }

    /// A field that takes a secret field of the enclosing node withholds
    /// it.
    fn children(&self, node: &NodeDecl, info: &DeclInfo, found: &mut Found) {
        for (binding, taking) in bindings(node, info) {
            let Some(Derived::Parent { field: from }) = taking.derived else {
                continue;
            };
            for (parent, held) in &self.infos {
                if !node.placement.parents().contains(&parent.name) {
                    continue;
                }
                let Some((_, held)) = self.held(parent, held, from) else {
                    continue;
                };
                if self.withholds(&held, node, taking) {
                    continue;
                }
                let reason = format!(
                    "takes its field {} from the secret field {} of node {} without being \
                     secret: give it sensitivity=secret too",
                    self.name(taking.name),
                    self.name(from),
                    self.name(parent.name)
                );
                found.push((binding.site, self.label(node), reason));
                break;
            }
        }
    }

    /// A name an item is known by, and what an import or a contribution
    /// carries beside its value, is shown, so none is a secret field.
    fn shown(&self, node: &NodeDecl, info: &DeclInfo, found: &mut Found) {
        let mut refuse = |at: Option<usize>, what: &str| {
            let Some(field) = at.and_then(|at| info.fields.get(at)) else {
                return;
            };
            if self.held(node, info, field.name).is_none() {
                return;
            }
            let mut bound = bindings(node, info);
            let site = bound.find(|(_, own)| own.name == field.name);
            let site = site.map_or(node.site, |(binding, _)| binding.site);
            let reason = format!(
                "makes the secret field {} {what}, which is shown",
                self.name(field.name)
            );
            found.push((site, self.label(node), reason));
        };
        match node.role {
            Some(Role::SourceImport) => {
                refuse(info.path, "the path of an import");
                refuse(info.project, "the slots an import projects");
                refuse(info.repeated, "the repeat policy of an import");
                refuse(info.namespace, "the namespace of an import");
            }
            Some(Role::Contribution) => {
                refuse(info.layer, "the layer of a contribution");
                refuse(info.scope, "the scope of a contribution");
            }
            Some(Role::Declaration) => {
                if let IdentityBind::Fallback(at) = &info.identity {
                    refuse(*at, "the name of a declaration (its argument 0)");
                }
            }
            _ => {}
        }
    }

    /// A reference is checked where links are, and nothing within a
    /// secret field is linked, so a secret field is no reference.
    fn references(&self, diags: &Diagnostics<'_>, found: &mut Found) {
        for (_, decl) in self.def.types.iter() {
            let (TypeKind::Object(object), Some(site)) = (&decl.kind, decl.site) else {
                continue;
            };
            let name = self.name(decl.name);
            for field in &object.fields {
                if !field.sensitivity.is_some_and(secret) || !self.refers(&field.ty) {
                    continue;
                }
                let key = self.name(field.name);
                let reason = format!(
                    "its secret field {key} holds a reference, which nothing would check: a \
                     name of no declaration could not be reported without showing it"
                );
                let site = diags.type_part(site, name, "field", key);
                found.push((site, format!("type {name}"), reason));
            }
        }
    }

    /// Whether `ty` is written with a reference type.
    fn refers(&self, ty: &TypeExpr) -> bool {
        match ty {
            TypeExpr::Ref(_) => true,
            TypeExpr::Named(name) => self.def.symbols.reference(*name).is_some(),
            TypeExpr::Optional(inner) | TypeExpr::Nullable(inner) | TypeExpr::List(inner) => {
                self.refers(inner)
            }
            TypeExpr::Map(key, value) | TypeExpr::OrderedMap(key, value) => {
                self.refers(key) || self.refers(value)
            }
            TypeExpr::Union(members) => members.iter().any(|member| self.refers(member)),
            TypeExpr::Foreign(..) | TypeExpr::Instantiation(..) => false,
        }
    }
}

/// The field bindings of `node`, its cases' included, each with what the
/// binder knows of its field.
fn bindings<'i>(
    node: &'i NodeDecl,
    info: &'i DeclInfo,
) -> impl Iterator<Item = (&'i crate::bindings::FieldBinding, &'i FieldInfo)> {
    let cased = node.cases.iter().flat_map(|case| &case.fields);
    node.fields.iter().chain(cased).filter_map(|binding| {
        let field = info
            .fields
            .iter()
            .find(|field| field.name == binding.name)?;
        Some((binding, field))
    })
}
