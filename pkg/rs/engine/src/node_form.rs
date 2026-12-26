//! How a node is written: the arguments, properties and children the
//! declarations of one name take, with their types and rules, told to an
//! author writing a document against the schema.

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fmt::Write as _;

use kdlith_diagnostic::Severity;
use kdlith_model::Value;
use kdlith_parse::{write_name, write_string};

use crate::bindings::{
    CaseRule, ChildPlan, Condition, DomainScope, FieldBinding, GroupKind, Judged, NodeDecl,
    Placement, ScopeId, Source, WhenBranch,
};
use crate::definition::Definition;
use crate::names::Sym;
use crate::structure::Occurs;
use crate::types::{
    AssetBase, AssetKind, Constraint, DefaultSpec, FieldDef, ObjectType, QuantitySpelling, Range,
    Sensitivity, StringType, TypeExpr, TypeKind,
};

/// How every node of the name is written, one block of lines per
/// declaration, and the types their values have; `None` where the schema
/// declares no such node.
pub fn node_forms(def: &Definition, name: &str) -> Option<String> {
    let sym = def.names.get(name)?;
    let mut form = Form {
        def,
        lines: String::new(),
        types: Types::default(),
        fields: &[],
        parent: sym,
    };
    for (id, decl) in def.bindings.iter().filter(|(_, decl)| decl.name == sym) {
        if !form.lines.is_empty() {
            form.lines.push('\n');
        }
        form.node(decl, def.bindings.decl_scope(id));
    }
    if form.lines.is_empty() {
        return None;
    }
    let types = form.types.told(def);
    if !types.is_empty() {
        form.lines.push_str("\ntypes:\n");
        for line in types {
            let _ = writeln!(form.lines, "  {line}");
        }
    }
    Some(form.lines)
}

/// Every declared node name near `name`.
pub fn near_nodes(def: &Definition, name: &str) -> Vec<String> {
    let mut names: Vec<&str> = (def.bindings.iter())
        .map(|(_, decl)| def.names.resolve(decl.name))
        .collect();
    names.sort_unstable();
    names.dedup();
    crate::diag::nearest_names(name, names)
}

/// A place a value is written, with what is said of it.
#[derive(Clone)]
struct Slot {
    /// `0`, `1...`, or the name as a document writes it.
    spelled: String,
    said: String,
}

/// What a node, or a child that needs no declaration, takes.
#[derive(Clone, Default)]
struct Taken {
    arguments: Vec<(u64, Slot)>,
    rest: Option<Slot>,
    properties: Vec<Slot>,
    children: Vec<Child>,
    /// The fields nothing in the document writes, and the node's text.
    others: Vec<String>,
}

#[derive(Clone)]
struct Child {
    name: Sym,
    /// A property may spell it.
    compact: bool,
    /// It fills a field that asks for a value and has no other source.
    required: bool,
    /// What it fills, where its name does not say so.
    said: String,
    /// What it takes, where it has no declaration of its own.
    taken: Option<Taken>,
}

/// What a child takes that several fields are read from, each its part.
fn together<'t>(mut parts: impl Iterator<Item = &'t Taken>) -> Option<Cow<'t, Taken>> {
    let mut all = Cow::Borrowed(parts.next()?);
    for part in parts {
        let all = all.to_mut();
        for (at, slot) in &part.arguments {
            if !all.arguments.iter().any(|(held, _)| held == at) {
                all.arguments.push((*at, slot.clone()));
            }
        }
        all.arguments.sort_by_key(|(at, _)| *at);
        all.rest = all.rest.take().or_else(|| part.rest.clone());
        for slot in &part.properties {
            if !all
                .properties
                .iter()
                .any(|held| held.spelled == slot.spelled)
            {
                all.properties.push(slot.clone());
            }
        }
        // Children of one name are told together in turn.
        all.children.extend(part.children.iter().cloned());
        for other in &part.others {
            if !all.others.contains(other) {
                all.others.push(other.clone());
            }
        }
    }
    Some(all)
}

/// The case whose lines are told, and which of the node's it is.
type Case<'d> = Option<(usize, &'d CaseRule)>;

struct Form<'d> {
    def: &'d Definition,
    lines: String,
    types: Types<'d>,
    /// The fields the declaration told binds, which a case names one of.
    fields: &'d [FieldBinding],
    /// The node whose children are told.
    parent: Sym,
}

/// What one field asks, as its binding and its type say.
struct Asked<'d> {
    name: Sym,
    /// The type a value has, `optional` and `nullable` taken off.
    ty: Option<&'d TypeExpr>,
    nullable: bool,
    required: bool,
    /// The value of a child that fills the field, whose own line names it.
    nested: bool,
    field: Option<&'d FieldDef>,
    /// How else the field is supplied, for each of several sources.
    ways: Vec<String>,
}

