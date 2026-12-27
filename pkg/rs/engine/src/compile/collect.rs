//! Building compiler state from a reader's input: one construct per
//! declaration, already validated by binding, so only the rules the
//! meta-schema's declarations cannot state are checked here.

use std::collections::{BTreeMap, BTreeSet};

use kdlith_diagnostic::Severity;
use kdlith_model::{FieldMerge, Value};
use kdlith_runtime::Repeated;

use crate::bindings::{
    BindingCatalog, BindingCodec, CaseRule, ChildGroup, ChildRule, Collision, Condition,
    ContextPolicy, DependentBinding, DescendantRule, DomainScope, DuplicateKeys, Effect,
    EffectGroup, EffectTarget, FieldBinding, GroupKind, GroupSourceKind, IdentityDecl, Judged,
    NodeAnnotation, NodeDecl, PathValueBinding, PendingGroupSource, Placement, ReferencedRule,
    Role, SequenceDecl, SequenceStep, SetFrom, Source, WhenBranch,
};
use crate::compile::Cx;
use crate::compile::conditions;
use crate::compile::expansions::Pending;
use crate::compile::input::{
    AnnotationInput, ChildRuleInput, ConditionInput, ConstraintInput, Construct, DefaultInput,
    DefinitionInput, DependentInput, DocumentRuleInput, EffectGroupInput, EffectInput,
    FieldBindingInput, FieldInput, ImportInput, Located, LocationsInput, MatchRuleInput,
    MemberInput, NodeInput, ProfileInput, ProviderInput, ReferenceInput, ResolutionInput,
    SequenceInput, SlotInput, SourceContextInput, SourceInput, TypeInput,
};
use crate::compile::types::{declare, field_name, format_rule, validator_use};
use crate::decode::found;
use crate::definition::{
    AccumulateOp, AnnotationDecl, CheckScope, DocumentRule, DuplicateTreatment, ImportDecl,
    LocationsDecl, MatchKind, MatchRule, MergeDuplicates, MissingRequirement, OpenWorldDecl,
    Patterns, ProfileDecl, ProviderDecl, Qualification, QualifierDecl, ReferenceDecl,
    ResolutionPolicyDecl, ResolutionSelection, SlotDecl, SlotDuplicates, SourceContextDecl,
    SourceContextMode, SourceFieldDecl,
};
use crate::diag::{
    CASE_SHADOWS_COMMON, EMPTY_WHEN_COMPOSITION, FALLBACK_LESS_WHEN_RULE, INVALID_BINDING,
    INVALID_OPEN_WORLD_ARM, INVALID_QUALIFY_FROM, LOCATION_NOT_ADMITTED, NOT_INSTALLED,
    OVERLAPPING_WHEN_BRANCHES, RAW_WITH_CHILDREN, SECOND_DEFAULT, Site, duplicate, duplicate_key,
    near_miss_note, nearest_names,
};
use crate::names::Sym;
use crate::symbols::SymbolCatalog;
use crate::syntax::parse_u64;
use crate::types::{
    AssetBase, AssetDecl, AssetKind, CaptureDef, CodecDecl, Constraint, DefaultSpec, EnumMember,
    EnumType, FieldDef, MapType, ObjectType, Range, Sensitivity, StringType, TextPattern,
    TextReference, TextUnit, TypeExpr, TypeKind, UnionType, Variant,
};

/// Read every construct of every document: the declarations imports and
/// references depend on first (profiles, the locations rule, reference
/// policies), so import locations validate against the declared rule,
/// then everything else in stream order. Each construct is sited in the
/// document that holds it.
pub(crate) fn all(cx: &mut Cx<'_>, input: &DefinitionInput) {
    let stream = stream(input);
    for (site, located) in &stream {
        let site = *site;
        match &located.item {
            Construct::Profile(input) => profile(cx, site, input),
            Construct::Locations(input) => locations_decl(cx, site, input),
            Construct::Reference(input) => reference(cx, site, input),
            _ => continue,
        }
    }
    for (site, located) in &stream {
        let site = *site;
        match &located.item {
            Construct::Type(ty) => type_decl(cx, site, ty),
            Construct::Node(input) => node(cx, site, input),
            Construct::Slot(input) => slot(cx, site, input),
            Construct::Rule(input) => rule(cx, site, input),
            Construct::Import(input) => import(cx, site, input),
            Construct::Use(input) => schema_use(cx, site, input),
            Construct::Include { owner, target, at } => include(cx, site, owner, target, *at),
            Construct::Resolution(input) => resolution(cx, site, input),
            Construct::Annotation(input) => annotation_decl(cx, site, input),
            Construct::Group(input) => {
                crate::compile::groups::declare(cx, site, &input.name, &input.nodes);
            }
            Construct::Provider(input) => provider(cx, site, input),
            Construct::SourceContext(input) => source_context(cx, site, input),
            Construct::Layout(input) => {
                cx.layout = Some(crate::bindings::LayoutDecl::from_input(input));
            }
            // Collected by the first pass above.
            Construct::Profile(_) | Construct::Locations(_) | Construct::Reference(_) => {}
        }
    }
}

/// A field declaring merge must hold a list, which a refinement appends
/// to, or a keyed collection or object, which it merges key by key; and
/// the declared resolution policy must combine values by
/// `selection=union`, the only selection that merges.
/// Called from `finish` after the expansion pass, so fields an
/// `include` spliced in are checked with the declared ones and the
/// policy is known wherever in the stream it was declared.
pub(crate) fn merge_policy(cx: &mut Cx<'_>) {
    let selection = cx.resolution.as_ref().map(|policy| policy.selection);
    let mut reported: Vec<(Site, String, String)> = Vec::new();
    for (_, decl) in cx.types.iter() {
        let (TypeKind::Object(object), Some(site)) = (&decl.kind, decl.site) else {
            continue;
        };
        for field in object.fields.iter().filter(|field| field.merge.is_some()) {
            let label = format!("field {}", cx.names.resolve(field.name));
            if !mergeable(&cx.types, &field.ty) {
                let reason =
                    "declares merge, which only a list-, map-, or object-typed field can apply";
                reported.push((site, label.clone(), reason.to_owned()));
            }
            if let Some(selection) = selection
                && selection != ResolutionSelection::Union
            {
                let reason = format!(
                    "declares merge, which only selection=union applies, and the resolution policy is selection={}",
                    selection.name()
                );
                reported.push((site, label, reason));
            }
        }
    }
    for (at, (site, label, reason)) in reported.iter().enumerate() {
        // A generic declaration's instantiations repeat its fields.
        if !reported[..at].contains(&(*site, label.clone(), reason.clone())) {
            cx.malformed(*site, label, reason);
        }
    }
}

/// Whether a field's type holds a value a union merges: a list, a
/// keyed collection, or an object, optionally absent. A nullable list
/// may hold null, which has nothing to append.
fn mergeable(types: &crate::types::TypeCatalog, ty: &TypeExpr) -> bool {
    match ty {
        TypeExpr::List(_) | TypeExpr::Map(..) | TypeExpr::OrderedMap(..) => true,
        TypeExpr::Optional(inner) => mergeable(types, inner),
        // An instantiation survives only when monomorphization did not
        // run; its head declares the kind.
        TypeExpr::Named(name) | TypeExpr::Instantiation(name, _) => types
            .lookup(*name)
            .and_then(|id| types.get(id))
            .is_some_and(|decl| matches!(decl.kind, TypeKind::Object(_) | TypeKind::Map(_))),
        _ => false,
    }
}

/// Every construct with its site, in stream order. The sort is stable,
/// so constructs sharing a position keep document order.
fn stream(input: &DefinitionInput) -> Vec<(Site, &Located<Construct>)> {
    let mut stream: Vec<(Site, &Located<Construct>)> = input
        .documents
        .iter()
        .enumerate()
        .flat_map(|(doc, document)| {
            document
                .constructs
                .iter()
                .map(move |located| (Site::new(doc, located.span), located))
        })
        .collect();
    stream.sort_by_key(|(_, located)| located.position);
    stream
}

/// One `include TARGET` among a declaring node's keyed members, recorded
/// for the expansion pass to splice at the include's position.
fn include(cx: &mut Cx<'_>, site: Site, owner: &str, target: &str, at: usize) {
    if !cx.type_name(site, &format!("include of {owner}"), target) {
        return;
    }
    cx.expansions.push(Pending {
        owner: cx.names.intern(owner),
        target: cx.names.intern(target),
        site,
        at,
    });
}

fn type_decl(cx: &mut Cx<'_>, site: Site, ty: &TypeInput) {
    let (name, parameters, kind) = match ty {
        TypeInput::String {
            name,
            parameters,
            format,
            format_message,
            pattern,
            pattern_message,
            validator,
            min_length,
            min_length_message,
            max_length,
            max_length_message,
            layout,
            references,
        } => {
            let label = format!("string {name}");
            let mut string = StringType::default();
            if let Some(rule) = format {
                string.format = format_rule(cx, site, &label, rule);
            }
            string.pattern = pattern.clone();
            let mut told = |rule: &str, message: &Option<String>, counts| {
                let message = message.as_deref().map(crate::message::folded)?;
                let at = cx.diags.type_rule(site, name, rule);
                text_message_written(cx, at, &label, (rule, &message), counts);
                Some(message)
            };
            string.format_message = told("format", format_message, false);
            string.pattern_message = told("pattern", pattern_message, false);
            string.min_length_message = told("min-length", min_length_message, true);
            string.max_length_message = told("max-length", max_length_message, true);
            if format.is_none() && format_message.is_some() {
                let reason = "its format names none, and only tells of one: write which it is";
                cx.malformed(cx.diags.type_rule(site, name, "format"), &label, reason);
            }
            if let Some(use_) = validator {
                string.validator =
                    validator_use(cx, site, &label, use_.name.clone(), use_.version.clone());
            }
            string.min_length = *min_length;
            string.max_length = *max_length;
            if let (Some(min), Some(max)) = (min_length, max_length)
                && min > max
            {
                let reason = format!("has min-length {min} above max-length {max}");
                cx.malformed(site, &label, &reason);
            }
            string.layout = layout
                .as_deref()
                .and_then(crate::types::TextLayout::from_name);
            for reference in references {
                if cx.type_name(site, &label, &reference.ty) {
                    string.references.push(TextReference {
                        ty: cx.names.intern(&reference.ty),
                        pattern: reference.pattern.clone(),
                    });
                }
            }
            (
                name.clone(),
                parameter_list(cx, site, &label, parameters),
                TypeKind::String(Box::new(string)),
            )
        }
        TypeInput::Enum {
            name,
            parameters,
            members,
        } => (
            name.clone(),
            parameter_list(cx, site, &format!("enum {name}"), parameters),
            TypeKind::Enum(EnumType {
                members: members.iter().map(member).collect(),
            }),
        ),
        TypeInput::Object {
            name,
            parameters,
            fields,
            constraints,
        } => {
            let mut built = Vec::new();
            for field in fields {
                let at = cx.diags.type_part(site, name, "field", &field.name);
                if let Some(field) = field_def(cx, at, field) {
                    built.push(field);
                }
            }
            let constraints = constraints
                .iter()
                .map(|c| constraint(cx, c))
                .collect::<Vec<_>>();
            (
                name.clone(),
                parameter_list(cx, site, &format!("object {name}"), parameters),
                TypeKind::Object(ObjectType {
                    fields: built,
                    constraints,
                }),
            )
        }
        TypeInput::Union {
            name,
            parameters,
            variants,
        } => (
            name.clone(),
            parameter_list(cx, site, &format!("union {name}"), parameters),
            TypeKind::Union(UnionType {
                variants: variants
                    .iter()
                    .filter_map(|variant| {
                        let key = &variant.discriminator;
                        let at = cx.diags.type_part(site, name, "variant", key);
                        let ty = cx.type_expr(at, &variant.ty)?;
                        Some(Variant {
                            discriminator: cx.names.intern(&variant.discriminator),
                            ty,
                            prefix: variant.prefix.clone(),
                        })
                    })
                    .collect(),
            }),
        ),
        TypeInput::Map {
            name,
            parameters,
            key,
            value,
        } => {
            let (Some(key), Some(value)) = (cx.type_expr(site, key), cx.type_expr(site, value))
            else {
                return;
            };
            (
                name.clone(),
                parameter_list(cx, site, &format!("map {name}"), parameters),
                TypeKind::Map(MapType { key, value }),
            )
        }
        TypeInput::Codec {
            name,
            parameters,
            output,
            pattern,
            captures,
            namespace,
        } => {
            let label = format!("codec {name}");
            let Some(output) = cx.type_expr(site, output) else {
                return;
            };
            let mut built: Vec<CaptureDef> = Vec::new();
            for capture in captures {
                let at = cx.diags.type_part(site, name, "capture", &capture.name);
                let Some(ty) = cx.type_expr(at, &capture.ty) else {
                    continue;
                };
                built.push(CaptureDef {
                    name: capture.name.clone(),
                    ty,
                });
            }
            let namespace = namespace.as_ref().map(|n| cx.names.intern(n));
            (
                name.clone(),
                parameter_list(cx, site, &label, parameters),
                TypeKind::Codec(CodecDecl {
                    output,
                    pattern: pattern.clone(),
                    captures: built,
                    namespace,
                }),
            )
        }
        TypeInput::Asset {
            name,
            kind,
            extensions,
            base,
            patterns,
            digest,
        } => {
            let label = format!("asset {name}");
            let Some(decl) = asset_decl(
                cx,
                site,
                &label,
                (kind.as_deref(), base.as_deref()),
                extensions,
                (*patterns, *digest),
            ) else {
                return;
            };
            (name.clone(), Vec::new(), TypeKind::Asset(decl))
        }
    };
    declare(cx, site, name, parameters, kind);
}

