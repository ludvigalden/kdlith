//! What a schema does with its secret fields. A field's value is withheld
//! where its type declares it `sensitivity=secret`, so a declaration that
//! passes it on to where nothing says so, or makes of it what every
//! reading shows, is refused here: a context slot a plain field reads, a
//! child's plain field, a name, the parts of an import.

use crate::bind::tables::{self, DeclInfo, Derived, FieldInfo, IdentityBind};
use crate::bindings::{BindingCodec, Effect, FieldBinding, NodeDecl, Role, SetFrom, Source};
use crate::compile::raw_binding;
use crate::definition::Definition;
use crate::diag::{Diagnostics, MALFORMED, Site};
use crate::link::CHOICES;
use crate::names::Sym;
use crate::types::{Sensitivity, TypeExpr, TypeKind};
use crate::withhold;

pub(crate) fn run(diags: &mut Diagnostics<'_>, def: &Definition) {
    let kept = withhold::any_holds(def, &secret);
    if !kept
        && !def
            .bindings
            .iter()
            .any(|(_, node)| quotes(def, node).is_some())
    {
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
    check.linked(&mut found);
    for (node, info) in &check.infos {
        check.sets(node, info, &mut found);
        check.children(node, info, &mut found);
        check.shown(node, info, &mut found);
        check.quoted(node, info, &mut found);
    }
    for (site, construct, reason) in found {
        diags.error(MALFORMED, site, &[&construct, &reason]);
    }
}

type Found = Vec<(Site, String, String)>;

fn secret(held: Sensitivity) -> bool {
    held == Sensitivity::Secret
}

/// The field of `node` that keeps the text of a raw block, and the
/// namespace of the schema it is written in, where that one has a secret
/// field.
fn quotes<'n>(def: &Definition, node: &'n NodeDecl) -> Option<(&'n FieldBinding, Sym)> {
    let (field, Some(namespace), _) = raw_binding(node)? else {
        return None;
    };
    let used = def.uses.iter().find(|used| used.namespace == namespace)?;
    let used = &used.resolved.as_ref()?.definition;
    withhold::any_holds(used, &secret).then_some((field, namespace))
}

/// Why `field` may not keep the text of a block written in the schema
/// `namespace`, which has a secret field.
pub(crate) fn quoting(field: &str, namespace: &str) -> String {
    format!(
        "keeps the text of its raw block in the field {field}, and the schema {namespace} it is \
         written in has a secret field, which the text would show: give the field \
         sensitivity=secret too"
    )
}

/// What of a field's value is secret.
enum Secrecy {
    /// All of it.
    Whole,
    /// The secret fields of these object types, anywhere within it; of
    /// none where it holds no secret.
    Within(Vec<withhold::Holder>),
}

/// A field of a declaration that checking a reference to it reads.
struct Read {
    /// The types the reference may name; any where they are not written.
    targets: Option<Vec<Sym>>,
    member: Sym,
    what: &'static str,
    /// Of choices, the field whose kind decides whether they are read.
    kind: Option<Sym>,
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

    /// What of `field` is secret under each type `taker` may bind as when
    /// it takes the field by a binding of `case`, or by one of its own:
    /// what the node's own type says, and what the selected type adds.
    fn taken(&self, taker: &NodeDecl, case: Option<usize>, field: &FieldInfo) -> Vec<Secrecy> {
        let own = || match &field.ty {
            _ if field.sensitivity.is_some_and(secret) => Secrecy::Whole,
            Some(ty) => Secrecy::Within(withhold::holders(self.def, ty, &secret)),
            None => Secrecy::Within(Vec::new()),
        };
        let name = self.name(field.name);
        let under = |ty: &TypeExpr| {
            let Secrecy::Within(mut held) = own() else {
                return Secrecy::Whole;
            };
            let selected = withhold::object_of(self.def, ty).and_then(|(used, object)| {
                let mut fields = object.fields.iter();
                Some((
                    used,
                    fields.find(|field| used.names.resolve(field.name) == name)?,
                ))
            });
            match selected {
                Some((_, field)) if field.sensitivity.is_some_and(secret) => Secrecy::Whole,
                Some((used, field)) => {
                    held.extend(withhold::holders(used, &field.ty, &secret));
                    Secrecy::Within(held)
                }
                None => Secrecy::Within(held),
            }
        };
        match case.and_then(|at| taker.cases.get(at)) {
            Some(case) => vec![under(&case.ty)],
            None if taker.cases.is_empty() => vec![own()],
            None => {
                let cases = taker.cases.iter().map(|case| &case.ty);
                cases.chain(&taker.otherwise).map(under).collect()
            }
        }
    }