impl<'d> Form<'d> {
    fn name(&self, sym: Sym) -> &'d str {
        self.def.names.resolve(sym)
    }

    fn list(&self, syms: &[Sym]) -> String {
        let names: Vec<&str> = syms.iter().map(|sym| self.name(*sym)).collect();
        names.join(", ")
    }

    fn put(&mut self, depth: usize, line: &str) {
        for _ in 0..depth {
            self.lines.push_str("  ");
        }
        self.lines.push_str(line);
        self.lines.push('\n');
    }

    fn node(&mut self, decl: &'d NodeDecl, scope: Option<ScopeId>) {
        self.fields = &decl.fields;
        let place = match &decl.placement {
            Placement::Root => "at the root".to_owned(),
            Placement::Under(parents) => format!("in {}", self.list(parents)),
            Placement::RootAndUnder(parents) => {
                format!("at the root and in {}", self.list(parents))
            }
        };
        let mut head = format!("{} {place}", self.name(decl.name));
        if let Some(ty) = decl.ty {
            let _ = write!(head, ", read as {}", self.name(ty));
        }
        if let Some(role) = decl.role {
            let _ = write!(head, " ({})", role.name());
        }
        if let Some(profile) = decl.profile {
            let _ = write!(head, ", under the profile {}", self.name(profile));
        }
        self.put(0, &head);
        self.placed(decl);
        if let Some(description) = &decl.description {
            self.put(1, &one_line(description));
        }
        let object = decl.ty.and_then(|ty| object_of(self.def, ty));
        let mut taken = self.taken_by_fields(&decl.fields, object);
        self.key(decl, &mut taken);
        self.block(1, &taken, scope, None);
        if let Some(payload) = &decl.value {
            let (target, member) = (self.name(payload.target), self.name(payload.member));
            let line = format!("the rest: a value typed by {member} of what {target} names");
            self.put(1, &line);
        }
        if let Some(payload) = &decl.path_value {
            let line = format!(
                "the rest: a value of the field that {} names in the type its case selects",
                self.name(payload.field)
            );
            self.put(1, &line);
        }
        for (at, case) in decl.cases.iter().enumerate() {
            self.case(decl, case, at, scope);
        }
        if let Some(otherwise) = &decl.otherwise {
            let line = format!("otherwise, read as {}", otherwise.render(&self.def.names));
            self.put(1, &line);
            self.selected(decl, otherwise, &[]);
        } else if let Some(line) = self.unnamed(decl, object) {
            self.put(1, &line);
        }
        self.rules(decl, object);
    }

    /// Where among the nodes of a document one at its root may stand.
    fn placed(&mut self, decl: &NodeDecl) {
        let Some(rule) = &self.def.document_rule else {
            return;
        };
        if matches!(decl.placement, Placement::Under(_)) {
            return;
        }
        let first = rule.first.as_ref();
        let line = match (
            first.map(|first| first.contains(&decl.name)),
            rule.following.contains(&decl.name),
        ) {
            (Some(true), true) | (None, true) => return,
            (Some(true), false) => "only as the first node of a document".to_owned(),
            (None, false) => "only as the first node of a document".to_owned(),
            (Some(false), true) => {
                let first = first.map_or(&[][..], Vec::as_slice);
                format!(
                    "only after the first node of a document, one of {}",
                    self.list(first)
                )
            }
            (Some(false), false) => "nowhere: the rules of a document leave it out".to_owned(),
        };
        self.put(1, &line);
    }

    /// The argument a node around this one takes as its key in a map.
    fn key(&mut self, decl: &NodeDecl, taken: &mut Taken) {
        let def = self.def;
        for (_, around) in def.bindings.iter() {
            if !decl.placement.parents().contains(&around.name) {
                continue;
            }
            let object = around.ty.and_then(|ty| object_of(def, ty));
            let cased = around.cases.iter().flat_map(|case| &case.fields);
            for binding in around.fields.iter().chain(cased) {
                let declared = object.and_then(|held| field_of(held, binding.name));
                let ty = binding.ty.as_ref().or(declared.map(|field| &field.ty));
                for source in &binding.sources {
                    let Source::Entries { node, key, .. } = source else {
                        continue;
                    };
                    let told = taken.arguments.iter().any(|(at, _)| at == key);
                    if *node != decl.name || told {
                        continue;
                    }
                    let mut said = match ty.map(|ty| inner_of(ty).0) {
                        Some(TypeExpr::Map(of, _) | TypeExpr::OrderedMap(of, _)) => {
                            self.types.name(def, of)
                        }
                        _ => "a value".to_owned(),
                    };
                    let (field, around) = (self.name(binding.name), self.name(around.name));
                    let _ = write!(said, ", required: its key among the {field} of {around}");
                    let spelled = key.to_string();
                    taken.arguments.push((*key, Slot { spelled, said }));
                }
            }
        }
        taken.arguments.sort_by_key(|(at, _)| *at);
    }

    /// That a value no case names is refused, where one can be written.
    fn unnamed(&self, decl: &NodeDecl, object: Option<&ObjectType>) -> Option<String> {
        let first = decl.cases.first()?;
        if decl
            .cases
            .iter()
            .any(|case| case.property != first.property)
        {
            return Some("where none of these cases holds, refused".to_owned());
        }
        let binding = decl.fields.iter().find(|f| f.name == first.property);
        let declared = object.and_then(|object| field_of(object, first.property));
        let ty = (binding.and_then(|binding| binding.ty.as_ref()))
            .or(declared.map(|field| &field.ty))
            .map(|ty| inner_of(ty).0);
        let named = |member: &str| {
            let mut cases = decl.cases.iter();
            cases.any(|case| matches!(&case.equals, Value::String(held) if held == member))
        };
        if let Some(TypeExpr::Named(name)) = ty
            && let Some(decl) = self.def.types.lookup(*name)
            && let Some(TypeKind::Enum(held)) = self.def.types.get(decl).map(|decl| &decl.kind)
            && held.members.iter().all(|member| named(&member.name))
        {
            return None;
        }
        let (written, _) = self.written_as(first.property);
        Some(format!("with any other {written}, refused"))
    }

    /// How a document writes the field a case or a condition names, and
    /// whether as a property.
    fn written_as(&self, field: Sym) -> (String, bool) {
        let binding = self.fields.iter().find(|binding| binding.name == field);
        let sources = binding.map_or(&[][..], |binding| &binding.sources);
        let property = sources.iter().find_map(|source| match source {
            Source::Property(name) => Some(*name),
            _ => None,
        });
        if let Some(name) = property {
            let mut spelled = String::new();
            write_name(&mut spelled, self.name(name));
            return (spelled, true);
        }
        match sources.iter().find_map(|source| self.way(source)) {
            Some(way) => (way, false),
            None => (self.name(field).to_owned(), true),
        }
    }

    /// The value a case or a condition asks of a field.
    fn equal(&self, field: Sym, equals: &Value) -> String {
        match self.written_as(field) {
            (property, true) => format!("{property}={}", chosen_by(equals)),
            (way, false) => format!("{way} {}", chosen_by(equals)),
        }
    }

    fn case(&mut self, decl: &'d NodeDecl, case: &'d CaseRule, at: usize, scope: Option<ScopeId>) {
        let line = format!(
            "with {}, read as {}",
            self.equal(case.property, &case.equals),
            case.ty.render(&self.def.names)
        );
        self.put(1, &line);
        // The selected type says what is required, the node's own what the
        // fields hold.
        let own = decl.ty.and_then(|ty| object_of(self.def, ty));
        let taken = self.taken_by_fields(&case.fields, own);
        self.block(2, &taken, scope, Some((at, case)));
        self.selected(decl, &case.ty, &case.fields);
    }

    /// What a type a case selects asks beyond the node's own.
    fn selected(&mut self, decl: &'d NodeDecl, ty: &'d TypeExpr, bound: &'d [FieldBinding]) {
        let def = self.def;
        let (of, name) = match ty {
            TypeExpr::Named(name) if Some(*name) == decl.ty => return,
            TypeExpr::Named(name) => (def, *name),
            TypeExpr::Foreign(namespace, name) => {
                let found = def.foreign_type(*namespace, *name);
                let named = found.and_then(|(used, id)| Some((used, used.types.get(id)?.name)));
                let Some(named) = named else { return };
                named
            }
            _ => return,
        };
        let Some(chosen) = object_of(of, name) else {
            return;
        };
        // A used schema's names are its own, so a field is found by its text.
        let held = |name: Sym| {
            let name = def.names.resolve(name);
            let mut fields = chosen.fields.iter();
            fields.find(|field| of.names.resolve(field.name) == name)
        };
        let own = decl.ty.and_then(|ty| object_of(def, ty));
        // Supplied by the node's own type, or asked for there already.
        let settled = |field: &FieldDef| {
            let name = of.names.resolve(field.name);
            let mut fields = own.map_or(&[][..], |own| &own.fields).iter();
            fields.any(|own| {
                def.names.resolve(own.name) == name && !matches!(own.ty, TypeExpr::Optional(_))
            })
        };
        let left_out = |field: &FieldDef| {
            let name = of.names.resolve(field.name);
            let mut fields = own.map_or(&[][..], |own| &own.fields).iter();
            fields.any(|own| def.names.resolve(own.name) == name && optional(&own.ty))
        };
        let required: Vec<&str> = (chosen.fields.iter())
            .filter(|field| {
                // One the node's own type has is empty where none is written,
                // unless that type leaves it out.
                let gathers = collects(inner_of(&field.ty).0);
                let asked = match gathers {
                    true => !optional(&field.ty) && left_out(field),
                    false => is_required(field),
                };
                asked && !settled(field)
            })
            .map(|field| of.names.resolve(field.name))
            .collect();
        if !required.is_empty() {
            self.put(2, &format!("required: {}", required.join(", ")));
        }
        for own in own.map_or(&[][..], |own| &own.fields) {
            let fallback = held(own.name).and_then(|field| field.fallback.as_ref());
            // The fallback the node's own type gives it stands before the case's.
            let answered = own.fallback.as_ref().and_then(DefaultSpec::literal);
            if let Some(value) = fallback.and_then(DefaultSpec::literal)
                && answered.is_none()
            {
                let not = match is_required(own) {
                    true => "not required",
                    false => "where left out",
                };
                let line = format!("{not}: {}, else {}", self.name(own.name), written(value));
                self.put(2, &line);
            }
        }
        let cases = decl.cases.iter().map(|case| case.property);
        let selectors: BTreeSet<Sym> = cases.collect();
        let refused: Vec<Sym> = (decl.fields.iter().chain(bound))
            .map(|field| field.name)
            .filter(|name| held(*name).is_none() && !selectors.contains(name))
            .collect();
        if !refused.is_empty() {
            let line = format!("not taken: {}", self.list(&refused));
            self.put(2, &line);
        }
        let told = Form {
            def: of,
            lines: String::new(),
            types: Types::default(),
            fields: &[],
            parent: name,
        };
        for constraint in &chosen.constraints {
            let line = told.constraint(constraint);
            self.put(2, &line);
        }
    }

    /// The lines of what a node takes. `scope` holds its children's rules.
    fn block(&mut self, depth: usize, taken: &Taken, scope: Option<ScopeId>, case: Case<'d>) {
        if !taken.arguments.is_empty() || taken.rest.is_some() {
            self.put(depth, "arguments:");
            let indexed = taken.arguments.iter().map(|(_, slot)| slot);
            for slot in indexed.chain(&taken.rest) {
                self.put(depth + 1, &format!("{}: {}", slot.spelled, slot.said));
            }
        }
        if !taken.properties.is_empty() {
            self.put(depth, "properties:");
            for slot in &taken.properties {
                self.put(depth + 1, &format!("{}: {}", slot.spelled, slot.said));
            }
        }
        self.children(depth, taken, scope, case);
        for other in &taken.others {
            self.put(depth, other);
        }
    }

    fn children(&mut self, depth: usize, taken: &Taken, scope: Option<ScopeId>, case: Case<'d>) {
        let def = self.def;
        let held = scope.and_then(|id| def.bindings.scope(id));
        let plans: Vec<(Sym, ChildPlan)> = match (held, case) {
            (None, _) => Vec::new(),
            (Some(held), None) => held
                .plans
                .iter()
                .map(|(name, plan)| (*name, *plan))
                .collect(),
            (Some(held), Some((case, _))) => (held.case_plans.iter())
                .filter_map(|(name, plans)| Some((*name, *plans.get(&case)?)))
                .collect(),
        };
        if plans.is_empty() {
            return;
        }
        // Those that fill fields first, in the order the schema has them.
        let mut order: Vec<Sym> = taken.children.iter().map(|child| child.name).collect();
        let counters = held.map_or(&[][..], |held| held.rules.counters());
        order.extend(counters.iter().map(|occurs| occurs.name));
        let mut seen = BTreeSet::new();
        order.retain(|name| seen.insert(*name));
        self.put(depth, "children:");
        for name in order {
            let Some((_, plan)) = plans.iter().find(|(held, _)| *held == name) else {
                continue;
            };
            let fills: Vec<&Child> = (taken.children.iter().filter(|c| c.name == name)).collect();
            let at = counters.iter().position(|occurs| occurs.name == name);
            let mut line = match at.map(|at| (counters[at], at)) {
                Some((occurs, at)) => {
                    let branches = held.and_then(|held| held.rules.conditional.get(&at));
                    let judged = held.and_then(|held| held.rules.judged.get(&at));
                    let ruled = (branches.map_or(&[][..], Vec::as_slice), judged);
                    let required = fills.iter().any(|child| child.required);
                    self.occurs(occurs, required, ruled, case)
                }
                None => "any number".to_owned(),
            };
            for said in fills.iter().map(|child| &child.said) {
                line.push_str(said);
            }
            if let Some(child) = fills.iter().find(|child| child.compact) {
                let _ = write!(line, "; also written {}=VALUE", self.name(child.name));
            }
            let nested = together(fills.iter().filter_map(|child| child.taken.as_ref()));
            self.put(depth + 1, &format!("{}: {line}", self.name(name)));
            match (plan, nested) {
                (ChildPlan::Nested(inner), Some(nested)) => {
                    self.block(depth + 2, &nested, Some(*inner), None);
                }
                (ChildPlan::Scalar, Some(nested)) => self.block(depth + 2, &nested, None, None),
                _ => {}
            }
        }
    }

    /// How often a child stands, in words.
    fn occurs(
        &self,
        occurs: Occurs,
        required: bool,
        (branches, judged): (&[WhenBranch], Option<&Judged>),
        case: Case<'d>,
    ) -> String {
        // A case's rule is a branch where the case holds, after one for each
        // condition of its own, which holds there too.
        let of_case = |held: &Condition| {
            case.is_some_and(|(_, case)| {
                matches!(held, Condition::Equals { property, equals }
                    if *property == case.property && *equals == case.equals)
            })
        };
        let (mut min, mut max) = (occurs.min, occurs.max);
        let mut told = judged;
        let mut conditional = String::new();
        for branch in branches {
            let when = match &branch.condition {
                held if case.is_none() => self.condition(held),
                held if of_case(held) => {
                    (min, max) = (branch.min.unwrap_or(0), branch.max);
                    told = branch.judged.as_ref().or(judged);
                    continue;
                }
                Condition::All(held) if held.first().is_some_and(of_case) => {
                    self.condition(&Condition::All(held[1..].to_vec()))
                }
                _ => continue,
            };
            let count = times(branch.min.unwrap_or(0), branch.max);
            let warned = warned(branch.min, branch.judged.as_ref().or(judged));
            let _ = write!(conditional, "; {count} when {when}{warned}");
        }
        // Where the field must be given, a missing child is an error of its.
        let least = (!required).then_some(min);
        times(min.max(u64::from(required)), max) + warned(least, told) + &conditional
    }

    fn condition(&self, held: &Condition) -> String {
        let members = |members: &[Condition], word: &str| {
            let members = members.iter().map(|member| {
                let said = self.condition(member);
                match member {
                    Condition::All(held) | Condition::Any(held) if held.len() > 1 => {
                        format!("({said})")
                    }
                    _ => said,
                }
            });
            members.collect::<Vec<_>>().join(word)
        };
        match held {
            Condition::Equals { property, equals } => self.equal(*property, equals),
            Condition::All(all) => members(all, " and "),
            Condition::Any(any) => members(any, " or "),
        }
    }

    /// The rules over several of a node's parts.
    fn rules(&mut self, decl: &NodeDecl, object: Option<&ObjectType>) {
        let mut rules: Vec<String> = Vec::new();
        for group in &decl.groups {
            let kind = match group.kind {
                GroupKind::ExactlyOne => "exactly one",
                GroupKind::AtLeastOne => "at least one",
            };
            let warns = warns(group.severity);
            rules.push(format!(
                "{kind} of the children {}{warns}",
                self.list(&group.members)
            ));
        }
        if let Some(sequence) = &decl.sequence {
            let steps = sequence.steps.iter().map(|step| {
                let names: Vec<&str> = step.alternatives.iter().map(|n| self.name(*n)).collect();
                format!("{} ({})", names.join(" or "), times(step.min, step.max))
            });
            let steps: Vec<String> = steps.collect();
            rules.push(format!("children in this order: {}", steps.join(", ")));
        }
        for rule in &decl.descendants {
            let count = times(rule.min.unwrap_or(0), rule.max);
            rules.push(format!("{} at any depth: {count}", self.name(rule.name)));
        }
        for constraint in object.map_or(&[][..], |object| &object.constraints) {
            rules.push(self.constraint(constraint));
        }
        if let Some(identity) = &decl.identity {
            let reach = match identity.scope {
                DomainScope::Reading => "unique in the reading",
                DomainScope::Document => "unique in its document",
            };
            let referenced = match identity.referenced {
                Some(rule) => {
                    let unless = rule.unless.map(|field| self.name(field));
                    let unless = unless.map(|field| format!(" unless it holds {field}"));
                    format!(
                        ", and referenced somewhere{}{}",
                        unless.unwrap_or_default(),
                        warns(rule.severity)
                    )
                }
                None => String::new(),
            };
            let (domain, by) = (self.name(identity.domain), self.list(&identity.fields));
            rules.push(format!("named in {domain} by {by}, {reach}{referenced}"));
        }
        if rules.is_empty() {
            return;
        }
        self.put(1, "rules:");
        for rule in rules {
            self.put(2, &rule);
        }
    }

    fn constraint(&self, held: &Constraint) -> String {
        let any = held
            .conditions()
            .iter()
            .map(|(field, value)| format!("{}={}", self.name(*field), chosen_by(value)));
        let any: Vec<String> = any.collect();
        let when = match any.as_slice() {
            [] => String::new(),
            any => format!(" when {}", any.join(" or ")),
        };
        let (held, severity) = held.severity();
        format!("{}{when}{}", self.ruled(held), warns(severity))
    }

    /// A constraint in words, without when it applies and what a breach of
    /// it does.
    fn ruled(&self, held: &Constraint) -> String {
        let ends = |min: &Option<u64>, max: &Option<u64>| match (min, max) {
            (Some(min), Some(max)) => format!("{min} to {max}"),
            (Some(min), None) => format!("{min} or more"),
            (None, Some(max)) => format!("at most {max}"),
            (None, None) => "any".to_owned(),
        };
        match held {
            Constraint::AllOrNone(fields) => format!("all or none of {}", self.list(fields)),
            Constraint::Requires { field, required } => {
                format!("{} only with {}", self.name(*field), self.name(*required))
            }
            Constraint::Bound { field, range } => {
                format!("{}: {}", self.name(*field), number_ends(range))
            }
            Constraint::TextLength {
                field,
                min,
                max,
                unit,
            } => {
                let ends = ends(min, max);
                format!("{}: {ends} {}", self.name(*field), unit.name())
            }
            Constraint::Matches { field, pattern } => {
                format!("{}: matching {}", self.name(*field), pattern.as_str())
            }
            Constraint::Excludes { field, pattern } => {
                let pattern = pattern.as_str();
                format!("{}: nothing in it matching {pattern}", self.name(*field))
            }
            Constraint::Length { field, min, max } => {
                format!("{}: {} of them", self.name(*field), ends(min, max))
            }
            Constraint::Distinct { field } => format!("{}: none of them twice", self.name(*field)),
            Constraint::AtMostOne(fields) => format!("at most one of {}", self.list(fields)),
            Constraint::ExactlyOneField(fields) => format!("exactly one of {}", self.list(fields)),
            Constraint::AtLeastOneField(fields) => format!("at least one of {}", self.list(fields)),
            Constraint::Warning(inner)
            | Constraint::Told {
                constraint: inner, ..
            }
            | Constraint::When {
                constraint: inner, ..
            } => self.ruled(inner),
        }
    }

    fn taken_by_fields(
        &mut self,
        fields: &'d [FieldBinding],
        object: Option<&'d ObjectType>,
    ) -> Taken {
        let mut taken = Taken::default();
        for binding in fields {
            let field = object.and_then(|object| field_of(object, binding.name));
            let Some(ty) = binding.ty.as_ref().or(field.map(|field| &field.ty)) else {
                continue;
            };
            let (inner, nullable) = inner_of(ty);
            let filled = field.and_then(|field| field.fallback.as_ref());
            let optional = matches!(ty, TypeExpr::Optional(_));
            // A number among siblings is there whatever is written.
            let numbered = (binding.sources.iter()).any(|s| matches!(s, Source::Ordinal { .. }));
            let asked = Asked {
                name: binding.name,
                ty: Some(inner),
                nullable,
                required: !optional
                    && !collects(inner)
                    && !numbered
                    && !matches!(filled, Some(DefaultSpec::Literal(_))),
                nested: false,
                field,
                ways: self.ways(&binding.sources),
            };
            for source in &binding.sources {
                self.take(&mut taken, source, &asked);
            }
        }
        taken.arguments.sort_by_key(|(at, _)| *at);
        taken
    }

    /// The sources of a field that stand for one another. Those that each
    /// add to its list do not.
    fn ways(&self, sources: &[Source]) -> Vec<String> {
        let adds = |source: &Source| {
            matches!(
                source,
                Source::Children { .. } | Source::Entries { .. } | Source::Expand { .. }
            )
        };
        if sources.iter().all(adds) {
            return Vec::new();
        }
        sources
            .iter()
            .filter_map(|source| self.way(source))
            .collect()
    }

    /// How a source is written, or where it takes a value from, in few
    /// words: what the other sources of its field say of it.
    fn way(&self, source: &Source) -> Option<String> {
        Some(match source {
            Source::Argument(at) => format!("argument {at}"),
            Source::Args => "arguments".to_owned(),
            Source::Property(name) => format!("property {}", self.name(*name)),
            Source::Child { name, .. } | Source::Children { name, .. } => {
                format!("child {}", self.name(*name))
            }
            Source::Entries { node, .. } => format!("child {}", self.name(*node)),
            Source::Context { slot, .. } => format!("the context slot {}", self.name(*slot)),
            Source::Ordinal { .. } => "its number among its siblings".to_owned(),
            Source::Parent { field } => format!("the {} of the node around it", self.name(*field)),
            Source::Expand { .. } | Source::Raw { .. } => return None,
        })
    }

    /// What `source` adds to what the node takes.
    fn take(&mut self, taken: &mut Taken, source: &'d Source, asked: &Asked<'d>) {
        let alone = asked.ways.len() < 2;
        match source {
            Source::Argument(at) => {
                let said = self.said(asked, Some(&at.to_string()), self.way(source));
                let spelled = at.to_string();
                taken.arguments.push((*at, Slot { spelled, said }));
            }
            Source::Args => {
                let of = Asked {
                    ty: element(asked.ty),
                    required: false,
                    ..clone(asked)
                };
                let said = self.said(&of, None, self.way(source));
                let spelled = "the rest".to_owned();
                taken.rest = Some(Slot {
                    spelled,
                    said: format!("any number, each {said}"),
                });
            }
            Source::Property(name) => {
                let mut spelled = String::new();
                write_name(&mut spelled, self.name(*name));
                let said = self.said(asked, Some(self.name(*name)), self.way(source));
                taken.properties.push(Slot { spelled, said });
            }
            Source::Child {
                name,
                sources,
                compact,
            }
            | Source::Children {
                name,
                sources,
                compact,
            } => {
                let many = matches!(source, Source::Children { .. });
                let ty = if many { element(asked.ty) } else { asked.ty };
                let around = std::mem::replace(&mut self.parent, *name);
                let inner =
                    (!sources.is_empty() || self.is_scalar_child(*name, around, ty)).then(|| {
                        let mut inner = Taken::default();
                        let ways = match sources.len() {
                            0 | 1 => Vec::new(),
                            _ if many => Vec::new(),
                            _ => sources.iter().filter_map(|held| self.way(held)).collect(),
                        };
                        let value = Asked {
                            name: asked.name,
                            ty,
                            nullable: asked.nullable && !many,
                            // Of many, one that names its sources and holds
                            // none of them says nothing.
                            required: sources.is_empty() || (asked.required && alone && !many),
                            nested: true,
                            field: None,
                            ways,
                        };
                        if sources.is_empty() {
                            self.take(&mut inner, &Source::Argument(0), &value);
                        }
                        for nested in sources {
                            self.take(&mut inner, nested, &value);
                        }
                        inner
                    });
                self.parent = around;
                taken.children.push(Child {
                    name: *name,
                    compact: *compact,
                    required: asked.required && alone && !many,
                    said: self.filled_by_child(asked, *name, self.way(source)),
                    taken: inner,
                });
            }
            Source::Entries { node, key, .. } => {
                let mut said = self.filled_by_child(asked, *node, self.way(source));
                let _ = write!(said, "; argument {key} is its key");
                if let Some(TypeExpr::Map(key, _) | TypeExpr::OrderedMap(key, _)) = asked.ty {
                    let _ = write!(said, ", {}", self.types.name(self.def, key));
                }
                taken.children.push(Child {
                    name: *node,
                    compact: false,
                    required: false,
                    said,
                    taken: None,
                });
            }
            Source::Context { .. } | Source::Ordinal { .. } | Source::Parent { .. } if alone => {
                let from = self.way(source).unwrap_or_default();
                taken.others.push(format!(
                    "{} is not written: it is {from}",
                    self.name(asked.name)
                ));
            }
            Source::Raw { schema, .. } => {
                let under = match schema {
                    Some(schema) => {
                        format!(", which the schema used as {} reads", self.name(*schema))
                    }
                    None => String::new(),
                };
                let required = if asked.required && alone {
                    ", required"
                } else {
                    ""
                };
                taken.others.push(format!(
                    "children block{required}: any KDL, kept as text{under}"
                ));
            }
            Source::Context { .. }
            | Source::Ordinal { .. }
            | Source::Parent { .. }
            | Source::Expand { .. } => {}
        }
    }

    /// Whether a child without a declaration carries one value: a type that
    /// one is read into, where the schema declares no node of the name under
    /// the parent.
    fn is_scalar_child(&self, name: Sym, parent: Sym, ty: Option<&TypeExpr>) -> bool {
        let mut bindings = self.def.bindings.iter();
        let declared = bindings
            .any(|(_, decl)| decl.name == name && decl.placement.parents().contains(&parent));
        !declared && ty.is_some()
    }

    /// What a child that fills a field says of it.
    fn filled_by_child(&self, asked: &Asked<'d>, child: Sym, way: Option<String>) -> String {
        let mut said = String::new();
        if asked.name != child {
            let _ = write!(said, ", for {}", self.name(asked.name));
        }
        self.qualify(&mut said, asked, way);
        said
    }

    /// A value's type and what the field says of it.
    fn said(&mut self, asked: &Asked<'d>, spelled: Option<&str>, way: Option<String>) -> String {
        let mut said = match asked.ty {
            Some(ty) => self.types.name(self.def, ty),
            None => "a value".to_owned(),
        };
        if asked.nullable {
            said.push_str(" or #null");
        }
        let name = self.name(asked.name);
        if spelled.is_some_and(|spelled| spelled != name) && !asked.nested {
            let _ = write!(said, ", the {name}");
        }
        if asked.required && asked.ways.len() < 2 {
            said.push_str(", required");
        }
        self.qualify(&mut said, asked, way);
        said
    }

    /// The other ways a field is supplied, and what its type says of it.
    fn qualify(&self, said: &mut String, asked: &Asked<'d>, way: Option<String>) {
        let others: Vec<&str> = (asked.ways.iter())
            .filter(|held| Some(*held) != way.as_ref())
            .map(String::as_str)
            .collect();
        if !others.is_empty() {
            let need = if asked.required {
                ", required here or as "
            } else {
                ", or as "
            };
            let _ = write!(said, "{need}{}", others.join(" or "));
        }
        let Some(field) = asked.field else { return };
        match &field.fallback {
            Some(DefaultSpec::Literal(value)) => {
                let _ = write!(said, ", else {}", written(value));
            }
            Some(DefaultSpec::Computed { dependencies }) => {
                let unless = if asked.required { " unless" } else { ", else" };
                let _ = write!(said, "{unless} computed from {}", dependencies.join(", "));
            }
            None => {}
        }
        if let (None, Some(value)) = (&field.fallback, &field.documented_default) {
            let _ = write!(said, ", by default {}", written(value));
        }
        said.push_str(match field.sensitivity {
            Some(Sensitivity::Secret) => ", secret",
            Some(Sensitivity::Reference) => ", which names a secret",
            None => "",
        });
        if let Some(description) = &field.description {
            let _ = write!(said, " - {}", one_line(description));
        }
    }
}