/// An asset type from its declared settings: `kind` defaults to `file`
/// and `base` to `document`; an extension is written without its dot.
pub(crate) fn asset_decl(
    cx: &mut Cx<'_>,
    site: Site,
    label: &str,
    (kind, base): (Option<&str>, Option<&str>),
    extensions: &[String],
    (patterns, digest): (bool, bool),
) -> Option<AssetDecl> {
    let kind = match kind {
        None => AssetKind::File,
        Some(name) => match AssetKind::from_name(name) {
            Some(kind) => kind,
            None => {
                cx.not_member(site, &format!("kind of {label}"), "AssetKind", name);
                return None;
            }
        },
    };
    let base = match base {
        None => AssetBase::Document,
        Some(name) => match AssetBase::from_name(name) {
            Some(base) => base,
            None => {
                cx.not_member(site, &format!("base of {label}"), "AssetBase", name);
                return None;
            }
        },
    };
    for extension in extensions {
        if extension.is_empty() || extension.contains(['.', '/', '\\']) {
            let reason = format!("extension {extension:?} is not a bare extension without its dot");
            cx.malformed(site, label, &reason);
            return None;
        }
    }
    if kind == AssetKind::Dir && !extensions.is_empty() {
        cx.malformed(site, label, "a dir asset admits no extensions");
        return None;
    }
    Some(AssetDecl {
        kind,
        extensions: extensions.to_vec(),
        base,
        patterns,
        digest,
    })
}

/// The parameter names a declaration carries, in order.
fn parameter_list(cx: &mut Cx<'_>, site: Site, label: &str, parameters: &[String]) -> Vec<Sym> {
    let mut out = Vec::new();
    for name in parameters {
        if !crate::type_expr::is_type_name(name) {
            let spelled = found(&Value::String(name.clone()));
            cx.mistyped(site, "the name of parameter", "TypeName", &spelled);
            continue;
        }
        let sym = cx.names.intern(name);
        if out.contains(&sym) {
            duplicate_key(&mut cx.diags, (site, site), name, label);
            continue;
        }
        out.push(sym);
    }
    out
}

fn member(member: &MemberInput) -> EnumMember {
    EnumMember {
        name: member.name.clone(),
        description: member.description.clone(),
    }
}

fn field_def(cx: &mut Cx<'_>, site: Site, field: &FieldInput) -> Option<FieldDef> {
    if !field_name(&field.name) {
        let spelled = found(&Value::String(field.name.clone()));
        cx.mistyped(site, "the key of field", "FieldName", &spelled);
        return None;
    }
    let ty = cx.type_expr(site, &field.ty)?;
    let sensitivity =
        field
            .sensitivity
            .as_deref()
            .and_then(|value| match Sensitivity::from_name(value) {
                Some(parsed) => Some(parsed),
                None => {
                    cx.not_member(site, "field.sensitivity", "Sensitivity", value);
                    None
                }
            });
    let merge = field
        .merge
        .as_deref()
        .and_then(|value| match FieldMerge::from_name(value) {
            Some(parsed) => Some(parsed),
            None => {
                cx.not_member(site, "field.merge", "MergePolicy", value);
                None
            }
        });
    let fallback = field
        .default
        .as_ref()
        .and_then(|input| default(cx, site, input));
    Some(FieldDef {
        name: cx.names.intern(&field.name),
        ty,
        description: field.description.clone(),
        documented_default: field.documented_default.clone(),
        fallback,
        sensitivity,
        merge,
    })
}

/// A field's declared default: a literal value or a computed descriptor.
/// A default that is neither, or both, is rejected loudly — the engine
/// never guesses which reading was meant.
fn default(cx: &mut Cx<'_>, site: Site, input: &DefaultInput) -> Option<DefaultSpec> {
    let label = "fallback";
    match (input.computed, &input.value) {
        (true, Some(_)) => {
            let reason = "a computed default carries no literal value";
            cx.malformed(site, label, reason);
            None
        }
        (true, None) => Some(DefaultSpec::Computed {
            dependencies: input.dependencies.clone(),
        }),
        (false, Some(value)) => Some(DefaultSpec::Literal(value.clone())),
        (false, None) => {
            let reason = "a literal default carries no value";
            cx.malformed(site, label, reason);
            None
        }
    }
}

/// A rule of a string type judges one text and knows no field, so its
/// message names the text alone, and one of a length how long it is.
fn text_message_written(
    cx: &mut Cx<'_>,
    site: Site,
    label: &str,
    (rule, message): (&str, &str),
    counts: bool,
) {
    let refused = crate::message::REFUSED;
    let reason = match crate::message::slots(message) {
        Err(reason) => reason,
        Ok(slots) => {
            let other = slots
                .iter()
                .find(|slot| slot.field != refused || slot.count && !counts);
            let Some(slot) = other else {
                return;
            };
            let count = if slot.count { ".count" } else { "" };
            let of = match rule {
                "pattern" => "a pattern's message",
                "format" => "a format's message",
                _ => "a length's message",
            };
            let known = match counts {
                false => format!("{{{refused}}} alone, the text it refuses"),
                true => format!(
                    "{{{refused}}}, the text it refuses, and {{{refused}.count}}, its number \
                     of characters, alone"
                ),
            };
            format!("names {{{}{count}}}, where {of} knows {known}", slot.field)
        }
    };
    let the = if counts { "" } else { "the " };
    cx.malformed(site, label, &format!("the message of {the}{rule} {reason}"));
}

/// What a message on a child group or a children rule may name: it is
/// judged before the node's children are read, so only what the node takes
/// from its arguments and properties, and how often the ruled child is
/// there.
struct Words<'a> {
    fields: Vec<&'a FieldBinding>,
    /// The node as written, whose bindings may be refused or a case's.
    input: &'a NodeInput,
    /// The ruled child, empty where the message is about several.
    child: &'a str,
    /// Whether the rule is about each member of a node group in turn.
    grouped: bool,
}

impl<'a> Words<'a> {
    fn of(input: &'a NodeInput, fields: &[&'a [FieldBinding]], child: &'a str) -> Words<'a> {
        let fields = fields.iter().flat_map(|some| some.iter()).collect();
        Words {
            fields,
            input,
            child,
            grouped: false,
        }
    }

    fn grouped(self) -> Words<'a> {
        let grouped = true;
        Words { grouped, ..self }
    }

    fn written(&self, cx: &mut Cx<'_>, site: Site, label: &str, (kind, message): (&str, &str)) {
        let reason = match crate::message::slots(message) {
            Err(reason) => Some(reason),
            Ok(slots) => slots.iter().find_map(|slot| self.refused(cx, slot)),
        };
        if let Some(reason) = reason {
            cx.malformed(site, label, &format!("the message of {kind} {reason}"));
        }
    }

    /// Why a placeholder names nothing the message can tell.
    fn refused(&self, cx: &Cx<'_>, slot: &crate::message::Slot<'_>) -> Option<String> {
        let name = slot.field;
        if name == self.child && (slot.count || self.grouped) {
            return None;
        }
        let sym = cx.names.get(name);
        let Some(field) = self.fields.iter().find(|field| Some(field.name) == sym) else {
            // Its binding was refused, and says so itself.
            if self.input.fields.iter().any(|held| held.name == *name) {
                return None;
            }
            if name == self.child {
                return Some(format!(
                    "names {name}, a child: {{{name}.count}} tells how many there are"
                ));
            }
            let mut cased = self.input.cases.iter().flat_map(|case| &case.fields);
            if cased.any(|held| held.name == *name) {
                return Some(format!(
                    "names {name}, which only a case binds: the rule is judged in every case"
                ));
            }
            let known = self.fields.iter().map(|held| cx.names.resolve(held.name));
            let near = near_miss_note(&nearest_names(name, known));
            let near = match near {
                Some(note) => format!(": {note}"),
                None if self.grouped => {
                    ": {child} is the member at hand, {child.count} how many there are".to_owned()
                }
                None => String::new(),
            };
            return Some(format!(
                "names {name}, a field the node does not bind{near}"
            ));
        };
        let elsewhere = field.sources.iter().any(|source| {
            !matches!(
                source,
                Source::Argument(_) | Source::Args | Source::Property(_)
            )
        });
        (elsewhere || field.sources.is_empty()).then(|| {
            format!(
                "names {name}, which does not come from the node's arguments and properties \
                 alone: nothing else is read yet where the rule is judged"
            )
        })
    }
}

fn constraint(cx: &mut Cx<'_>, input: &ConstraintInput) -> Constraint {
    match input {
        ConstraintInput::AllOrNone { fields } => {
            Constraint::AllOrNone(fields.iter().map(|f| cx.names.intern(f)).collect())
        }
        ConstraintInput::Requires { field, required } => Constraint::Requires {
            field: cx.names.intern(field),
            required: cx.names.intern(required),
        },
        ConstraintInput::Bound {
            field,
            min,
            max,
            above,
            below,
        } => Constraint::Bound {
            field: cx.names.intern(field),
            range: Range {
                min: min.clone(),
                max: max.clone(),
                above: above.clone(),
                below: below.clone(),
            },
        },
        ConstraintInput::TextLength {
            field,
            min,
            max,
            words,
        } => Constraint::TextLength {
            field: cx.names.intern(field),
            min: *min,
            max: *max,
            unit: if *words {
                TextUnit::Words
            } else {
                TextUnit::Characters
            },
        },
        ConstraintInput::Matches { field, pattern } => Constraint::Matches {
            field: cx.names.intern(field),
            pattern: TextPattern::new(pattern.clone()),
        },
        ConstraintInput::Excludes { field, pattern } => Constraint::Excludes {
            field: cx.names.intern(field),
            pattern: TextPattern::new(pattern.clone()),
        },
        ConstraintInput::Distinct { field } => Constraint::Distinct {
            field: cx.names.intern(field),
        },
        ConstraintInput::When {
            constraint: inner,
            any,
        } => Constraint::When {
            constraint: Box::new(constraint(cx, inner)),
            any: any
                .iter()
                .map(|(field, equals)| (cx.names.intern(field), equals.clone()))
                .collect(),
        },
        ConstraintInput::AtMostOne { fields } => {
            Constraint::AtMostOne(fields.iter().map(|f| cx.names.intern(f)).collect())
        }
        ConstraintInput::ExactlyOneField { fields } => {
            Constraint::ExactlyOneField(fields.iter().map(|f| cx.names.intern(f)).collect())
        }
        ConstraintInput::Length { field, min, max } => Constraint::Length {
            field: cx.names.intern(field),
            min: *min,
            max: *max,
        },
        ConstraintInput::Warning { constraint: inner } => {
            Constraint::Warning(Box::new(constraint(cx, inner)))
        }
        ConstraintInput::Told {
            constraint: inner,
            message,
        } => Constraint::Told {
            constraint: Box::new(constraint(cx, inner)),
            message: crate::message::folded(message),
        },
        ConstraintInput::AtLeastOneField { fields } => {
            Constraint::AtLeastOneField(fields.iter().map(|f| cx.names.intern(f)).collect())
        }
    }
}