    /// Whether `taking`, a field `taker` takes, withholds
    /// what of a value is `held` secret, under every type the node may
    /// bind as.
    fn withholds(
        &self,
        held: &Secrecy,
        taker: &NodeDecl,
        case: Option<usize>,
        taking: &FieldInfo,
    ) -> bool {
        let mut taken = self.taken(taker, case, taking).into_iter();
        taken.all(|own| match (held, own) {
            (Secrecy::Within(held), _) if held.is_empty() => true,
            (_, Secrecy::Whole) => true,
            (Secrecy::Whole, Secrecy::Within(_)) => false,
            (Secrecy::Within(held), Secrecy::Within(own)) => {
                held.iter().all(|holder| own.contains(holder))
            }
        })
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
                let mut give = |slot: Sym, field: Sym, what: &str| {
                    let Some((_, held)) = self.held(node, info, field) else {
                        return;
                    };
                    let why = self.unsaid(slot, &held).or_else(|| self.told(slot, &held));
                    if let Some(why) = why {
                        let (slot, field) = (self.name(slot), self.name(field));
                        let reason =
                            format!("{what} the slot {slot} from the secret field {field}, {why}");
                        found.push((group.site, self.label(node), reason));
                    }
                };
                match effect {
                    Effect::Set {
                        slot,
                        from: SetFrom::Field(name),
                        ..
                    } => give(*slot, *name, "sets"),
                    // A handler is given every field, and by convention
                    // sets the slot of a field's name.
                    Effect::Handler { .. } => {
                        for field in &info.fields {
                            give(field.name, field.name, "has a handler that may set");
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

    /// Whether the slot is of a type that does not say which part of a
    /// value is secret, of which `held` is: what the slot holds is shown
    /// by its own type.
    fn unsaid(&self, slot: Sym, held: &Secrecy) -> Option<String> {
        let Secrecy::Within(held) = held else {
            return None;
        };
        let slot = self.def.slots.iter().find(|own| own.name == slot)?;
        let own = withhold::holders(self.def, &slot.ty, &secret);
        (!held.iter().all(|holder| own.contains(holder))).then(|| {
            format!(
                "part of which is secret, and the slot's type {} does not say so: give the \
                 slot the field's type",
                slot.ty.render(&self.def.names)
            )
        })
    }

    /// How the value of `slot`, of which `held` is secret, would be shown.
    fn told(&self, slot: Sym, held: &Secrecy) -> Option<String> {
        for (node, info) in &self.infos {
            for (case, binding, taking) in bindings(node, info) {
                let mut sources = binding.sources.iter();
                let reads = sources.any(
                    |source| matches!(source, Source::Context { slot: read, .. } if *read == slot),
                );
                if reads && !self.withholds(held, node, case, taking) {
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
            .filter_map(|(_, binding, _)| binding.qualify_from);
        own.any(|from| match from {
            Some(from) => from == slot,
            None => self.name(slot) == tables::NAMESPACE_SLOT,
        }) || fields.any(|from| from == slot)
    }

    /// A field that takes a secret field of the enclosing node withholds
    /// it.
    fn children(&self, node: &NodeDecl, info: &DeclInfo, found: &mut Found) {
        for (case, binding, taking) in bindings(node, info) {
            let from = match taking.derived {
                Some(Derived::Parent { field }) => field,
                Some(Derived::Ordinal { key: Some(key) }) => {
                    if self.held(node, info, key).is_some()
                        && !self.withholds(&Secrecy::Whole, node, case, taking)
                    {
                        let reason = format!(
                            "spells its field {} with the secret field {} as its ordinal's key \
                             without being secret: give it sensitivity=secret too",
                            self.name(taking.name),
                            self.name(key)
                        );
                        found.push((binding.site, self.label(node), reason));
                    }
                    continue;
                }
                _ => continue,
            };
            for (parent, held) in &self.infos {
                if !node.placement.parents().contains(&parent.name) {
                    continue;
                }
                let Some((_, held)) = self.held(parent, held, from) else {
                    continue;
                };
                if self.withholds(&held, node, case, taking) {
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

    /// The text of a raw block shows every value in it, so a field that
    /// keeps one written in a schema with a secret field is secret.
    fn quoted(&self, node: &NodeDecl, info: &DeclInfo, found: &mut Found) {
        let Some((binding, namespace)) = quotes(self.def, node) else {
            return;
        };
        let mut fields = info.fields.iter();
        let withheld = fields
            .find(|field| field.name == binding.name)
            .is_some_and(|field| self.withholds(&Secrecy::Whole, node, None, field));
        if !withheld {
            let reason = quoting(self.name(binding.name), self.name(namespace));
            found.push((binding.site, self.label(node), reason));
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
            let site = bound.find(|(_, _, own)| own.name == field.name);
            let site = site.map_or(node.site, |(_, binding, _)| binding.site);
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
        if let Some(path) = &node.path_value {
            let at = info.fields.iter().position(|own| own.name == path.field);
            refuse(at, "the path of a value-from-path");
        }
        if let IdentityBind::Composed { fields, .. } = &info.identity {
            for (_, at) in fields {
                refuse(*at, "part of an identity");
            }
        }
    }

    /// What checking a reference reads of the declaration it names is
    /// quoted, and read as the output shows it, so none is a secret field.
    fn linked(&self, found: &mut Found) {
        let mut read: Vec<Read> = Vec::new();
        for (node, info) in &self.infos {
            let Some(value) = &node.value else {
                continue;
            };
            let mut members = match value.codec {
                BindingCodec::FromKind => vec![(value.member, "the kind of a payload", None)],
                BindingCodec::FromTypeName => vec![(value.member, "the type of a payload", None)],
                BindingCodec::ArgumentTail | BindingCodec::FixtureValue => continue,
            };
            let targets = self.named(node, info, value.target);
            if value.codec == BindingCodec::FromKind {
                let choices = value.choices.or_else(|| self.def.names.get(CHOICES));
                let kind = Some(value.member);
                members.extend(choices.map(|choices| (choices, "the choices of a payload", kind)));
            }
            let members = members.into_iter();
            read.extend(members.map(|(member, what, kind)| Read {
                targets: targets.clone(),
                member,
                what,
                kind,
            }));
        }
        for reference in self.def.symbols.references() {
            let required = reference.qualifiers.iter();
            let required = required.filter(|rule| rule.required && rule.from_field.is_none());
            let targets = [reference.target].into_iter();
            let targets: Vec<Sym> = targets.chain(reference.also_targets.clone()).collect();
            read.extend(required.map(|rule| Read {
                targets: Some(targets.clone()),
                member: rule.name,
                what: "the qualifier of a reference",
                kind: None,
            }));
            // The declaration the arm asks is named in the data alone.
            read.extend(reference.open_world.iter().map(|arm| Read {
                targets: None,
                member: arm.system_member,
                what: "what admits an open-world reference",
                kind: None,
            }));
        }
        for (node, info) in &self.infos {
            if !matches!(node.role, Some(Role::Declaration)) && !info.registers {
                continue;
            }
            let bound = node.bound_types();
            let mut told: Vec<Sym> = Vec::new();
            for Read {
                targets,
                member,
                what,
                kind,
            } in &read
            {
                let names = targets
                    .as_ref()
                    .is_none_or(|targets| targets.iter().any(|target| bound.contains(target)));
                let unread = kind.is_some_and(|kind| !self.chooses(info, kind));
                if !names
                    || unread
                    || told.contains(member)
                    || self.held(node, info, *member).is_none()
                {
                    continue;
                }
                told.push(*member);
                let mut own = bindings(node, info);
                let site = own.find(|(_, _, field)| field.name == *member);
                let site = site.map_or(node.site, |(_, binding, _)| binding.site);
                let reason = format!(
                    "has the secret field {} as {what}, which checking the reference would show",
                    self.name(*member)
                );
                found.push((site, self.label(node), reason));
            }
        }
    }

    /// Whether the kind a declaration's field `member` holds may be
    /// `choice`, the one whose payload is one of its choices: an enum
    /// without it may not.
    fn chooses(&self, info: &DeclInfo, member: Sym) -> bool {
        let mut fields = info.fields.iter().filter(|field| field.name == member);
        fields.any(|field| {
            let mut ty = field.ty.as_ref();
            while let Some(TypeExpr::Optional(inner) | TypeExpr::Nullable(inner)) = ty {
                ty = Some(inner);
            }
            match ty.and_then(|ty| withhold::declared(self.def, ty)) {
                Some((_, TypeKind::Enum(held))) => {
                    held.members.iter().any(|member| member.name == "choice")
                }
                _ => true,
            }
        })
    }

    /// The types the field `name` of a node refers to, under each type
    /// the node may bind as; `None` where one is not written.
    fn named(&self, node: &NodeDecl, info: &DeclInfo, name: Sym) -> Option<Vec<Sym>> {
        let own = info.fields.iter().filter(|field| field.name == name);
        let own = own.map(|field| field.ty.as_ref());
        let bound = node.bound_types().into_iter().filter_map(|owner| {
            let (_, object) = withhold::object_of(self.def, &TypeExpr::Named(owner))?;
            let mut fields = object.fields.iter();
            fields.find(|field| field.name == name)
        });
        let mut targets = Vec::new();
        for ty in own.chain(bound.map(|field| Some(&field.ty))) {
            targets.extend(self.targets(ty?)?);
        }
        Some(targets)
    }

    /// The types a field of type `ty` refers to; `None` where that is not
    /// written.
    fn targets(&self, ty: &TypeExpr) -> Option<Vec<Sym>> {
        match ty {
            TypeExpr::Optional(inner) | TypeExpr::Nullable(inner) | TypeExpr::List(inner) => {
                self.targets(inner)
            }
            TypeExpr::Ref(inner) => match **inner {
                TypeExpr::Named(target) => Some(vec![target]),
                _ => None,
            },
            TypeExpr::Named(name) => {
                let reference = self.def.symbols.reference(*name)?;
                let targets = [reference.target].into_iter();
                Some(targets.chain(reference.also_targets.clone()).collect())
            }
            _ => None,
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

/// The field bindings of `node`, its cases' included, each with the case
/// it belongs to and what the
/// binder knows of its field.
fn bindings<'i>(
    node: &'i NodeDecl,
    info: &'i DeclInfo,
) -> impl Iterator<Item = (Option<usize>, &'i FieldBinding, &'i FieldInfo)> {
    let cases = node.cases.iter().enumerate();
    let cased = cases.flat_map(|(at, case)| case.fields.iter().map(move |held| (Some(at), held)));
    let own = node.fields.iter().map(|held| (None, held));
    own.chain(cased).filter_map(|(case, binding)| {
        let field = info
            .fields
            .iter()
            .find(|field| field.name == binding.name)?;
        Some((case, binding, field))
    })
}