fn clone<'d>(asked: &Asked<'d>) -> Asked<'d> {
    Asked {
        ways: asked.ways.clone(),
        ..*asked
    }
}

/// The types a form names, each to be told once.
#[derive(Default)]
struct Types<'d> {
    /// In the order they are first named.
    named: VecDeque<(&'d Definition, Sym, String)>,
    seen: BTreeSet<String>,
}

impl<'d> Types<'d> {
    /// The expression as a schema writes it, its names noted to be told.
    fn name(&mut self, def: &'d Definition, ty: &'d TypeExpr) -> String {
        self.note(def, ty, "");
        ty.render(&def.names)
    }

    fn note(&mut self, def: &'d Definition, ty: &'d TypeExpr, prefix: &str) {
        match ty {
            TypeExpr::Named(name) => {
                let shown = format!("{prefix}{}", def.names.resolve(*name));
                if self.seen.insert(shown.clone()) {
                    self.named.push_back((def, *name, shown));
                }
            }
            TypeExpr::Foreign(namespace, name) => {
                let Some((foreign, id)) = def.foreign_type(*namespace, *name) else {
                    return;
                };
                let Some(decl) = foreign.types.get(id) else {
                    return;
                };
                let shown = format!("{prefix}{}", ty.render(&def.names));
                if self.seen.insert(shown.clone()) {
                    self.named.push_back((foreign, decl.name, shown));
                }
            }
            TypeExpr::Optional(inner)
            | TypeExpr::Nullable(inner)
            | TypeExpr::List(inner)
            | TypeExpr::Ref(inner) => self.note(def, inner, prefix),
            TypeExpr::Map(key, value) | TypeExpr::OrderedMap(key, value) => {
                self.note(def, key, prefix);
                self.note(def, value, prefix);
            }
            TypeExpr::Union(members) | TypeExpr::Instantiation(_, members) => {
                for member in members {
                    self.note(def, member, prefix);
                }
            }
        }
    }