fn node(cx: &mut Cx<'_>, site: Site, input: &NodeInput) {
    if input.name.is_empty() {
        cx.missing(site, "node", "name");
        return;
    }
    // Every spelling of the one declaration: labels and diagnostics name
    // them all; the declaration lands once per spelling below.
    let spellings: Vec<&str> = std::iter::once(input.name.as_str())
        .chain(input.aliases.iter().map(String::as_str))
        .collect();
    let name = spellings.join(" ");
    let label = format!("node {name}");
    let role = input.role.as_deref().and_then(Role::from_name);
    let typed = input.ty.is_some();
    let ty = input.ty.as_deref().map(|ty| cx.names.intern(ty));
    let profile = input.profile.as_deref().and_then(|profile| {
        cx.kebab(site, &label, profile, "profile name")
            .then(|| cx.names.intern(profile))
    });

    let mut fields = Vec::new();
    for field in &input.fields {
        let at = cx.diags.part(site, "field", &field.name);
        if let Some(field) = field_binding(cx, at, field, &name, typed) {
            fields.push(field);
        }
    }
    raw_conflicts(cx, site, input, &name);
    let mut children = Vec::new();
    for rule in &input.children {
        let at = cx.diags.part(site, "children", &rule.name);
        let words = Words::of(input, &[&fields], &rule.name);
        if let Some(rule) = child_rule(cx, at, rule, &name, words) {
            children.push(rule);
        }
    }
    let mut children_groups = Vec::new();
    for rule in &input.children_groups {
        let words = Words::of(input, &[&fields], crate::message::MEMBER).grouped();
        if let Some(rule) = child_rule(cx, site, rule, &name, words) {
            children_groups.push(rule);
        }
    }
    let mut effects = Vec::new();
    for group in &input.effects {
        if let Some(group) = effect_group(cx, site, group) {
            if effects
                .iter()
                .any(|g: &EffectGroup| g.target == group.target)
            {
                cx.diags.error(
                    INVALID_BINDING,
                    site,
                    &[&name, "two effect groups share one target"],
                );
                continue;
            }
            effects.push(group);
        }
    }
    if !effects.is_empty() && role != Some(Role::ContextControl) {
        cx.diags.error(
            INVALID_BINDING,
            site,
            &[&name, "only a context-control node declares effects"],
        );
    }
    let mut groups = Vec::new();
    for group in &input.groups {
        let kind = group.kind.name();
        // One name is a child that must be there: `at-least-one` says so
        // as a warning, which a child rule's bounds cannot.
        let (least, spelled) = match group.kind {
            GroupKind::AtLeastOne => (1, "at least one child"),
            _ => (2, "at least two children"),
        };
        if group.nodes.len() < least {
            let reason = format!("{kind} names {spelled}");
            cx.malformed(site, &label, &reason);
            continue;
        }
        let members: Vec<Sym> = group.nodes.iter().map(|m| cx.names.intern(m)).collect();
        if (1..members.len()).any(|at| members[..at].contains(&members[at])) {
            cx.malformed(site, &label, &format!("{kind} names a child twice"));
            continue;
        }
        let severity = match group.severity.as_deref() {
            Some("warning") => Severity::Warning,
            _ => Severity::Error,
        };
        let message = group.message.as_deref().map(crate::message::folded);
        if let Some(message) = &message {
            Words::of(input, &[&fields], "").written(cx, site, &label, (kind, message));
        }
        groups.push(ChildGroup {
            kind: group.kind,
            members,
            severity,
            message,
        });
    }
    let descendants: Vec<DescendantRule> = input
        .descendants
        .iter()
        .filter_map(|rule| descendant_rule(cx, site, rule, &name))
        .collect();
    let sequence = input
        .sequence
        .as_ref()
        .and_then(|seq| sequence_decl(cx, site, seq, &name));
    let identity = input.identity.as_ref().and_then(|identity| {
        let fields: Vec<Sym> = identity
            .fields
            .iter()
            .map(|field| cx.names.intern(field))
            .collect();
        if identity.form != "qualified-name" {
            cx.not_member(site, "compose.form", "ComposeForm", &identity.form);
            return None;
        }
        if fields.is_empty() {
            cx.malformed(site, &label, "identity composes no field");
            return None;
        }
        if !cx.kebab(site, &label, &identity.domain, "identity domain") {
            return None;
        }
        let domain = cx.names.intern(&identity.domain);
        let scope = match identity.scope.as_deref() {
            None => DomainScope::default(),
            Some(scope) => match DomainScope::from_name(scope) {
                Some(scope) => scope,
                None => {
                    cx.not_member(site, "domain.scope", "DomainScope", scope);
                    return None;
                }
            },
        };
        let referenced = identity.referenced.as_ref().map(|rule| ReferencedRule {
            severity: match rule.severity.as_deref() {
                Some("warning") => Severity::Warning,
                _ => Severity::Error,
            },
            unless: rule.unless.as_deref().map(|field| cx.names.intern(field)),
        });
        Some(IdentityDecl {
            domain,
            scope,
            referenced,
            fields,
            site,
        })
    });
    let value = input
        .value
        .as_ref()
        .and_then(|value| dependent(cx, site, value));
    let path_value = input.value_from_path.as_ref().and_then(|binding| {
        if !field_name(&binding.field) {
            let spelled = found(&Value::String(binding.field.clone()));
            cx.mistyped(site, "the field of value-from-path", "FieldName", &spelled);
            return None;
        }
        Some(PathValueBinding {
            field: cx.names.intern(&binding.field),
            site,
        })
    });
    let mut cases = Vec::new();
    let declared = site;
    let total = input.cases.len();
    for (at, case) in input.cases.iter().enumerate() {
        let site = cx.diags.nth(declared, ("cases", Some("case")), (at, total));
        if !field_name(&case.property) {
            let spelled = found(&Value::String(case.property.clone()));
            cx.mistyped(site, "the property of case", "FieldName", &spelled);
            continue;
        }
        let Some(ty) = cx.type_expr(site, &case.ty) else {
            continue;
        };
        let label = format!("case {}={:?} of node {name}", case.property, case.equals);
        let mut case_fields = Vec::new();
        for field in &case.fields {
            if is_raw(field) {
                cx.malformed(
                    site,
                    &label,
                    "a raw binding is the node's own, never a case's",
                );
                continue;
            }
            let at = cx.diags.part(site, "field", &field.name);
            let Some(field) = field_binding(cx, at, field, &label, typed) else {
                continue;
            };
            if case_fields
                .iter()
                .any(|held: &FieldBinding| held.name == field.name)
            {
                let spelled = cx.names.resolve(field.name).to_owned();
                cx.diags.error(
                    INVALID_BINDING,
                    site,
                    &[&label, &format!("field {spelled} binds twice in one case")],
                );
                continue;
            }
            case_fields.push(field);
        }
        let mut case_children = Vec::new();
        for rule in &case.children {
            let at = cx.diags.part(site, "children", &rule.name);
            let words = Words::of(input, &[&fields, &case_fields], &rule.name);
            let Some(rule) = child_rule(cx, at, rule, &label, words) else {
                continue;
            };
            if case_children
                .iter()
                .any(|held: &ChildRule| held.name == rule.name)
            {
                let spelled = cx.names.resolve(rule.name).to_owned();
                cx.diags.error(
                    INVALID_BINDING,
                    site,
                    &[
                        &label,
                        &format!("children {spelled} is ruled twice in one case"),
                    ],
                );
                continue;
            }
            case_children.push(rule);
        }
        let mut case_groups = Vec::new();
        for rule in &case.children_groups {
            let words =
                Words::of(input, &[&fields, &case_fields], crate::message::MEMBER).grouped();
            if let Some(rule) = child_rule(cx, site, rule, &label, words) {
                case_groups.push(rule);
            }
        }
        cases.push(CaseRule {
            property: cx.names.intern(&case.property),
            equals: case.equals.clone(),
            ty,
            fields: case_fields,
            children: case_children,
            children_groups: case_groups,
            site,
        });
    }
    let otherwise = input
        .otherwise
        .as_deref()
        .and_then(|ty| cx.type_expr(cx.diags.otherwise(site), ty));
    let annotations: Vec<NodeAnnotation> = input
        .annotations
        .iter()
        .map(|fact| NodeAnnotation {
            name: cx.names.intern(&fact.name),
            value: fact.value.clone(),
        })
        .collect();
    let description = input.description.clone();
    let placement = match (&input.parent, &input.parents) {
        (Some(_), Some(_)) => {
            cx.diags.error(
                INVALID_BINDING,
                site,
                &[&name, "gives both parent= and parents"],
            );
            return;
        }
        (Some(parent), None) => vec![parent.clone()],
        (None, Some(parents)) if parents.is_empty() => {
            cx.malformed(site, &label, "parents names no parent");
            return;
        }
        (None, Some(parents)) => parents.clone(),
        (None, None) => Vec::new(),
    };
    let mut under = Vec::new();
    for parent in placement {
        let sym = cx.names.intern(&parent);
        if under.contains(&sym) {
            cx.malformed(site, &label, &format!("parent {parent} listed twice"));
            return;
        }
        under.push(sym);
    }
    if typed && ty.is_none() {
        // The rejected type= is reported; its fields are not also
        // reported as untyped.
        return;
    }
    let parent_group = input.parent_group.as_deref().map(|g| cx.names.intern(g));
    // root=#true on a node placed only through a group stays marked until
    // the group expands; on a node with no parents at all it is a no-op.
    let placement = match (input.root, under.is_empty()) {
        (Some(true), true) if parent_group.is_some() => Placement::RootAndUnder(under),
        (_, true) => Placement::Root,
        (Some(true), false) => Placement::RootAndUnder(under),
        (_, false) => Placement::Under(under),
    };
    // A case binding naming what the node binds in common is ambiguous:
    // fail closed before any binding decides between them.
    for case in &cases {
        let label = format!(
            "case {}={:?} of node {name}",
            cx.names.resolve(case.property),
            case.equals
        );
        for field in &case.fields {
            if fields.iter().any(|f| f.name == field.name) {
                let spelled = cx.names.resolve(field.name).to_owned();
                cx.diags.error(
                    CASE_SHADOWS_COMMON,
                    field.site,
                    &[&spelled, &label, "names a field the node binds in common"],
                );
            }
        }
        // A case children rule naming a common one is refused where the
        // node's scope is built, beside the case bindings that consume
        // children — one check for the whole child namespace.
    }
    // Every spelling holds the one body: one declaration per spelling, in
    // the order the declaration spells them.
    for spelled in &spellings {
        cx.nodes.push(NodeDecl {
            name: cx.names.intern(spelled),
            role,
            ty,
            placement: placement.clone(),
            parent_group,
            profile,
            fields: fields.clone(),
            children: children.clone(),
            children_groups: children_groups.clone(),
            effects: effects.clone(),
            groups: groups.clone(),
            descendants: descendants.clone(),
            sequence: sequence.clone(),
            value: value.clone(),
            path_value: path_value.clone(),
            cases: cases.clone(),
            otherwise: otherwise.clone(),
            identity: identity.clone(),
            description: description.clone(),
            annotations: annotations.clone(),
            layout: input
                .layout
                .as_ref()
                .map(crate::bindings::LayoutDecl::from_input),
            site,
        });
    }
}

/// A schema-level `annotation NAME TYPE [required]` declaration: the
/// name node declarations may attach, the type every value is checked
/// against at compile, and whether the annotation is total. A name
/// declared twice is a duplicate.
fn annotation_decl(cx: &mut Cx<'_>, site: Site, input: &AnnotationInput) {
    let name = cx.names.intern(&input.name);
    if let Some(first) = cx
        .annotations
        .iter()
        .find(|decl| decl.name == name)
        .map(|decl| decl.site)
    {
        duplicate(
            &mut cx.diags,
            cx.kind,
            (site, first),
            "annotation",
            &input.name,
        );
        return;
    }
    let Some(ty) = cx.type_expr(site, &input.ty) else {
        return;
    };
    cx.annotations.push(AnnotationDecl {
        name,
        ty,
        required: input.required,
        site,
    });
}

/// One descendant rule of a node declaration.
fn descendant_rule(
    cx: &mut Cx<'_>,
    site: Site,
    input: &crate::compile::input::DescendantRuleInput,
    owner: &str,
) -> Option<DescendantRule> {
    if let (Some(min), Some(max)) = (input.min, input.max)
        && min > max
    {
        let reason = format!(
            "descendants {} has min-occurs {min} above max-occurs {max}",
            input.name
        );
        cx.diags.error(INVALID_BINDING, site, &[owner, &reason]);
        return None;
    }
    if input.max == Some(0) {
        let reason = format!("descendants {} permits no occurrence", input.name);
        cx.diags.error(INVALID_BINDING, site, &[owner, &reason]);
        return None;
    }
    Some(DescendantRule {
        name: cx.names.intern(&input.name),
        min: input.min,
        max: input.max,
        site,
    })
}

/// An ordered sequence a node declaration's children must match, with
/// absent bounds meaning exactly once.
fn sequence_decl(
    cx: &mut Cx<'_>,
    site: Site,
    input: &SequenceInput,
    owner: &str,
) -> Option<SequenceDecl> {
    let mut steps = Vec::with_capacity(input.steps.len());
    for step in &input.steps {
        let mut alternatives: Vec<Sym> = step
            .alternatives
            .iter()
            .map(|name| cx.names.intern(name))
            .collect();
        if let Some(name) = &step.name {
            alternatives.push(cx.names.intern(name));
        }
        if alternatives.is_empty() {
            let reason = "a sequence step names no node and no alternatives";
            cx.diags.error(INVALID_BINDING, site, &[owner, reason]);
            continue;
        }
        // Absent bounds mean exactly once; `min-occurs=0` makes the step
        // optional, and an absent maximum then admits it once.
        let min = step.min.unwrap_or(1);
        if step.unbounded && step.max.is_some() {
            let reason = "a sequence step gives both max-occurs and unbounded=#true";
            cx.diags.error(INVALID_BINDING, site, &[owner, reason]);
            continue;
        }
        let max = (!step.unbounded).then(|| step.max.unwrap_or_else(|| min.max(1)));
        if max == Some(0) {
            let reason = "a sequence step permits no occurrence (max-occurs 0)";
            cx.diags.error(INVALID_BINDING, site, &[owner, reason]);
            continue;
        }
        if let Some(max) = max.filter(|max| min > *max) {
            let reason = format!("a sequence step has min-occurs {min} above max-occurs {max}");
            cx.diags.error(INVALID_BINDING, site, &[owner, &reason]);
            continue;
        }
        if (1..alternatives.len()).any(|at| alternatives[..at].contains(&alternatives[at])) {
            let reason = "a sequence step names a node twice";
            cx.diags.error(INVALID_BINDING, site, &[owner, reason]);
            continue;
        }
        steps.push(SequenceStep {
            alternatives,
            min,
            max,
            site,
        });
    }
    if steps.is_empty() {
        let reason = "sequence names no step";
        cx.diags.error(INVALID_BINDING, site, &[owner, reason]);
        return None;
    }
    Some(SequenceDecl { steps, site })
}

/// A node declaration's dependent payload binding. An unknown codec
/// fails closed; a known one the reading processor does not install
/// compiles, and the binder defers its payload as a pending binding.
fn dependent(cx: &mut Cx<'_>, site: Site, input: &DependentInput) -> Option<DependentBinding> {
    let codec = match BindingCodec::from_name(&input.codec) {
        Some(parsed) => parsed,
        None => {
            cx.not_member(site, "value.codec", "BindingCodec", &input.codec);
            return None;
        }
    };
    for (spelled, what) in [
        (&input.target, "target field"),
        (&input.member, "member field"),
    ] {
        if !field_name(spelled) {
            let found = format!("string {spelled:?}");
            cx.mistyped(site, what, "FieldName", &found);
            return None;
        }
    }
    if let Some(spelled) = &input.choices {
        if !field_name(spelled) {
            let found = format!("string {spelled:?}");
            cx.mistyped(site, "choices field", "FieldName", &found);
            return None;
        }
    }
    Some(DependentBinding {
        target: cx.names.intern(&input.target),
        member: cx.names.intern(&input.member),
        choices: input
            .choices
            .as_deref()
            .map(|spelled| cx.names.intern(spelled)),
        codec,
        site,
    })
}