    /// A line for each type named, and those they name in turn, whose
    /// value is written as one value.
    fn told(&mut self, _: &'d Definition) -> Vec<String> {
        let mut lines = BTreeMap::new();
        while let Some((def, name, shown)) = self.named.pop_front() {
            let prefix = shown.rsplit_once('.').map_or("", |(space, _)| space);
            let prefix = if prefix.is_empty() {
                String::new()
            } else {
                format!("{prefix}.")
            };
            let told = match def.types.lookup(name).and_then(|id| def.types.get(id)) {
                Some(decl) => self.kind(def, &decl.kind, &prefix),
                None => self.reference(def, name, &prefix),
            };
            if let Some(told) = told {
                lines.insert(shown.clone(), format!("{shown}: {told}"));
            }
        }
        lines.into_values().collect()
    }

    fn reference(&mut self, def: &'d Definition, name: Sym, prefix: &str) -> Option<String> {
        let decl = def.references.iter().find(|decl| decl.name == name)?;
        let targets = std::iter::once(&decl.target).chain(&decl.also_targets);
        let targets: Vec<&str> = targets.map(|sym| def.names.resolve(*sym)).collect();
        let mut told = format!("the name of a {}", targets.join(" or "));
        if let Some(codec) = decl.codec {
            let shown = format!("{prefix}{}", def.names.resolve(codec));
            let _ = write!(told, ", written as {shown}");
            if self.seen.insert(shown.clone()) {
                self.named.push_back((def, codec, shown));
            }
        }
        if decl.open_world.is_some() {
            told.push_str("; one the documents do not declare may be named too");
        }
        if let Some(severity) = decl.acyclic {
            let _ = write!(told, "; none leads back to itself{}", warns(severity));
        }
        Some(told)
    }

    fn kind(&mut self, def: &'d Definition, kind: &'d TypeKind, prefix: &str) -> Option<String> {
        Some(match kind {
            TypeKind::Builtin(_) | TypeKind::RawKdl | TypeKind::Object(_) => return None,
            TypeKind::String(string) => text(def, string),
            TypeKind::Enum(held)
                if held.members.len() == 1 && held.members[0].description.is_none() =>
            {
                format!("always {}", held.members[0].name)
            }
            TypeKind::Enum(held) => {
                let members = held.members.iter().map(|member| {
                    let description = member.description.as_deref();
                    let said = description.map(|said| format!(" ({})", one_line(said)));
                    format!("{}{}", member.name, said.unwrap_or_default())
                });
                format!("one of {}", members.collect::<Vec<_>>().join(", "))
            }
            TypeKind::Union(union) => {
                // A union a node name decides is written as nodes.
                let written = |ty: &TypeExpr| !matches!(ty, TypeExpr::Named(name) if object_of(def, *name).is_some());
                if union.variants.iter().any(|v| !written(&v.ty)) {
                    return None;
                }
                let variants = union.variants.iter().map(|variant| {
                    self.note(def, &variant.ty, prefix);
                    let ty = spelled(def, &variant.ty, prefix);
                    match &variant.prefix {
                        Some(start) => format!("{ty} where it starts with {start:?}"),
                        None => ty,
                    }
                });
                format!("one of {}", variants.collect::<Vec<_>>().join(", "))
            }
            TypeKind::Map(map) => {
                self.note(def, &map.key, prefix);
                self.note(def, &map.value, prefix);
                let key = spelled(def, &map.key, prefix);
                format!("a map from {key} to {}", spelled(def, &map.value, prefix))
            }
            TypeKind::Codec(codec) => {
                let mut told = format!("a text matching {}", one_line(&codec.pattern));
                let captures = codec.captures.iter().filter(|capture| {
                    // A text of no rule is said by the pattern.
                    capture.ty.render(&def.names) != "String"
                });
                let parts: Vec<String> = captures
                    .map(|capture| {
                        self.note(def, &capture.ty, prefix);
                        format!("{} is {}", capture.name, spelled(def, &capture.ty, prefix))
                    })
                    .collect();
                if !parts.is_empty() {
                    let _ = write!(told, ", where {}", parts.join(", "));
                }
                told
            }
            TypeKind::Asset(asset) => {
                let kind = match asset.kind {
                    AssetKind::File => "a file",
                    AssetKind::Dir => "a directory",
                };
                let mut told = format!("the path of {kind}");
                if !asset.extensions.is_empty() {
                    let _ = write!(told, " ending in .{}", asset.extensions.join(", ."));
                }
                told.push_str(match asset.base {
                    AssetBase::Document => ", from the document's directory",
                    AssetBase::Source => ", from the root",
                });
                if asset.patterns {
                    told.push_str("; a pattern may stand for several");
                }
                told
            }
        })
    }
}