fn field_binding(
    cx: &mut Cx<'_>,
    site: Site,
    input: &FieldBindingInput,
    owner: &str,
    typed_owner: bool,
) -> Option<FieldBinding> {
    let name = input.name.clone();
    let label = format!("field {name} of {owner}");
    let qualify_from = input.qualify_from.as_deref().and_then(|slot| {
        cx.kebab(site, &label, slot, "qualify-from slot")
            .then(|| cx.names.intern(slot))
    });
    let ty = match &input.ty {
        Some(text) if typed_owner => {
            let reason = format!("field {name} gives a type although the node's type= declares it");
            cx.diags.error(INVALID_BINDING, site, &[owner, &reason]);
            return None;
        }
        Some(text) => Some(cx.type_expr(site, text)?),
        None if typed_owner => None,
        // A raw binding's field on an inline node is raw-kdl unless the
        // binding names its type.
        None if input
            .sources
            .iter()
            .any(|source| matches!(source, SourceInput::Raw { .. })) =>
        {
            Some(TypeExpr::Named(cx.names.intern(crate::types::RAW_KDL)))
        }
        None => {
            let reason = format!(
                "field {name} needs a type because the node has no type=: write it after the \
                 name, as in `field {name} String`"
            );
            cx.diags.error(INVALID_BINDING, site, &[owner, &reason]);
            return None;
        }
    };
    let mut sources = Vec::new();
    let mut pending_groups = Vec::new();
    for input in &input.sources {
        match input {
            SourceInput::ChildrenGroup { name } => {
                pending_groups.push(PendingGroupSource {
                    position: sources.len(),
                    name: cx.names.intern(name),
                    kind: GroupSourceKind::Children,
                    site,
                });
            }
            SourceInput::ChildGroup { name } => {
                pending_groups.push(PendingGroupSource {
                    position: sources.len(),
                    name: cx.names.intern(name),
                    kind: GroupSourceKind::Child,
                    site,
                });
            }
            _ => {
                if let Some(source) = source(cx, site, &label, input) {
                    sources.push(source);
                }
            }
        }
    }
    if sources.is_empty() && pending_groups.is_empty() {
        let reason = format!("field {name} has no source");
        cx.diags.error(INVALID_BINDING, site, &[owner, &reason]);
        return None;
    }
    let collision = input
        .collision
        .as_deref()
        .and_then(|spelled| match spelled {
            "reject" => Some(Collision::Reject),
            _ => {
                cx.not_member(site, "field.collision", "Collision", spelled);
                None
            }
        });
    let duplicate_keys = input
        .duplicate_keys
        .as_deref()
        .and_then(|spelled| match spelled {
            "reject" => Some(DuplicateKeys::Reject),
            _ => {
                cx.not_member(site, "field.duplicate-keys", "DuplicateKeys", spelled);
                None
            }
        });
    // A pending children-group reference is a spelling of the field:
    // its expansion is at least one children source. A derived source
    // is neither: it supplies the field only when nothing else does,
    // so it never needs a collision policy.
    let spellings = sources
        .iter()
        .filter(|s| {
            !matches!(
                s,
                Source::Context { .. }
                    | Source::Expand { .. }
                    | Source::Ordinal { .. }
                    | Source::Parent { .. }
            )
        })
        .count()
        + pending_groups.len();
    let alternatives = sources
        .iter()
        .filter(|s| {
            !matches!(
                s,
                Source::Context { .. }
                    | Source::Children { .. }
                    | Source::Expand { .. }
                    | Source::Ordinal { .. }
                    | Source::Parent { .. }
            )
        })
        .count();
    if alternatives > 1 && collision.is_none() {
        let reason = format!(
            "field {name} has {alternatives} alternative sources and no collision policy; no implicit precedence exists"
        );
        cx.diags.error(INVALID_BINDING, site, &[owner, &reason]);
        return None;
    }
    if duplicate_keys.is_some() && !sources.iter().any(|s| matches!(s, Source::Entries { .. })) {
        let reason = format!("field {name} sets duplicate-keys without a keyed entries source");
        cx.diags.error(INVALID_BINDING, site, &[owner, &reason]);
        return None;
    }
    let explicit = spellings > 0;
    let unpoliced = sources
        .iter()
        .any(|s| matches!(s, Source::Context { policy: None, .. }));
    if explicit && unpoliced {
        let reason = format!(
            "field {name} combines an explicit source with a context source that names no policy"
        );
        cx.diags.error(INVALID_BINDING, site, &[owner, &reason]);
        return None;
    }
    Some(FieldBinding {
        name: cx.names.intern(&name),
        ty,
        sources,
        pending_groups,
        qualify_from,
        collision,
        duplicate_keys,
        site,
    })
}

fn source(cx: &mut Cx<'_>, site: Site, label: &str, input: &SourceInput) -> Option<Source> {
    match input {
        SourceInput::Argument(index) => Some(Source::Argument(*index)),
        SourceInput::Args => Some(Source::Args),
        SourceInput::Property(name) => Some(Source::Property(cx.names.intern(name))),
        SourceInput::Child {
            name,
            sources,
            compact,
        } => Some(Source::Child {
            name: cx.names.intern(name),
            sources: nested(cx, site, label, sources),
            compact: *compact,
        }),
        SourceInput::Children {
            name,
            sources,
            compact,
        } => Some(Source::Children {
            name: cx.names.intern(name),
            sources: nested(cx, site, label, sources),
            compact: *compact,
        }),
        // The field pass peels every top-level children-group and
        // child-group reference off as a pending source before this
        // point, so one reaching here is nested inside a child or
        // children source, where no from-block source nests.
        SourceInput::ChildrenGroup { .. } => {
            cx.malformed(site, label, "children-group is a source of a from block");
            None
        }
        SourceInput::ChildGroup { .. } => {
            cx.malformed(site, label, "child-group is a source of a from block");
            None
        }
        SourceInput::Entries { node, key, value } => entries(cx, site, label, node, key, value),
        SourceInput::Expand { target, member } => {
            if !cx.type_name(site, label, target) {
                return None;
            }
            if member.is_empty() {
                let found = format!("string {member:?}");
                cx.mistyped(site, "the member of expand", "MemberName", &found);
                return None;
            }
            Some(Source::Expand {
                target: cx.names.intern(target),
                member: cx.names.intern(member),
            })
        }
        SourceInput::Context { slot, policy } => {
            let policy = match policy.as_deref() {
                None => None,
                Some("fallback") => Some(ContextPolicy::Fallback),
                Some("fixed") => Some(ContextPolicy::Fixed),
                Some(other) => {
                    cx.not_member(site, "context.policy", "ContextPolicy", other);
                    return None;
                }
            };
            Some(Source::Context {
                slot: cx.names.intern(slot),
                policy,
            })
        }
        SourceInput::Ordinal { key } => Some(Source::Ordinal {
            key: key.as_deref().map(|key| cx.names.intern(key)),
        }),
        SourceInput::Parent { field } => Some(Source::Parent {
            field: cx.names.intern(field),
        }),
        SourceInput::Raw { schema, profile } => {
            let schema = match schema {
                Some(schema) => {
                    if !crate::type_expr::is_namespace(schema) {
                        let spelled = found(&Value::String(schema.clone()));
                        cx.mistyped(site, "the schema of raw", "NamespaceName", &spelled);
                        return None;
                    }
                    Some(cx.names.intern(schema))
                }
                None => None,
            };
            let profile = match profile {
                Some(profile) => {
                    if !cx.kebab(site, label, profile, "profile name") {
                        return None;
                    }
                    Some(cx.names.intern(profile))
                }
                None => None,
            };
            Some(Source::Raw { schema, profile })
        }
    }
}

/// Whether a field binding is a raw subtree binding.
fn is_raw(field: &FieldBindingInput) -> bool {
    field
        .sources
        .iter()
        .any(|source| matches!(source, SourceInput::Raw { .. }))
}

/// The child-facing constructs a raw-bound declaration may not also
/// declare (`KDLITH-RAW001`, naming the first), a field bound by both a
/// field binding and the raw binding (`KDLITH-SCH005`), and a second
/// raw binding.
fn raw_conflicts(cx: &mut Cx<'_>, site: Site, input: &NodeInput, name: &str) {
    let mut raws = input.fields.iter().filter(|field| is_raw(field));
    let Some(raw) = raws.next() else {
        return;
    };
    if raws.next().is_some() {
        cx.malformed(
            site,
            &format!("node {name}"),
            "a node declares one raw binding",
        );
    }
    if input
        .fields
        .iter()
        .filter(|field| field.name == raw.name)
        .count()
        > 1
    {
        let reason = format!(
            "field {} is bound both by a field binding and by the raw binding",
            raw.name
        );
        cx.diags.error(INVALID_BINDING, site, &[name, &reason]);
    }
    let fed = |fields: &[FieldBindingInput], at: &str| {
        fields.iter().find_map(|field| {
            field.sources.iter().find_map(|source| {
                let what = match source {
                    SourceInput::Child { name, .. } => format!("child {name}"),
                    SourceInput::Children { name, .. } => format!("children {name}"),
                    SourceInput::Entries { node, .. } => format!("entries {node}"),
                    SourceInput::Expand { target, .. } => format!("expand {target}"),
                    SourceInput::ChildrenGroup { name } => format!("children-group {name}"),
                    SourceInput::ChildGroup { name } => format!("child-group {name}"),
                    _ => return None,
                };
                Some(format!("field {} fed by {what}{at}", field.name))
            })
        })
    };
    let ruled = |rules: &[ChildRuleInput], kind: &str, at: &str| {
        rules
            .first()
            .map(|rule| format!("{kind} rule {}{at}", rule.name))
    };
    let mut construct = (input.role.as_deref() == Some("container"))
        .then(|| "role=container".to_owned())
        .or_else(|| ruled(&input.children, "children", ""))
        .or_else(|| ruled(&input.children_groups, "children-group", ""))
        .or_else(|| fed(&input.fields, ""));
    for case in &input.cases {
        if construct.is_some() {
            break;
        }
        let at = format!(" in case {}={:?}", case.property, case.equals);
        construct = ruled(&case.children, "children", &at)
            .or_else(|| ruled(&case.children_groups, "children-group", &at))
            .or_else(|| fed(&case.fields, &at));
    }
    let construct = construct
        .or_else(|| {
            input
                .descendants
                .first()
                .map(|rule| format!("descendants rule {}", rule.name))
        })
        .or_else(|| input.sequence.as_ref().map(|_| "a sequence".to_owned()))
        .or_else(|| {
            let group = input.groups.first()?;
            Some(format!("an {} group", group.kind.name()))
        })
        .or_else(|| {
            input
                .value_from_path
                .as_ref()
                .map(|_| "value-from-path".to_owned())
        });
    if let Some(construct) = construct {
        cx.diags
            .error(RAW_WITH_CHILDREN, site, &[name, &raw.name, &construct]);
    }
}

fn nested(cx: &mut Cx<'_>, site: Site, label: &str, sources: &[SourceInput]) -> Vec<Source> {
    sources
        .iter()
        .filter_map(|input| {
            if matches!(input, SourceInput::Raw { .. }) {
                cx.malformed(site, label, "a raw binding is a node's own, never nested");
                return None;
            }
            source(cx, site, label, input)
        })
        .collect()
}

fn entries(
    cx: &mut Cx<'_>,
    site: Site,
    label: &str,
    node: &str,
    key: &str,
    value: &str,
) -> Option<Source> {
    let index = key
        .strip_prefix("arg(")
        .and_then(|rest| rest.strip_suffix(')'))
        .and_then(parse_u64);
    let Some(index) = index else {
        cx.malformed(site, label, &format!("key {key:?} is not arg(N)"));
        return None;
    };
    Some(Source::Entries {
        node: cx.names.intern(node),
        key: index,
        value: cx.names.intern(value),
    })
}

fn child_rule(
    cx: &mut Cx<'_>,
    site: Site,
    input: &ChildRuleInput,
    owner: &str,
    words: Words<'_>,
) -> Option<ChildRule> {
    let label = format!("children {}", input.name);
    // A rule with branches may refuse its fallback instances outright.
    let refusable = !input.branches.is_empty();
    if !bounds(cx, site, owner, &label, (input.min, input.max), refusable) {
        return None;
    }
    let mut branches = Vec::with_capacity(input.branches.len());
    let mut ok = true;
    for branch in &input.branches {
        let (min, max) = match branch {
            ConditionInput::When { min, max, .. }
            | ConditionInput::All { min, max, .. }
            | ConditionInput::Any { min, max, .. } => (*min, *max),
        };
        let what = format!("a when branch of {label}");
        ok &= bounds_ordered(cx, site, owner, &what, min, max);
        match condition(cx, site, owner, branch) {
            Some(condition) => branches.push(WhenBranch {
                condition,
                min,
                max,
                judged: None,
            }),
            None => ok = false,
        }
    }
    if !ok {
        return None;
    }
    if !branches.is_empty() && input.min.is_none() && input.max.is_none() {
        cx.diags
            .error(FALLBACK_LESS_WHEN_RULE, site, &[owner, &input.name]);
        return None;
    }
    if !conditions::disjoint(&branches) {
        cx.diags
            .error(OVERLAPPING_WHEN_BRANCHES, site, &[owner, &input.name]);
        return None;
    }
    let severity = match input.severity.as_deref() {
        Some("warning") => Severity::Warning,
        _ => Severity::Error,
    };
    let message = input.message.as_deref().map(crate::message::folded);
    let said = match (&input.severity, &input.message) {
        (Some(_), _) => Some("a severity"),
        (None, Some(_)) => Some("a message"),
        (None, None) => None,
    };
    let bounded = input.min.is_some() || input.max.is_some();
    if let Some(said) = said.filter(|_| !bounded) {
        cx.malformed(
            site,
            owner,
            &format!("{label} has {said} and no bound: min-occurs or max-occurs"),
        );
        return None;
    }
    if let Some(message) = &message {
        words.written(cx, site, owner, (&label, message));
    }
    Some(ChildRule {
        judged: Judged {
            severity,
            message,
            single: false,
        },
        name: cx.names.intern(&input.name),
        min: input.min,
        max: input.max,
        branches,
        site,
    })
}

/// A rule's base bounds: ordered, and admitting at least one occurrence
/// unless `refusable`. A branch may always refuse its instances outright
/// with `max-occurs=0`.
fn bounds(
    cx: &mut Cx<'_>,
    site: Site,
    owner: &str,
    label: &str,
    (min, max): (Option<u64>, Option<u64>),
    refusable: bool,
) -> bool {
    if !bounds_ordered(cx, site, owner, label, min, max) {
        return false;
    }
    if max == Some(0) && !refusable {
        let reason = format!("{label} permits no occurrence");
        cx.diags.error(INVALID_BINDING, site, &[owner, &reason]);
        return false;
    }
    true
}

fn bounds_ordered(
    cx: &mut Cx<'_>,
    site: Site,
    owner: &str,
    label: &str,
    min: Option<u64>,
    max: Option<u64>,
) -> bool {
    if let (Some(min), Some(max)) = (min, max)
        && min > max
    {
        let reason = format!("{label} has min-occurs {min} above max-occurs {max}");
        cx.diags.error(INVALID_BINDING, site, &[owner, &reason]);
        return false;
    }
    true
}

/// One condition, its combinators each composing at least one member.
fn condition(
    cx: &mut Cx<'_>,
    site: Site,
    owner: &str,
    input: &ConditionInput,
) -> Option<Condition> {
    let (members, combinator, any) = match input {
        ConditionInput::When {
            property, equals, ..
        } => {
            if !field_name(property) {
                let spelled = found(&Value::String(property.clone()));
                cx.mistyped(site, "the property of when", "FieldName", &spelled);
                return None;
            }
            return Some(Condition::Equals {
                property: cx.names.intern(property),
                equals: equals.clone(),
            });
        }
        ConditionInput::All { members, .. } => (members, "when-all", false),
        ConditionInput::Any { members, .. } => (members, "when-any", true),
    };
    if members.is_empty() {
        cx.diags
            .error(EMPTY_WHEN_COMPOSITION, site, &[owner, combinator]);
        return None;
    }
    let mut composed = Vec::with_capacity(members.len());
    for member in members {
        composed.push(condition(cx, site, owner, member)?);
    }
    Some(if any {
        Condition::Any(composed)
    } else {
        Condition::All(composed)
    })
}