/// What a string type asks of a text.
fn text(def: &Definition, string: &StringType) -> String {
    let mut rules: Vec<String> = Vec::new();
    if let Some(rule) = &string.format {
        let mut said = format!("of the format {}", rule.format.name());
        if let Some(width) = rule.width {
            let _ = write!(said, ", {width} digits");
        }
        if let Some(precision) = rule.precision {
            let _ = write!(said, ", to the {} at least", precision.name());
        }
        if !rule.schemes.is_empty() {
            let schemes: Vec<&str> = rule.schemes.iter().map(|scheme| scheme.name()).collect();
            let _ = write!(said, " ({})", schemes.join(", "));
        }
        if rule.spelling == Some(QuantitySpelling::Free) {
            said.push_str(", spelled freely");
        }
        if let Some(least) = &rule.least {
            let _ = write!(said, ", at least {least}");
        }
        rules.push(said);
    }
    if let Some(pattern) = &string.pattern {
        rules.push(format!("matching {}", one_line(&pattern.to_string())));
    }
    if let Some(validator) = &string.validator {
        rules.push(format!("checked by {}", validator.name));
    }
    if let Some(min) = string.min_length {
        let unit = if min == 1 { "character" } else { "characters" };
        rules.push(format!("of at least {min} {unit}"));
    }
    if let Some(max) = string.max_length {
        let unit = if max == 1 { "character" } else { "characters" };
        rules.push(format!("of at most {max} {unit}"));
    }
    for reference in &string.references {
        let name = def.names.resolve(reference.ty);
        rules.push(format!(
            "naming a {name} where it matches {}",
            reference.pattern
        ));
    }
    if rules.is_empty() {
        return "a text".to_owned();
    }
    format!("a text {}", rules.join(", "))
}