fn effect_group(cx: &mut Cx<'_>, site: Site, input: &EffectGroupInput) -> Option<EffectGroup> {
    let target = match input.target.as_str() {
        "following" => EffectTarget::Following,
        "children" => EffectTarget::Children,
        other => {
            cx.not_member(site, "effects.target", "EffectTarget", other);
            return None;
        }
    };
    let mut effects = Vec::new();
    for input in &input.effects {
        if let Some(effect) = effect(cx, site, input) {
            effects.push(effect);
        }
    }
    Some(EffectGroup {
        target,
        effects,
        replace: input.replace,
        site,
    })
}

fn effect(cx: &mut Cx<'_>, site: Site, input: &EffectInput) -> Option<Effect> {
    match input {
        EffectInput::Set {
            slot,
            field,
            value,
            layer,
        } => {
            let from = match (field, value) {
                (Some(field), None) => Some(SetFrom::Field(cx.names.intern(field))),
                (None, Some(value)) => Some(SetFrom::Value(value.clone())),
                _ => {
                    cx.malformed(site, "set", "set takes exactly one of field= and value=");
                    None
                }
            };
            from.map(|from| Effect::Set {
                slot: cx.names.intern(slot),
                from,
                layer: layer.as_deref().map(|layer| cx.names.intern(layer)),
            })
        }
        EffectInput::Remove { slot } => Some(Effect::Remove {
            slot: cx.names.intern(slot),
        }),
        EffectInput::RemoveArgs { field } => Some(Effect::RemoveArgs {
            field: cx.names.intern(field),
        }),
        EffectInput::Clear { namespace } => Some(Effect::Clear {
            namespace: cx.names.intern(namespace),
        }),
        EffectInput::Handler { name } => {
            if !cx.extensions.has_handler(name) {
                cx.diags.error(NOT_INSTALLED, site, &["handler", name]);
                return None;
            }
            Some(Effect::Handler { name: name.clone() })
        }
    }
}

fn slot(cx: &mut Cx<'_>, site: Site, input: &SlotInput) {
    let Some(ty) = cx.type_expr(site, &input.ty) else {
        return;
    };
    let sym = cx.names.intern(&input.name);
    if let Some(first) = cx
        .slots
        .iter()
        .find(|slot| slot.name == sym)
        .map(|slot| slot.site)
    {
        duplicate(
            &mut cx.diags,
            cx.kind,
            (site, first),
            "context slot",
            &input.name,
        );
        return;
    }
    let namespace = input
        .namespace
        .clone()
        .map(|namespace| cx.names.intern(&namespace));
    let accumulate = input.accumulate.as_deref().and_then(|op| {
        let parsed = AccumulateOp::from_name(op).or_else(|| {
            cx.not_member(site, "slot.accumulate.op", "AccumulateOp", op);
            None
        })?;
        let shape = accumulate_shape(&ty);
        let ok = match parsed {
            AccumulateOp::Append => shape == Some(AccumulateShape::List),
            AccumulateOp::Merge => shape == Some(AccumulateShape::Map),
        };
        if !ok {
            let reason = format!(
                "slot {} declares accumulate {} but its type is not {}-typed",
                input.name,
                parsed.name(),
                match parsed {
                    AccumulateOp::Append => "list",
                    AccumulateOp::Merge => "map",
                }
            );
            cx.diags
                .error(INVALID_BINDING, site, &[&input.name, &reason]);
            return None;
        }
        Some(parsed)
    });
    let (duplicates, merge_duplicates, layers) = slot_policy(cx, site, input, accumulate);
    cx.slots.push(SlotDecl {
        name: sym,
        ty,
        namespace,
        description: input.description.clone(),
        accumulate,
        merge_duplicates,
        duplicates,
        layers,
        site,
    });
}

/// A slot's duplicate policy, merge treatment, and layer order, checked
/// against each other and its accumulation (`KDLITH-DLC005`). Absent or
/// broken, the slot keeps the fail-closed reject defaults.
fn slot_policy(
    cx: &mut Cx<'_>,
    site: Site,
    input: &SlotInput,
    accumulate: Option<AccumulateOp>,
) -> (SlotDuplicates, MergeDuplicates, Vec<Sym>) {
    const CLOSED: (SlotDuplicates, MergeDuplicates, Vec<Sym>) =
        (SlotDuplicates::Reject, MergeDuplicates::Reject, Vec::new());
    let label = format!("slot {}", input.name);
    let duplicates = match input.duplicates.as_deref() {
        None => SlotDuplicates::Reject,
        Some(name) => {
            let Some(parsed) = SlotDuplicates::from_name(name) else {
                cx.not_member(site, "slot.duplicates", "SlotDuplicates", name);
                return CLOSED;
            };
            parsed
        }
    };
    let merge_duplicates = match input.accumulate_duplicates.as_deref() {
        None => MergeDuplicates::Reject,
        Some(name) => {
            let Some(parsed) = MergeDuplicates::from_name(name) else {
                cx.not_member(site, "slot.accumulate.duplicates", "MergeDuplicates", name);
                return CLOSED;
            };
            parsed
        }
    };
    let mut ok = true;
    if input.accumulate.is_some() && duplicates != SlotDuplicates::Reject {
        // Accumulation already defines how a second value combines; a
        // slot-level policy would contradict it.
        let reason = format!(
            "an accumulating slot combines through its operation, so duplicates={} contradicts it",
            duplicates.name()
        );
        cx.malformed(site, &label, &reason);
        ok = false;
    }
    // The meta-schema's fallback spells `reject` on every accumulation, so
    // only a declared non-default treatment can contradict its operation.
    if merge_duplicates != MergeDuplicates::Reject {
        let reason = match (input.accumulate.as_deref(), accumulate) {
            (None, _) => Some("an accumulation duplicate treatment needs an accumulate operation"),
            (Some(_), Some(AccumulateOp::Append)) => Some(
                "an accumulation duplicate treatment is declared for merge only; append has no keys",
            ),
            // Merge, or an operation already reported as no member.
            _ => None,
        };
        if let Some(reason) = reason {
            cx.malformed(site, &label, reason);
            ok = false;
        }
    }
    let mut layers: Vec<Sym> = Vec::new();
    match (duplicates, input.layers.as_deref()) {
        (SlotDuplicates::Layered, None | Some([])) => {
            cx.malformed(
                site,
                &label,
                "a layered slot lists its layer order in layers",
            );
            ok = false;
        }
        (SlotDuplicates::Layered, Some(names)) => {
            for name in names {
                if !cx.kebab(site, &label, name, "layer name") {
                    ok = false;
                    continue;
                }
                let sym = cx.names.intern(name);
                if layers.contains(&sym) {
                    let reason = format!("layers lists {name} more than once");
                    cx.malformed(site, &label, &reason);
                    ok = false;
                    continue;
                }
                layers.push(sym);
            }
        }
        (_, Some(_)) => {
            let reason = format!(
                "layers is declared only by a layered slot, and this slot is duplicates={}",
                duplicates.name()
            );
            cx.malformed(site, &label, &reason);
            ok = false;
        }
        (_, None) => {}
    }
    if ok {
        (duplicates, merge_duplicates, layers)
    } else {
        CLOSED
    }
}

/// The collection shape a slot's type has, once optional and nullable
/// wrappers are stripped: accumulation is defined for list and map
/// slots only.
fn accumulate_shape(mut ty: &TypeExpr) -> Option<AccumulateShape> {
    loop {
        match ty {
            TypeExpr::Optional(inner) | TypeExpr::Nullable(inner) => ty = inner,
            TypeExpr::List(_) => return Some(AccumulateShape::List),
            TypeExpr::Map(_, _) | TypeExpr::OrderedMap(_, _) => return Some(AccumulateShape::Map),
            _ => return None,
        }
    }
}

#[derive(PartialEq, Eq)]
enum AccumulateShape {
    List,
    Map,
}

fn rule(cx: &mut Cx<'_>, site: Site, input: &DocumentRuleInput) {
    if let Some(earlier) = cx.document_rule.as_ref().map(|rule| rule.site) {
        duplicate(&mut cx.diags, cx.kind, (site, earlier), "document", "rule");
        return;
    }
    let first = input.first.as_ref().map(|names| name_list(cx, site, names));
    if first.as_ref().is_some_and(Vec::is_empty) {
        cx.malformed(site, "document", "first names no node");
    }
    let following = name_list(cx, site, &input.following);
    cx.document_rule = Some(DocumentRule {
        first,
        following,
        site,
    });
}

fn name_list(cx: &mut Cx<'_>, site: Site, names: &[String]) -> Vec<Sym> {
    let mut out: Vec<Sym> = Vec::new();
    for name in names {
        let sym = cx.names.intern(name);
        if out.contains(&sym) {
            cx.malformed(site, "document", &format!("names {name} twice"));
            continue;
        }
        out.push(sym);
    }
    out
}

fn import(cx: &mut Cx<'_>, site: Site, input: &ImportInput) {
    let Some(repeated) = Repeated::from_name(&input.repeated) else {
        cx.not_member(site, "import.repeated", "RepeatedImport", &input.repeated);
        return;
    };
    let namespace = match &input.namespace {
        Some(namespace) if cx.kebab(site, "import", namespace, "namespace") => {
            Some(cx.names.intern(namespace))
        }
        Some(_) => return,
        None => None,
    };
    if let Some(namespace) = namespace
        && let Some(first) = cx
            .imports
            .iter()
            .find(|import| import.namespace == Some(namespace))
            .map(|import| import.site)
    {
        duplicate_key(
            &mut cx.diags,
            (site, first),
            "the namespace of import",
            "document.imports",
        );
        return;
    }
    // A schema's own import locations are checked against the root's
    // locations rule here; resolution happens as the schema is read.
    if let Err(error) = crate::locations::check(&input.path, cx.locations.as_ref()) {
        cx.diags
            .error(LOCATION_NOT_ADMITTED, site, &error.values(&input.path));
        return;
    }
    cx.imports.push(ImportDecl {
        path: input.path.clone(),
        project: input.project.iter().map(|n| cx.names.intern(n)).collect(),
        repeated,
        namespace,
        site,
    });
}

/// A schema use: the used schema is read when the uses pass resolves
/// it, never merged into this one.
fn schema_use(cx: &mut Cx<'_>, site: Site, input: &crate::compile::input::UseInput) {
    if cx.kind == crate::definition::DefinitionKind::MetaSchema {
        cx.malformed(site, "use", "a meta-schema uses no other schema");
        return;
    }
    if !cx.kebab(site, "use", &input.namespace, "namespace") {
        return;
    }
    let namespace = cx.names.intern(&input.namespace);
    if let Some(first) = cx
        .uses
        .iter()
        .find(|decl| decl.namespace == namespace)
        .map(|decl| decl.site)
    {
        duplicate_key(
            &mut cx.diags,
            (site, first),
            "the namespace of use",
            "schema.uses",
        );
        return;
    }
    cx.uses.push(crate::definition::UseDecl::new(
        namespace,
        input.path.clone(),
        input.version.clone(),
        site,
    ));
}

/// A document profile: a named selection of root types.
fn profile(cx: &mut Cx<'_>, site: Site, input: &ProfileInput) {
    let label = format!("profile {}", input.name);
    if !cx.kebab(site, "profile", &input.name, "profile name") {
        return;
    }
    let name = cx.names.intern(&input.name);
    if let Some(first) = cx
        .profiles
        .iter()
        .find(|profile| profile.name == name)
        .map(|profile| profile.site)
    {
        duplicate(
            &mut cx.diags,
            cx.kind,
            (site, first),
            "profile",
            &input.name,
        );
        return;
    }
    let roots = input.roots.as_ref().map(|roots| {
        let mut out = Vec::new();
        for root in roots {
            if !cx.type_name(site, &label, root) {
                continue;
            }
            let sym = cx.names.intern(root);
            if out.contains(&sym) {
                cx.malformed(site, &label, &format!("roots allows {root} twice"));
                continue;
            }
            out.push(sym);
        }
        out
    });
    if roots.as_ref().is_some_and(Vec::is_empty) {
        cx.malformed(site, &label, "roots allows no root");
        return;
    }
    let locations = input.locations.map(|rule| locations_rule(site, rule));
    let extends = input.extends.as_deref().and_then(|parent| {
        cx.kebab(site, &label, parent, "extended profile name")
            .then(|| cx.names.intern(parent))
    });
    let rules = match profile_rules(cx, site, &label, input.rules.as_deref()) {
        Some(rules) => rules,
        None => return,
    };
    // At most one profile of a schema is the default: the first in
    // contribution order keeps the mark, and every later one is
    // rejected at its own site.
    let mut default = input.default == Some(true);
    if default
        && let Some(first) = cx
            .profiles
            .iter()
            .find(|profile| profile.default)
            .map(|profile| (profile.site, cx.names.resolve(profile.name).to_owned()))
    {
        let shown = format!("profile {}", input.name);
        let earlier = format!("profile {}", first.1);
        cx.diags.labelled(
            SECOND_DEFAULT,
            site,
            first.0,
            &[&shown, &earlier],
            "first marked default here",
        );
        default = false;
    }
    cx.profiles.push(ProfileDecl {
        name,
        extends,
        default,
        roots,
        locations,
        rules,
        site,
    });
}

/// A profile's declared match rules, in written order; `None` when the
/// block is malformed. A `match` block holding no rule would select
/// nothing, so it is malformed rather than silently inert.
fn profile_rules(
    cx: &mut Cx<'_>,
    site: Site,
    label: &str,
    rules: Option<&[MatchRuleInput]>,
) -> Option<Vec<MatchRule>> {
    let Some(rules) = rules else {
        return Some(Vec::new());
    };
    if rules.is_empty() {
        cx.malformed(site, label, "match holds no rule");
        return None;
    }
    let mut out = Vec::with_capacity(rules.len());
    for rule in rules {
        let Some(kind) = MatchKind::from_name(&rule.kind) else {
            cx.malformed(
                site,
                label,
                &format!("match rule {} is not a rule", rule.kind),
            );
            return None;
        };
        out.push(MatchRule::new(kind, rule.text.clone()));
    }
    Some(out)
}