fn field_of(object: &ObjectType, name: Sym) -> Option<&FieldDef> {
    object.fields.iter().find(|field| field.name == name)
}

fn object_of(def: &Definition, name: Sym) -> Option<&ObjectType> {
    match &def.types.get(def.types.lookup(name)?)?.kind {
        TypeKind::Object(object) => Some(object),
        _ => None,
    }
}

/// A type as the schema that uses the one declaring it writes it: under the
/// namespace `prefix`, save what the language builds in.
fn spelled(def: &Definition, ty: &TypeExpr, prefix: &str) -> String {
    let of = |head: &str, args: &[&TypeExpr]| {
        let args: Vec<String> = args.iter().map(|arg| spelled(def, arg, prefix)).collect();
        format!("{head}<{}>", args.join(", "))
    };
    match ty {
        TypeExpr::Named(name) => {
            let decl = def.types.lookup(*name).and_then(|id| def.types.get(id));
            let built_in = decl.is_some_and(|decl| decl.site.is_none());
            let prefix = if built_in { "" } else { prefix };
            format!("{prefix}{}", def.names.resolve(*name))
        }
        TypeExpr::Optional(inner) => of("optional", &[inner]),
        TypeExpr::Nullable(inner) => of("nullable", &[inner]),
        TypeExpr::List(inner) => of("list", &[inner]),
        TypeExpr::Ref(inner) => of("ref", &[inner]),
        TypeExpr::Map(key, value) => of("map", &[key, value]),
        TypeExpr::OrderedMap(key, value) => of("ordered-map", &[key, value]),
        TypeExpr::Union(members) => of("union", &members.iter().collect::<Vec<_>>()),
        TypeExpr::Instantiation(head, args) => {
            let head = format!("{prefix}{}", def.names.resolve(*head));
            of(&head, &args.iter().collect::<Vec<_>>())
        }
        TypeExpr::Foreign(..) => format!("{prefix}{}", ty.render(&def.names)),
    }
}