/// The schema root's locations rule: one per schema, across every
/// contributing document, as the document rule is.
fn locations_decl(cx: &mut Cx<'_>, site: Site, input: &LocationsInput) {
    if let Some(earlier) = cx.locations.as_ref().map(|rule| rule.site) {
        duplicate(&mut cx.diags, cx.kind, (site, earlier), "locations", "rule");
        return;
    }
    cx.locations = Some(locations_rule(site, *input));
}

fn locations_rule(site: Site, input: LocationsInput) -> LocationsDecl {
    LocationsDecl {
        patterns: Patterns {
            star: input.star,
            doublestar: input.doublestar,
            braces: input.braces,
        },
        allow_empty: input.allow_empty,
        site,
    }
}

/// A named reference type.
fn reference(cx: &mut Cx<'_>, site: Site, input: &ReferenceInput) {
    let label = format!("reference {}", input.name);
    if !cx.type_name(site, "reference", &input.name) {
        return;
    }
    let name = cx.names.intern(&input.name);
    if let Some(first) = cx
        .references
        .iter()
        .find(|reference| reference.name == name)
        .map(|reference| reference.site)
    {
        duplicate(
            &mut cx.diags,
            cx.kind,
            (site, first),
            "reference",
            &input.name,
        );
        return;
    }
    if !cx.type_name(site, &label, &input.target) {
        return;
    }
    let target = cx.names.intern(&input.target);
    let mut also_targets = Vec::new();
    for also in input
        .also_target
        .as_deref()
        .unwrap_or_default()
        .split_whitespace()
    {
        if !cx.type_name(site, &label, also) {
            return;
        }
        let also = cx.names.intern(also);
        if also != target && !also_targets.contains(&also) {
            also_targets.push(also);
        }
    }
    let codec = input.codec.as_deref().and_then(|codec| {
        cx.type_name(site, &label, codec)
            .then(|| cx.names.intern(codec))
    });
    // A codec's namespace metadata is consumed here: a decoded identity
    // belongs to that reference namespace.
    let namespace = codec.and_then(|codec| {
        cx.types
            .lookup(codec)
            .and_then(|id| cx.types.get(id))
            .and_then(|decl| match &decl.kind {
                TypeKind::Codec(codec) => codec.namespace,
                _ => None,
            })
    });
    let lookup = input.lookup.as_deref().and_then(|lookup| {
        cx.kebab(site, &label, lookup, "lookup domain")
            .then(|| cx.names.intern(lookup))
    });
    let qualify_from = input.qualify_from.as_deref().and_then(|slot| {
        cx.kebab(site, &label, slot, "qualify-from slot")
            .then(|| cx.names.intern(slot))
    });
    let qualification = match Qualification::from_name(&input.qualification) {
        Some(qualification) => qualification,
        None => {
            cx.not_member(
                site,
                "reference.qualification",
                "Qualification",
                &input.qualification,
            );
            return;
        }
    };
    let mut qualifiers = Vec::new();
    for qualifier in &input.qualifiers {
        if !field_name(&qualifier.name) {
            let found = found(&Value::String(qualifier.name.clone()));
            cx.mistyped(site, "the name of qualifier", "FieldName", &found);
            continue;
        }
        if let Some(field) = qualifier.from_field.as_deref()
            && !field_name(field)
        {
            let found = found(&Value::String(field.to_owned()));
            cx.mistyped(site, "the from-field of qualifier", "FieldName", &found);
            continue;
        }
        // A qualifier declares exactly one of a type and a from-field.
        if qualifier.ty.is_some() && qualifier.from_field.is_some() {
            cx.malformed(
                site,
                &label,
                "declares a qualifier naming both a type and a from-field; one qualifier declares exactly one",
            );
            continue;
        }
        let ty = qualifier
            .ty
            .as_deref()
            .and_then(|ty| cx.type_expr(site, ty));
        if qualifier.ty.is_some() && ty.is_none() {
            // The type expression's own diagnostic reported it.
            continue;
        }
        if ty.is_none() && qualifier.from_field.is_none() {
            cx.malformed(
                site,
                &label,
                "declares a qualifier naming neither a type nor a from-field",
            );
            continue;
        }
        qualifiers.push(QualifierDecl {
            name: cx.names.intern(&qualifier.name),
            ty,
            from_field: qualifier
                .from_field
                .as_deref()
                .map(|field| cx.names.intern(field)),
            required: qualifier.required,
            site,
        });
    }
    let mut open_world = None;
    if let Some(arm) = &input.open_world {
        if !field_name(&arm.system_member) {
            let found = found(&Value::String(arm.system_member.clone()));
            cx.mistyped(site, "the system-member of open-world", "FieldName", &found);
        } else {
            let values: Vec<String> = arm.values.split_whitespace().map(str::to_owned).collect();
            if values.is_empty() {
                let reason = "the arm declares no values";
                cx.diags
                    .error(INVALID_OPEN_WORLD_ARM, site, &[&input.name, reason]);
            }
            open_world = Some(OpenWorldDecl {
                // Anchored to the target's identity by `open_world_arms`,
                // which sees the bindings; the member stands in until
                // then and an arm that cannot anchor is dropped there.
                system_field: cx.names.intern(&arm.system_member),
                identity_len: 0,
                system_member: cx.names.intern(&arm.system_member),
                values,
                site,
            });
        }
    }
    cx.references.push(ReferenceDecl {
        name,
        target,
        also_targets,
        codec,
        namespace,
        lookup,
        qualification,
        qualify_from,
        qualifiers,
        open_world,
        acyclic: (input.acyclic.as_ref()).map(|rule| match rule.severity.as_deref() {
            Some("warning") => Severity::Warning,
            _ => Severity::Error,
        }),
        site,
    });
}

/// The object types a node binds as: its own, and those its cases select.
fn objects_of<'c>(cx: &'c Cx<'_>, node: &NodeDecl) -> Vec<&'c ObjectType> {
    let selected = node.cases.iter().map(|case| &case.ty);
    let selected = selected.chain(node.otherwise.as_ref());
    let selected = selected.filter_map(|ty| match ty {
        TypeExpr::Named(name) => Some(*name),
        _ => None,
    });
    node.ty
        .into_iter()
        .chain(selected)
        .filter_map(|ty| match &cx.types.get(cx.types.lookup(ty)?)?.kind {
            TypeKind::Object(object) => Some(object),
            _ => None,
        })
        .collect()
}

/// The first field a node's identity is composed of that neither the node
/// nor a type it binds as declares, so that no document gives it.
fn unknown_part(cx: &Cx<'_>, node: &NodeDecl) -> Option<Sym> {
    let identity = node.identity.as_ref()?;
    let mut parts = identity.fields.iter().copied();
    parts.find(|part| !names_field(cx, node, *part))
}

/// Whether the node, or a type it binds as, declares a field.
fn names_field(cx: &Cx<'_>, node: &NodeDecl, name: Sym) -> bool {
    let cased = node.cases.iter().flat_map(|case| &case.fields);
    let mut bound = node.fields.iter().chain(cased);
    let objects = objects_of(cx, node);
    let mut declared = objects.iter().flat_map(|object| &object.fields);
    bound.any(|field| field.name == name) || declared.any(|field| field.name == name)
}

/// Whether every type the node binds as requires a field, or gives it a
/// value where none is written. A list or a map may be empty, and one may
/// be what a codec makes.
fn always_held(cx: &Cx<'_>, node: &NodeDecl, name: Sym) -> bool {
    let objects = objects_of(cx, node);
    !objects.is_empty()
        && objects.iter().all(|object| {
            let mut fields = object.fields.iter();
            fields.any(|field| {
                let mut ty = &field.ty;
                let mut optional = false;
                let mut nullable = false;
                while let TypeExpr::Optional(inner) | TypeExpr::Nullable(inner) = ty {
                    optional |= matches!(ty, TypeExpr::Optional(_));
                    nullable |= matches!(ty, TypeExpr::Nullable(_));
                    ty = inner;
                }
                // One computed from other fields may hold nothing yet.
                let literal = field.fallback.as_ref().and_then(|held| held.literal());
                let whole = match ty {
                    TypeExpr::Named(name) => {
                        let decl = cx.types.lookup(*name).and_then(|id| cx.types.get(id));
                        let kind = decl.map(|decl| &decl.kind);
                        !matches!(kind, Some(TypeKind::Map(_) | TypeKind::Codec(_)))
                    }
                    TypeExpr::Ref(_) => true,
                    _ => false,
                };
                field.name == name && whole && !nullable && (!optional || literal.is_some())
            })
        })
}

/// The first field a node's identity is composed of that its type, or a
/// type its cases select, declares secret.
fn secret_part(cx: &Cx<'_>, node: &NodeDecl) -> Option<Sym> {
    let identity = node.identity.as_ref()?;
    let objects = objects_of(cx, node);
    let secret = |part: Sym| {
        let mut fields = objects.iter().flat_map(|object| &object.fields);
        fields.any(|field| field.name == part && field.sensitivity == Some(Sensitivity::Secret))
    };
    identity.fields.iter().copied().find(|part| secret(*part))
}

/// The rules each identity domain and each reference inside a text must
/// meet across declarations: one domain has one scope and one
/// `referenced` rule, a domain that demands references is one some
/// reference type looks up, and a text's reference names a declared
/// reference type that reads a spelling.
pub(crate) fn identity_rules(cx: &mut Cx<'_>, bindings: &BindingCatalog) {
    // A type is known to its last field once its includes are read.
    let whole = cx.scope == CheckScope::Complete && !cx.diags.has_errors();
    let mut held: BTreeMap<Sym, (&IdentityDecl, Sym)> = BTreeMap::new();
    let mut demands: Vec<(Sym, Vec<Sym>, Option<ReferencedRule>, Sym)> = Vec::new();
    for (_, node) in bindings.iter() {
        let Some(identity) = &node.identity else {
            continue;
        };
        let label = format!("node {}", cx.names.resolve(node.name));
        let domain = cx.names.resolve(identity.domain).to_owned();
        if whole && let Some(part) = unknown_part(cx, node) {
            let near = super::link::near_fields(cx, node, part);
            let part = format!("{} of the identity of {label}", cx.names.resolve(part));
            super::link::unresolved_near(cx, identity.site, "field", &part, &near);
            continue;
        }
        if let Some(role) = node.role.filter(|role| *role != Role::Declaration) {
            // Such a node registers nothing, so its block holds for
            // nothing, and a reference to its domain never resolves.
            let reason = format!(
                "composes an identity, and a node of the role {} registers none: only one of \
                 the role declaration, or of no role, does",
                role.name()
            );
            cx.malformed(identity.site, &label, &reason);
            continue;
        }
        if whole && let Some(field) = identity.referenced.and_then(|rule| rule.unless) {
            let named = cx.names.resolve(field).to_owned();
            if !names_field(cx, node, field) {
                let near = super::link::near_fields(cx, node, field);
                let part = format!("{named} of the referenced rule of {label}");
                super::link::unresolved_near(cx, identity.site, "field", &part, &near);
                continue;
            }
            if always_held(cx, node, field) {
                let reason = format!(
                    "says referenced unless={named}, a field that always holds something, so \
                     the rule never applies"
                );
                cx.malformed(identity.site, &label, &reason);
                continue;
            }
        }
        // The name of an item, and the one it carries for a node within
        // it, is printed, so none is made of what may not be.
        if let Some(secret) = secret_part(cx, node) {
            let secret = cx.names.resolve(secret).to_owned();
            cx.malformed(
                identity.site,
                &label,
                &format!("composes an identity of the secret field {secret}"),
            );
            continue;
        }
        let (first, holder) = *held.entry(identity.domain).or_insert((identity, node.name));
        // What a declaration must be is read off its type, so the nodes of
        // one type say it alike.
        let types = node.bound_types();
        let clash = demands.iter().find(|(domain, bound, referenced, _)| {
            *domain == identity.domain
                && *referenced != identity.referenced
                && (types.is_empty()
                    || bound.is_empty()
                    || types.iter().any(|ty| bound.contains(ty)))
        });
        let clash = clash.map(|(.., holder)| *holder);
        demands.push((identity.domain, types, identity.referenced, node.name));
        if first.scope != identity.scope || clash.is_some() {
            let (rule, holder) = match clash {
                Some(holder) if first.scope == identity.scope => ("referenced rule", holder),
                _ => ("scope", holder),
            };
            let holder = cx.names.resolve(holder).to_owned();
            cx.malformed(
                identity.site,
                &label,
                &format!(
                    "gives the identity domain {domain} another {rule} than node {holder} does"
                ),
            );
            continue;
        }
        let looked_up = cx
            .references
            .iter()
            .any(|reference| reference.lookup.unwrap_or(reference.target) == identity.domain);
        if identity.referenced.is_some() && !looked_up {
            cx.malformed(
                identity.site,
                &label,
                &format!("no reference type looks up the identity domain {domain}, so none can reference it"),
            );
        }
    }
    let mut wrong = Vec::new();
    for (_, decl) in cx.types.iter() {
        let TypeKind::String(string) = &decl.kind else {
            continue;
        };
        for reference in &string.references {
            let ty = cx.names.resolve(reference.ty);
            let declared = cx.references.iter().find(|held| held.name == reference.ty);
            let reason = match declared {
                None => format!("references {ty}, which is no declared reference type"),
                Some(declared) if declared.codec.is_none() => {
                    format!("references {ty}, which declares no codec to read a spelling with")
                }
                Some(_) => match regex::Regex::new(&reference.pattern) {
                    Err(error) => {
                        let fault = crate::pattern::fault_in(&reference.pattern, &error);
                        format!("the match of {ty} is no pattern: {fault}")
                    }
                    Ok(pattern) if pattern.is_match("") => {
                        format!("the match of {ty} admits an empty text")
                    }
                    Ok(_) => continue,
                },
            };
            let label = format!("string {}", cx.names.resolve(decl.name));
            wrong.extend(decl.site.map(|site| (site, label, reason)));
        }
    }
    for (site, label, reason) in wrong {
        cx.malformed(site, &label, &reason);
    }
}

/// Every open-world arm a reference type declares: each is anchored to
/// the outermost identity field of its target's composition, and an
/// unanchorable arm is reported under complete checking and dropped so
/// it never admits anything. When the outermost field's or its declared
/// qualifier's type names a reference type, the member and values are
/// checked against that reference's target; otherwise the declaration
/// is named only in the data, and the link stage reads the member off
/// the declaration it finds.
pub(crate) fn open_world_arms(cx: &mut Cx<'_>, bindings: &BindingCatalog) {
    for index in 0..cx.references.len() {
        let (target, name) = {
            let reference = &cx.references[index];
            (
                reference.target,
                cx.names.resolve(reference.name).to_owned(),
            )
        };
        let Some(arm) = cx.references[index].open_world.clone() else {
            continue;
        };
        let Some((system_field, identity_len)) = outermost_identity(bindings, target) else {
            if cx.scope == CheckScope::Complete {
                let reason = format!(
                    "target {} composes no identity, so no outermost segment names the declaration an unresolved reference admits",
                    cx.names.resolve(target)
                );
                cx.diags
                    .error(INVALID_OPEN_WORLD_ARM, arm.site, &[&name, &reason]);
            }
            cx.references[index].open_world = None;
            continue;
        };
        if cx.scope == CheckScope::Complete
            && let Some(qualifiers) = cx.references[index]
                .qualifiers
                .iter()
                .find(|qualifier| qualifier.name == system_field)
                .and_then(|qualifier| qualifier.ty.as_ref())
            && let Some(holder) = system_member_type(cx, target, system_field, qualifiers)
            && let Some(reason) = member_reason(cx, holder, &arm)
        {
            cx.diags
                .error(INVALID_OPEN_WORLD_ARM, arm.site, &[&name, &reason]);
        }
        let arm = &mut cx.references[index].open_world;
        if let Some(arm) = arm {
            arm.system_field = system_field;
            arm.identity_len = identity_len;
        }
    }
}

/// The types a reference type names as its targets are declared: no
/// declaration could be of another. The domain it looks names up in is
/// one some node registers one of them in: it would resolve nothing
/// otherwise.
pub(crate) fn reference_targets(
    cx: &mut Cx<'_>,
    bindings: &BindingCatalog,
    symbols: &SymbolCatalog,
) {
    let mut missing = Vec::new();
    let mut empty = Vec::new();
    let mut domains: BTreeSet<Sym> = symbols
        .declarations()
        .iter()
        .chain(symbols.nested())
        .map(|declared| declared.domain)
        .collect();
    // A declaration without an identity block registers under the type
    // its case selects.
    for declared in symbols.declarations() {
        if declared.identity.is_none()
            && let Some(node) = bindings.get(declared.node)
        {
            domains.extend(node.registered_types());
        }
    }
    let targeted = |domain: Sym, targets: &[Sym]| {
        let mut declared = (symbols.declarations().iter()).chain(symbols.nested());
        declared.any(|held| {
            let Some(node) = bindings.get(held.node) else {
                return true;
            };
            let bound = node.registered_types();
            let within =
                held.domain == domain || held.identity.is_none() && bound.contains(&domain);
            // A node without a type registers under its own name.
            within && (bound.is_empty() || bound.iter().any(|ty| targets.contains(ty)))
        })
    };
    let mut elsewhere = Vec::new();
    for reference in &cx.references {
        let targets = std::iter::once(&reference.target).chain(&reference.also_targets);
        for target in targets.filter(|target| cx.types.lookup(**target).is_none()) {
            missing.push((reference.site, cx.names.resolve(*target).to_owned()));
        }
        let domain = reference.lookup.unwrap_or(reference.target);
        if !domains.contains(&domain) {
            empty.push((reference.site, reference.name, domain));
            continue;
        }
        let targets: Vec<Sym> = std::iter::once(reference.target)
            .chain(reference.also_targets.iter().copied())
            .collect();
        // What its open-world arm takes is linked without a declaration.
        if reference.open_world.is_none() && !targeted(domain, &targets) {
            let mut right: Vec<Sym> = domains.iter().copied().collect();
            right.retain(|domain| targeted(*domain, &targets));
            elsewhere.push((reference.site, reference.name, domain, targets, right));
        }
    }
    if missing.is_empty() {
        let mut known: Vec<&str> = domains.iter().map(|name| cx.names.resolve(*name)).collect();
        known.sort_unstable();
        let known = match known.as_slice() {
            [] => "no node registers a name in any".to_owned(),
            known => format!("nodes register in: {}", known.join(", ")),
        };
        let empty: Vec<_> = empty
            .into_iter()
            .map(|(site, name, domain)| {
                let label = format!("reference {}", cx.names.resolve(name));
                let domain = cx.names.resolve(domain);
                let reason = format!(
                    "looks names up in the domain {domain}, which no node registers a name \
                     in ({known})"
                );
                (site, label, reason)
            })
            .collect();
        let shown = |names: &[Sym]| {
            let mut names: Vec<&str> = names.iter().map(|name| cx.names.resolve(*name)).collect();
            names.sort_unstable();
            names.join(", ")
        };
        let elsewhere = elsewhere
            .into_iter()
            .map(|(site, name, domain, targets, right)| {
                let label = format!("reference {}", cx.names.resolve(name));
                let targets_replaced = bindings.iter().any(|(_, node)| {
                    node.role == Some(Role::Declaration)
                        && node.ty.is_some_and(|ty| targets.contains(&ty))
                });
                let targets = shown(&targets);
                let right = match right.as_slice() {
                    [] if targets_replaced => format!(
                        "a node of type {targets} registers as the type its case selects, never \
                         as {targets}: name those types with target or \
                         also-target"
                    ),
                    [] => format!("no node of type {targets} registers a name"),
                    right => format!("nodes of type {targets} register in: {}", shown(right)),
                };
                let domain = cx.names.resolve(domain);
                let reason = format!(
                    "looks names up in the domain {domain}, where no node of type {targets} \
                 registers one ({right})"
                );
                (site, label, reason)
            });
        let empty: Vec<_> = empty.into_iter().chain(elsewhere).collect();
        for (site, label, reason) in empty {
            cx.malformed(site, &label, &reason);
        }
    }
    for (site, name) in missing {
        super::link::unresolved(cx, site, "type", &name);
    }
}

/// Every `qualify-from`, on a reference type or on a field binding,
/// names a declared context slot whose type admits only strings: the
/// slot supplies the qualifier an unqualified reference omits, so
/// nothing else can come from it. A `qualify-from` naming no declared
/// slot, or a slot holding anything but strings, is rejected loudly,
/// never silently dropped.
pub(crate) fn qualify_from_slots(
    cx: &mut Cx<'_>,
    bindings: &BindingCatalog,
    symbols: &SymbolCatalog,
) {
    for index in 0..cx.references.len() {
        let (what, slot, site) = {
            let reference = &cx.references[index];
            (
                format!("reference {}", cx.names.resolve(reference.name)),
                reference.qualify_from,
                reference.site,
            )
        };
        if let Some(slot) = slot {
            check_qualify_slot(cx, symbols, site, &what, slot);
        }
    }
    for (_, decl) in bindings.iter() {
        let node = cx.names.resolve(decl.name).to_owned();
        for field in &decl.fields {
            let Some(slot) = field.qualify_from else {
                continue;
            };
            let what = format!("field {} of node {}", cx.names.resolve(field.name), node);
            check_qualify_slot(cx, symbols, field.site, &what, slot);
        }
    }
}

/// One `qualify-from` slot reference: declared, and string-valued.
fn check_qualify_slot(cx: &mut Cx<'_>, symbols: &SymbolCatalog, site: Site, what: &str, slot: Sym) {
    let Some(decl) = cx.slots.iter().find(|decl| decl.name == slot) else {
        let spelled = cx.names.resolve(slot).to_owned();
        let reason = format!("names no declared context slot ({spelled})");
        cx.diags.error(INVALID_QUALIFY_FROM, site, &[what, &reason]);
        return;
    };
    if !super::link::admits_only_strings(cx, symbols, &decl.ty, 0) {
        let spelled = cx.names.resolve(slot).to_owned();
        let reason =
            format!("names context slot {spelled}, whose type admits values other than strings");
        cx.diags.error(INVALID_QUALIFY_FROM, site, &[what, &reason]);
    }
}

/// Whether `ty` is a reference: `ref<T>` or a declared reference type,
/// optionally wrapped. An ordinal key keys on the reference's composed
/// text, as an identity segment does.
fn names_reference(symbols: &SymbolCatalog, ty: &TypeExpr) -> bool {
    match ty {
        TypeExpr::Optional(inner) => names_reference(symbols, inner),
        TypeExpr::Ref(inner) => matches!(inner.as_ref(), TypeExpr::Named(_)),
        TypeExpr::Named(name) => symbols.reference(*name).is_some(),
        _ => false,
    }
}

/// Every sibling qualifier of every reference: a `from-field` qualifier
/// belongs to an `explicit-or-sibling` reference (which declares at
/// least one), names the next leading identity field of its target's
/// composition in declaration order, and names a field every object
/// type holding the reference declares as a reference — never the
/// field holding the qualified reference itself. The combined
/// contribution must exactly cover the target's leading identity
/// fields, so a qualifier naming a later or unknown field is rejected,
/// never silently re-ordered.
pub(crate) fn sibling_qualifiers(
    cx: &mut Cx<'_>,
    bindings: &BindingCatalog,
    symbols: &SymbolCatalog,
) {
    for index in 0..cx.references.len() {
        let (name, qualification, target, site) = {
            let reference = &cx.references[index];
            (
                reference.name,
                reference.qualification,
                reference.target,
                reference.site,
            )
        };
        let construct = format!("reference {}", cx.names.resolve(name));
        let from_fields: Vec<(Sym, Sym)> = cx.references[index]
            .qualifiers
            .iter()
            .filter_map(|qualifier| qualifier.from_field.map(|field| (qualifier.name, field)))
            .collect();
        if from_fields.is_empty() {
            if qualification == Qualification::ExplicitOrSibling {
                cx.malformed(
                    site,
                    &construct,
                    "qualifies from a sibling field but declares no qualifier with from-field",
                );
            }
            continue;
        }
        if qualification != Qualification::ExplicitOrSibling {
            cx.malformed(
                site,
                &construct,
                "declares a from-field qualifier under a qualification that takes no sibling field",
            );
            continue;
        }
        let holders: Vec<Sym> = holding_types(cx, name);
        for holder in holders {
            for (_, field) in &from_fields {
                let spelled = cx.names.resolve(*field).to_owned();
                let ty_name = cx.names.resolve(holder).to_owned();
                let what = format!("the from-field {spelled} of type {ty_name}");
                let Some(ty) = object_field(cx, holder, *field) else {
                    let reason = format!("{what} is not declared by the holding type");
                    cx.malformed(site, &construct, &reason);
                    continue;
                };
                if names_this(ty, name) {
                    let reason = format!("{what} holds the qualified reference itself");
                    cx.malformed(site, &construct, &reason);
                    continue;
                }
                if !names_reference(symbols, ty) {
                    let reason = format!("{what} is not a reference field");
                    cx.malformed(site, &construct, &reason);
                }
            }
        }
        sibling_tiling(cx, bindings, site, &construct, target, &from_fields);
    }
}

/// Every object type declaring a field of one reference type, through
/// any optional, nullable, or list wrapper.
fn holding_types(cx: &Cx<'_>, reference: Sym) -> Vec<Sym> {
    cx.types
        .iter()
        .filter_map(|(_, decl)| {
            let TypeKind::Object(object) = &decl.kind else {
                return None;
            };
            object
                .fields
                .iter()
                .any(|def| names_this(&def.ty, reference))
                .then_some(decl.name)
        })
        .collect()
}

/// Whether a type expression, through any optional, nullable, or list
/// wrapper, names one reference type.
fn names_this(ty: &TypeExpr, reference: Sym) -> bool {
    match ty {
        TypeExpr::Optional(inner) | TypeExpr::Nullable(inner) | TypeExpr::List(inner) => {
            names_this(inner, reference)
        }
        TypeExpr::Named(name) => *name == reference,
        _ => false,
    }
}

/// The ordered from-field qualifiers must exactly tile the leading
/// identity fields of the target's composition: qualifier `i` names
/// the field the earlier contributions reach.
fn sibling_tiling(
    cx: &mut Cx<'_>,
    bindings: &BindingCatalog,
    site: Site,
    construct: &str,
    target: Sym,
    from_fields: &[(Sym, Sym)],
) {
    let compositions: Vec<Vec<Sym>> = identity_compositions(bindings, target);
    let target_name = cx.names.resolve(target).to_owned();
    if compositions.is_empty() {
        let reason = format!(
            "names target {target_name}, which composes no identity a sibling qualifier could fill"
        );
        cx.malformed(site, construct, &reason);
        return;
    }
    let arities: Vec<Option<usize>> = from_fields
        .iter()
        .map(|&(_, field)| sibling_arity(cx, bindings, field))
        .collect();
    let fits = |composition: &[Sym]| -> bool {
        let mut at = 0usize;
        for (position, &(qualifier, _)) in from_fields.iter().enumerate() {
            match arities[position] {
                None => return composition.contains(&qualifier),
                Some(arity) => {
                    if at + arity > composition.len() || composition[at] != qualifier {
                        return false;
                    }
                    at += arity;
                }
            }
        }
        true
    };
    if compositions.iter().any(|composition| fits(composition)) {
        return;
    }
    let first = cx.names.resolve(from_fields[0].0).to_owned();
    let reason = if compositions
        .iter()
        .all(|composition| !composition.contains(&from_fields[0].0))
    {
        format!("the qualifier {first} names no identity field of target {target_name}")
    } else {
        let declared: Vec<String> = compositions
            .first()
            .map(|composition| {
                composition
                    .iter()
                    .map(|field| cx.names.resolve(*field).to_owned())
                    .collect()
            })
            .unwrap_or_default();
        format!(
            "the qualifier {first} does not name the next leading identity field of target {target_name} (composed of {})",
            declared.join(", ")
        )
    };
    cx.malformed(site, construct, &reason);
}