fn optional(ty: &TypeExpr) -> bool {
    matches!(ty, TypeExpr::Optional(_))
}

/// Whether the type gathers what is written: one of nothing is empty.
fn collects(ty: &TypeExpr) -> bool {
    matches!(
        ty,
        TypeExpr::List(_) | TypeExpr::Map(..) | TypeExpr::OrderedMap(..)
    )
}

/// Whether a node must hold the field: nothing supplies it otherwise.
fn is_required(field: &FieldDef) -> bool {
    !matches!(field.ty, TypeExpr::Optional(_))
        && !collects(inner_of(&field.ty).0)
        && field
            .fallback
            .as_ref()
            .and_then(DefaultSpec::literal)
            .is_none()
}

/// The type a value of `ty` has, and whether it may be null.
fn inner_of(ty: &TypeExpr) -> (&TypeExpr, bool) {
    match ty {
        TypeExpr::Optional(inner) => inner_of(inner),
        TypeExpr::Nullable(inner) => (inner_of(inner).0, true),
        other => (other, false),
    }
}

fn element(ty: Option<&TypeExpr>) -> Option<&TypeExpr> {
    match ty {
        Some(TypeExpr::List(inner)) => Some(inner_of(inner).0),
        other => other,
    }
}

fn warns(severity: Severity) -> &'static str {
    match severity {
        Severity::Error => "",
        _ => " (a warning)",
    }
}

/// What a breach of how often a child occurs does, where it warns. One that
/// fills a field alone is refused twice whatever the rule says.
fn warned(min: Option<u64>, judged: Option<&Judged>) -> &'static str {
    match judged {
        Some(judged) if judged.single && min.unwrap_or(0) == 0 => "",
        Some(judged) if judged.severity != Severity::Error && judged.single => {
            " (a warning where it is missing)"
        }
        Some(judged) => warns(judged.severity),
        None => "",
    }
}

/// The ends of a number in words.
fn number_ends(range: &Range) -> String {
    let least = match (&range.min, &range.above) {
        (Some(min), _) => Some(format!("{min} or more")),
        (None, Some(above)) => Some(format!("above {above}")),
        (None, None) => None,
    };
    let most = match (&range.max, &range.below) {
        (Some(max), _) => Some(format!("at most {max}")),
        (None, Some(below)) => Some(format!("below {below}")),
        (None, None) => None,
    };
    match (&range.min, &range.max) {
        (Some(min), Some(max)) => format!("{min} to {max}"),
        _ => {
            let ends: Vec<String> = least.into_iter().chain(most).collect();
            ends.join(" and ")
        }
    }
}

fn times(min: u64, max: Option<u64>) -> String {
    match (min, max) {
        (0, None) => "any number".to_owned(),
        (0, Some(0)) => "none".to_owned(),
        (0, Some(1)) => "at most one".to_owned(),
        (1, Some(1)) => "exactly one".to_owned(),
        (1, None) => "at least one".to_owned(),
        (min, None) => format!("at least {min}"),
        (0, Some(max)) => format!("at most {max}"),
        (min, Some(max)) if min == max => format!("exactly {min}"),
        (min, Some(max)) => format!("{min} to {max}"),
    }
}

/// A value as a document writes it.
fn written(value: &Value) -> String {
    let mut out = String::new();
    match value {
        Value::Null => out.push_str("#null"),
        Value::Bool(held) => return format!("#{held}"),
        Value::Number(text) => out.push_str(text),
        Value::String(text) => write_string(&mut out, text),
        Value::List(items) => {
            let items: Vec<String> = items.iter().map(written).collect();
            return items.join(" ");
        }
        _ => out.push_str("a value of its own"),
    }
    out
}

/// The value a case or a condition names, a plain word without quotes.
fn chosen_by(value: &Value) -> String {
    let Value::String(text) = value else {
        return written(value);
    };
    let mut out = String::new();
    write_name(&mut out, text);
    out
}

/// A description on one line.
fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}