/// The identity compositions of the declaration nodes of one type, in
/// binding order.
fn identity_compositions(bindings: &BindingCatalog, target: Sym) -> Vec<Vec<Sym>> {
    bindings
        .iter()
        .filter_map(|(_, node)| {
            let identity = node.identity.as_ref()?;
            (!identity.fields.is_empty() && node.ty == Some(target))
                .then(|| identity.fields.clone())
        })
        .collect()
}

/// How many identity segments the reference a from-field names
/// contributes: its reference target's composition length, when a node
/// type declaring the field and a declaration of that target pin one.
fn sibling_arity(cx: &Cx<'_>, bindings: &BindingCatalog, field: Sym) -> Option<usize> {
    let target = bindings.iter().find_map(|(_, node)| {
        let ty = node.ty?;
        let field = object_field(cx, ty, field)?;
        let TypeExpr::Named(name) = through_wrappers(field) else {
            return None;
        };
        cx.references
            .iter()
            .find(|reference| reference.name == *name)
            .map(|reference| reference.target)
    })?;
    identity_compositions(bindings, target)
        .first()
        .map(Vec::len)
}

/// A type expression through any optional, nullable, or list wrapper.
fn through_wrappers(ty: &TypeExpr) -> &TypeExpr {
    match ty {
        TypeExpr::Optional(inner) | TypeExpr::Nullable(inner) | TypeExpr::List(inner) => {
            through_wrappers(inner)
        }
        ty => ty,
    }
}

/// Every derived field source, once every declaration is read: an
/// ordinal source derives a string, so its field must admit only
/// strings, and its key must name a string- or reference-typed field
/// of the same node; a parent source must name a field every parent of
/// the node binds from its header. A field names at most one derived
/// source.
pub(crate) fn derived_sources(cx: &mut Cx<'_>, bindings: &BindingCatalog, symbols: &SymbolCatalog) {
    let by_name: Vec<(Sym, &NodeDecl)> =
        bindings.iter().map(|(_, decl)| (decl.name, decl)).collect();
    for (_, decl) in bindings.iter() {
        let node = cx.names.resolve(decl.name).to_owned();
        let fields: Vec<&FieldBinding> = decl
            .fields
            .iter()
            .chain(decl.cases.iter().flat_map(|case| case.fields.iter()))
            .collect();
        // One ordinal counter serves one field of a node: a second
        // ordinal-derived field would number against the first's count.
        let mut ordinal_field: Option<Sym> = None;
        for field in &fields {
            let derived: Vec<&Source> = field
                .sources
                .iter()
                .filter(|s| matches!(s, Source::Ordinal { .. } | Source::Parent { .. }))
                .collect();
            if derived.is_empty() {
                continue;
            }
            if matches!(derived[0], Source::Ordinal { .. }) {
                if let Some(first) = ordinal_field.replace(field.name) {
                    let reason = format!(
                        "names {} and {} as ordinal-derived; one ordinal serves one field",
                        cx.names.resolve(first),
                        cx.names.resolve(field.name)
                    );
                    cx.diags
                        .error(INVALID_BINDING, field.site, &[&node, &reason]);
                    continue;
                }
            }
            if derived.len() > 1 {
                let reason = format!(
                    "{} names {} derived sources; one field derives from one",
                    cx.names.resolve(field.name),
                    derived.len()
                );
                cx.diags
                    .error(INVALID_BINDING, field.site, &[&node, &reason]);
                continue;
            }
            match derived[0] {
                Source::Ordinal { key } => {
                    let ty = field.ty.clone().or_else(|| {
                        decl.ty
                            .and_then(|ty| object_field(cx, ty, field.name).cloned())
                    });
                    if ty
                        .as_ref()
                        .is_none_or(|ty| !super::link::admits_only_strings(cx, symbols, ty, 0))
                    {
                        let reason = format!(
                            "{} derives an ordinal but does not admit only strings",
                            cx.names.resolve(field.name)
                        );
                        cx.diags
                            .error(INVALID_BINDING, field.site, &[&node, &reason]);
                    }
                    if let Some(key) = key {
                        let key_field = fields.iter().find(|f| f.name == *key);
                        let key_ty = key_field
                            .and_then(|f| f.ty.clone())
                            .or_else(|| decl.ty.and_then(|ty| object_field(cx, ty, *key).cloned()));
                        let declared = key_field.is_some() || key_ty.is_some();
                        let spelled = format!("{} of node {}", cx.names.resolve(*key), node);
                        if !declared {
                            super::link::unresolved(cx, field.site, "field", &spelled);
                        } else if key_ty.as_ref().is_none_or(|ty| {
                            !super::link::admits_only_strings(cx, symbols, ty, 0)
                                && !names_reference(symbols, ty)
                        }) {
                            let reason = format!(
                                "{} derives through key {}, which does not admit only strings",
                                cx.names.resolve(field.name),
                                cx.names.resolve(*key)
                            );
                            cx.diags
                                .error(INVALID_BINDING, field.site, &[&node, &reason]);
                        }
                    }
                }
                Source::Parent {
                    field: parent_field,
                } => {
                    for parent in decl.placement.parents() {
                        let Some(parent_decl) = by_name
                            .iter()
                            .find(|(name, _)| *name == *parent)
                            .map(|(_, decl)| *decl)
                        else {
                            continue;
                        };
                        let Some(binding) =
                            parent_decl.fields.iter().find(|f| f.name == *parent_field)
                        else {
                            let spelled = format!(
                                "{} of node {}",
                                cx.names.resolve(*parent_field),
                                cx.names.resolve(*parent)
                            );
                            super::link::unresolved(cx, field.site, "field", &spelled);
                            continue;
                        };
                        let header = binding
                            .sources
                            .iter()
                            .any(|s| matches!(s, Source::Argument(_) | Source::Property(_)));
                        if !header {
                            let reason = format!(
                                "{} derives from {}, which node {} does not bind from its header",
                                cx.names.resolve(field.name),
                                cx.names.resolve(*parent_field),
                                cx.names.resolve(*parent)
                            );
                            cx.diags
                                .error(INVALID_BINDING, field.site, &[&node, &reason]);
                        }
                    }
                }
                _ => unreachable!("the filter above admits only derived sources"),
            }
        }
    }
}

/// The outermost identity field of the first declaration binding
/// `target` with an identity block, and how many fields that identity
/// composes.
fn outermost_identity(bindings: &BindingCatalog, target: Sym) -> Option<(Sym, usize)> {
    let (_, node) = bindings.iter().find(|(_, node)| {
        node.ty == Some(target) && node.identity.as_ref().is_some_and(|i| !i.fields.is_empty())
    })?;
    let fields = &node.identity.as_ref()?.fields;
    Some((*fields.first()?, fields.len()))
}

/// The type the arm's member is statically checked against: the
/// reference type the outermost identity field names — its own declared
/// type, or its declared qualifier. Any other type names its
/// declaration only in the data.
fn system_member_type(
    cx: &Cx<'_>,
    target: Sym,
    system_field: Sym,
    qualifier: &TypeExpr,
) -> Option<Sym> {
    // Only a name some declared reference type carries counts — a
    // built-in spelled as a name is not one — and the target's field
    // names one before the qualifier the outermost segment spells as.
    let declared = |name: &Sym| {
        cx.references
            .iter()
            .find(|reference| reference.name == *name)
            .map(|reference| reference.target)
    };
    let field = object_field(cx, target, system_field).and_then(|ty| match ty {
        TypeExpr::Named(name) => declared(name),
        _ => None,
    });
    field.or(match qualifier {
        TypeExpr::Named(name) => declared(name),
        _ => None,
    })
}

/// Why the arm's member or one of its values is invalid against the
/// statically known holder type, when it is.
fn member_reason(cx: &Cx<'_>, holder: Sym, arm: &OpenWorldDecl) -> Option<String> {
    let member = cx.names.resolve(arm.system_member);
    let Some(field) = object_field(cx, holder, arm.system_member) else {
        return Some(format!(
            "system-member {member} is not a field of {}",
            cx.names.resolve(holder)
        ));
    };
    let TypeExpr::Named(ty) = field else {
        return None;
    };
    let decl = cx.types.get(cx.types.lookup(*ty)?)?;
    let TypeKind::Enum(enumeration) = &decl.kind else {
        return None;
    };
    let members: Vec<&str> = enumeration
        .members
        .iter()
        .map(|member| member.name.as_str())
        .collect();
    arm.values
        .iter()
        .find(|value| !members.contains(&value.as_str()))
        .map(|value| format!("value {value} is not a member of {}", cx.names.resolve(*ty)))
}

/// The declared type of one field of an object type, when the type and
/// field both exist.
fn object_field<'a, 'd>(cx: &'a Cx<'d>, ty: Sym, field: Sym) -> Option<&'a TypeExpr> {
    let decl = cx.types.get(cx.types.lookup(ty)?)?;
    let TypeKind::Object(object) = &decl.kind else {
        return None;
    };
    Some(&object.fields.iter().find(|def| def.name == field)?.ty)
}

/// The declared contribution-resolution policy. The resolver must be
/// installed; resolution itself belongs to the registered resolver.
fn resolution(cx: &mut Cx<'_>, site: Site, input: &ResolutionInput) {
    let label = format!("resolution {}", input.resolver);
    if !cx.kebab(site, "resolution", &input.resolver, "resolver name") {
        return;
    }
    if cx.resolution.is_some() {
        cx.malformed(site, "resolution", "declared twice in one schema");
        return;
    }
    if !cx.extensions.has_resolver(&input.resolver) {
        cx.diags
            .error(NOT_INSTALLED, site, &["resolver", &input.resolver]);
        return;
    }
    let selection = match ResolutionSelection::from_name(&input.selection) {
        Some(selection) => selection,
        None => {
            cx.not_member(
                site,
                "resolution.selection",
                "ResolutionSelection",
                &input.selection,
            );
            return;
        }
    };
    let duplicates = match DuplicateTreatment::from_name(&input.duplicates) {
        Some(duplicates) => duplicates,
        None => {
            cx.not_member(
                site,
                "resolution.duplicates",
                "DuplicateTreatment",
                &input.duplicates,
            );
            return;
        }
    };
    let missing = match MissingRequirement::from_name(&input.missing) {
        Some(missing) => missing,
        None => {
            cx.not_member(
                site,
                "resolution.missing",
                "MissingRequirement",
                &input.missing,
            );
            return;
        }
    };
    let mut layers = Vec::new();
    for layer in &input.layers {
        if layer.is_empty() {
            cx.malformed(site, &label, "names an empty layer");
            return;
        }
        if layers.contains(layer) {
            cx.malformed(site, &label, &format!("names layer {layer} twice"));
            return;
        }
        layers.push(layer.clone());
    }
    cx.resolution = Some(ResolutionPolicyDecl {
        resolver: cx.names.intern(&input.resolver),
        layers,
        selection,
        duplicates,
        missing,
        site,
    });
}

/// A secret-provider descriptor: identifier, optional TTL, and a command
/// as a list of strings that preserves argument boundaries. It is
/// descriptor data only — nothing ever executes it.
fn provider(cx: &mut Cx<'_>, site: Site, input: &ProviderInput) {
    let label = format!("provider {}", input.id);
    if input.id.is_empty() {
        cx.mistyped(
            site,
            "the id of provider",
            "SecretId",
            &found(&Value::String(String::new())),
        );
        return;
    }
    if cx.providers.iter().any(|p| p.id == input.id) {
        duplicate(&mut cx.diags, cx.kind, (site, site), "provider", &input.id);
        return;
    }
    if input.command.is_empty() {
        cx.malformed(site, &label, "declares no command");
        return;
    }
    if input.command.iter().any(String::is_empty) {
        cx.malformed(site, &label, "declares an empty command argument");
        return;
    }
    cx.providers.push(ProviderDecl {
        id: input.id.clone(),
        ttl: input.ttl,
        command: input.command.clone(),
        site,
    });
}

/// The declared source-context block. The mode is required — there is no
/// default, so an undeclared mode is a missing required property, never
/// a silent fallback — and every source names a registered
/// source-metadata provider.
fn source_context(cx: &mut Cx<'_>, site: Site, input: &SourceContextInput) {
    if cx.source_context.is_some() {
        cx.malformed(site, "source-context", "declared twice in one schema");
        return;
    }
    let Some(mode) = SourceContextMode::from_name(&input.mode) else {
        // The mode is required with no default: absent is the binding's
        // missing-required rejection; present but unknown is an unknown
        // member.
        if input.mode.is_empty() {
            cx.missing(site, "source-context", "mode");
        } else {
            cx.not_member(
                site,
                "source-context.mode",
                "SourceContextMode",
                &input.mode,
            );
        }
        return;
    };
    if input.fields.is_empty() {
        cx.malformed(site, "source-context", "declares no field");
        return;
    }
    let mut fields = Vec::new();
    for field in &input.fields {
        if !field_name(&field.name) {
            let spelled = found(&Value::String(field.name.clone()));
            cx.mistyped(
                site,
                "the key of source-context field",
                "FieldName",
                &spelled,
            );
            continue;
        }
        let Some(ty) = cx.type_expr(site, &field.ty) else {
            continue;
        };
        if field.sources.is_empty() {
            cx.malformed(
                site,
                &format!("source-context field {}", field.name),
                "derives from no source",
            );
            continue;
        }
        let mut sources = Vec::new();
        let mut broken = false;
        for source in &field.sources {
            if !cx.kebab(site, "source-context", source, "source name") {
                broken = true;
                continue;
            }
            if !cx.extensions.has_source_provider(source) {
                cx.diags.error(NOT_INSTALLED, site, &["source", source]);
                broken = true;
                continue;
            }
            if sources.contains(source) {
                cx.malformed(
                    site,
                    &format!("source-context field {}", field.name),
                    &format!("derives from {source} twice"),
                );
                broken = true;
                continue;
            }
            sources.push(source.clone());
        }
        if broken {
            continue;
        }
        let name = cx.names.intern(&field.name);
        if fields
            .iter()
            .any(|declared: &SourceFieldDecl| declared.name == name)
        {
            duplicate_key(
                &mut cx.diags,
                (site, site),
                &field.name,
                "source-context.fields",
            );
            continue;
        }
        fields.push(SourceFieldDecl {
            name,
            ty,
            sources,
            site,
        });
    }
    if fields.is_empty() {
        return;
    }
    cx.source_context = Some(SourceContextDecl { mode, fields, site });
}
