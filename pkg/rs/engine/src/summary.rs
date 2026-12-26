//! A canonical rendering of what a definition defines, every name spelled
//! out and assembly details (import requests, paths) left out: two
//! definitions are the same definition exactly when summaries are equal.

use std::fmt::Write as _;

use kdlith_diagnostic::Severity;

use crate::bindings::{
    Condition, ContextPolicy, Effect, EffectTarget, FieldBinding, GroupKind, NodeDecl, Placement,
    Role, SetFrom, Source,
};
use crate::definition::{Definition, MergeDuplicates, SlotDuplicates};
use crate::names::{Names, Sym};
use crate::types::{Constraint, TypeExpr, TypeKind};

impl Definition {
    /// The canonical summary; see the module documentation.
    pub fn summary(&self) -> String {
        let n = &self.names;
        let mut out = String::new();
        let version = self.version.as_deref().unwrap_or("-");
        let _ = writeln!(
            out,
            "{} {} version {version}",
            self.kind.root_name(),
            self.name
        );
        for (_, decl) in self.types.iter().filter(|(_, d)| d.site.is_some()) {
            let _ = writeln!(out, "type {} {}", n.resolve(decl.name), kind(n, &decl.kind));
        }
        for (_, node) in self.bindings.iter() {
            let _ = writeln!(out, "{}", node_line(n, node));
        }
        for slot in &self.slots {
            let namespace = slot.namespace.map_or("-", |ns| n.resolve(ns));
            let accumulate = slot
                .accumulate
                .map_or_else(|| "-".to_owned(), |op| op.name().to_owned());
            // A policy at its fail-closed default adds nothing, so every
            // digest of a definition declaring none is unchanged.
            let mut policy = String::new();
            if slot.merge_duplicates != MergeDuplicates::Reject {
                let _ = write!(policy, " merge-duplicates={}", slot.merge_duplicates.name());
            }
            if slot.duplicates != SlotDuplicates::Reject {
                let _ = write!(policy, " duplicates={}", slot.duplicates.name());
            }
            if !slot.layers.is_empty() {
                let _ = write!(policy, " layers={}", list(n, &slot.layers));
            }
            let _ = writeln!(
                out,
                "slot {} {} namespace={namespace} accumulate={accumulate}{policy}",
                n.resolve(slot.name),
                expr(n, &slot.ty)
            );
        }
        for profile in &self.profiles {
            let roots = profile
                .roots
                .as_ref()
                .map_or_else(|| "-".to_owned(), |roots| list(n, roots));
            // The extended surface is written only when declared, so a
            // profile without it keeps its summary line and digest.
            let mut extended = String::new();
            if let Some(parent) = profile.extends {
                let _ = write!(extended, " extends={}", n.resolve(parent));
            }
            if profile.default {
                extended.push_str(" default");
            }
            if let Some(locations) = &profile.locations {
                let _ = write!(
                    extended,
                    " locations={}",
                    crate::locations::describe(locations)
                );
            }
            if !profile.rules.is_empty() {
                let rules: Vec<String> = profile
                    .rules
                    .iter()
                    .map(|rule| format!("{} {:?}", rule.kind.name(), rule.text))
                    .collect();
                let _ = write!(extended, " match=[{}]", rules.join(","));
            }
            let _ = writeln!(
                out,
                "profile {} roots={roots}{extended}",
                n.resolve(profile.name)
            );
        }
        if let Some(layout) = &self.layout {
            let _ = writeln!(out, "layout {}", describe_layout(layout));
        }
        if let Some(locations) = &self.locations {
            let _ = writeln!(out, "locations {}", crate::locations::describe(locations));
        }
        for reference in &self.references {
            let codec = reference.codec.map_or("-", |c| n.resolve(c));
            let lookup = reference.lookup.map_or("-", |l| n.resolve(l));
            // A from-field qualifier renders its sibling source; a typed
            // one its type. Only a declaration naming one renders at all,
            // so a definition not using sibling qualification digests
            // byte-identically to before.
            let qualifiers: Vec<String> = reference
                .qualifiers
                .iter()
                .map(|qualifier| {
                    let source = match (&qualifier.ty, qualifier.from_field) {
                        (_, Some(field)) => format!("from={}", n.resolve(field)),
                        (Some(ty), None) => format!(":{}", expr(n, ty)),
                        (None, None) => "-".to_owned(),
                    };
                    format!(
                        "{}{source} required={}",
                        n.resolve(qualifier.name),
                        qualifier.required
                    )
                })
                .collect();
            // Written only when declared, as every later rule is.
            let acyclic = (reference.acyclic)
                .map(|severity| format!(" acyclic={severity:?}"))
                .unwrap_or_default();
            let _ = writeln!(
                out,
                "reference {} target={} codec={codec} lookup={lookup} qualification={} qualifiers [{}]{acyclic}",
                n.resolve(reference.name),
                n.resolve(reference.target),
                reference.qualification.name(),
                qualifiers.join(",")
            );
        }
        for annotation in &self.annotations {
            let _ = writeln!(
                out,
                "annotation {} {} required={}",
                n.resolve(annotation.name),
                expr(n, &annotation.ty),
                annotation.required
            );
        }
        if let Some(policy) = &self.resolution {
            let _ = writeln!(
                out,
                "resolution {} layers [{}] selection={} duplicates={} missing={}",
                n.resolve(policy.resolver),
                policy.layers.join(","),
                policy.selection.name(),
                policy.duplicates.name(),
                policy.missing.name()
            );
        }
        for provider in &self.providers {
            let ttl = provider
                .ttl
                .map_or_else(|| "-".to_owned(), |t| t.to_string());
            let _ = writeln!(
                out,
                "provider {} ttl={ttl} command [{}]",
                provider.id,
                provider.command.join(",")
            );
        }
        if let Some(source) = &self.source_context {
            let fields: Vec<String> = source
                .fields
                .iter()
                .map(|field| {
                    format!(
                        "{}:{} [{}]",
                        n.resolve(field.name),
                        expr(n, &field.ty),
                        field.sources.join(",")
                    )
                })
                .collect();
            let _ = writeln!(
                out,
                "source-context mode={} fields [{}]",
                source.mode.name(),
                fields.join("; ")
            );
        }
        if let Some(rule) = &self.document_rule {
            let first = rule
                .first
                .as_ref()
                .map_or_else(|| "-".to_owned(), |f| list(n, f));
            let _ = writeln!(
                out,
                "document first={first} following={}",
                list(n, &rule.following)
            );
        }
        // Only a schema with uses has these lines, so every digest of
        // one without is unchanged; a used schema's content never enters.
        for decl in &self.uses {
            let _ = writeln!(
                out,
                "use {} path={} version={}",
                n.resolve(decl.namespace),
                decl.path,
                decl.version
            );
        }
        out
    }

    /// A 64-bit FNV-1a digest of the summary, printed as 16 hex digits.
    pub fn digest(&self) -> String {
        let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
        for byte in self.summary().bytes() {
            hash ^= u64::from(byte);
            hash = hash.wrapping_mul(0x0100_0000_01b3);
        }
        format!("{hash:016x}")
    }
}

fn list(n: &Names, syms: &[Sym]) -> String {
    let spelled: Vec<&str> = syms.iter().map(|s| n.resolve(*s)).collect();
    format!("[{}]", spelled.join(","))
}

pub(crate) fn expr(n: &Names, ty: &TypeExpr) -> String {
    ty.render(n)
}

fn kind(n: &Names, kind: &TypeKind) -> String {
    match kind {
        TypeKind::Builtin(builtin) => format!("builtin {}", builtin.name()),
        TypeKind::RawKdl => "builtin raw-kdl".to_owned(),
        TypeKind::String(string) => {
            // The rule's first two members are spelled as they always
            // were; what a format gained later, and the layout, are
            // written only when declared, so a type without them keeps
            // its summary line and digest.
            let format = match &string.format {
                Some(rule) => format!(
                    "Some(FormatRule {{ format: {:?}, width: {:?} }})",
                    rule.format, rule.width
                ),
                None => "None".to_owned(),
            };
            let mut line = format!(
                "string format={format} pattern={:?} validator={:?} min-length={:?}",
                string.pattern, string.validator, string.min_length
            );
            if let Some(max) = string.max_length {
                let _ = write!(line, " max-length={max}");
            }
            if let Some(message) = &string.pattern_message {
                let _ = write!(line, " pattern-message={message:?}");
            }
            for (key, message) in [
                ("format-message", &string.format_message),
                ("min-length-message", &string.min_length_message),
                ("max-length-message", &string.max_length_message),
            ] {
                if let Some(message) = message {
                    let _ = write!(line, " {key}={message:?}");
                }
            }
            if let Some(rule) = &string.format {
                if let Some(precision) = rule.precision {
                    let _ = write!(line, " precision={}", precision.name());
                }
                if !rule.schemes.is_empty() {
                    let schemes: Vec<&str> = rule.schemes.iter().map(|s| s.name()).collect();
                    let _ = write!(line, " schemes=[{}]", schemes.join(","));
                }
                if let Some(spelling) = rule.spelling {
                    let _ = write!(line, " spelling={}", spelling.name());
                }
                if let Some(least) = &rule.least {
                    let _ = write!(line, " least={least:?}");
                }
            }
            if let Some(layout) = string.layout {
                let _ = write!(line, " layout={}", layout.name());
            }
            for reference in &string.references {
                let _ = write!(
                    line,
                    " references {} match={:?}",
                    n.resolve(reference.ty),
                    reference.pattern
                );
            }
            line
        }
        TypeKind::Enum(enumeration) => {
            let members: Vec<String> = enumeration
                .members
                .iter()
                .map(|m| format!("{}={:?}", m.name, m.description))
                .collect();
            format!("enum [{}]", members.join(","))
        }
        TypeKind::Object(object) => {
            let fields: Vec<String> = object
                .fields
                .iter()
                .map(|f| {
                    format!(
                        "{}:{} {:?} default={:?} fallback={:?} sensitivity={:?}",
                        n.resolve(f.name),
                        expr(n, &f.ty),
                        f.description,
                        f.documented_default,
                        f.fallback,
                        f.sensitivity.map(|s| s.name())
                    )
                })
                .collect();
            let constraints: Vec<String> = object
                .constraints
                .iter()
                .map(|c| constraint(n, c))
                .collect();
            format!(
                "object [{}] constraints [{}]",
                fields.join("; "),
                constraints.join("; ")
            )
        }
        TypeKind::Union(union) => {
            let variants: Vec<String> = union
                .variants
                .iter()
                .map(|v| match &v.prefix {
                    Some(prefix) => format!(
                        "{}:{} prefix={prefix:?}",
                        n.resolve(v.discriminator),
                        expr(n, &v.ty)
                    ),
                    None => format!("{}:{}", n.resolve(v.discriminator), expr(n, &v.ty)),
                })
                .collect();
            format!("union [{}]", variants.join(","))
        }
        TypeKind::Map(map) => format!("map {} {}", expr(n, &map.key), expr(n, &map.value)),
        TypeKind::Codec(codec) => {
            let captures: Vec<String> = codec
                .captures
                .iter()
                .map(|c| format!("{}:{}", c.name, expr(n, &c.ty)))
                .collect();
            format!(
                "codec output={} pattern={:?} captures [{}] namespace={:?}",
                expr(n, &codec.output),
                codec.pattern,
                captures.join(","),
                codec.namespace.map(|ns| n.resolve(ns))
            )
        }
        TypeKind::Asset(asset) => format!(
            "asset kind={} extensions=[{}] base={} patterns={} digest={}",
            asset.kind.name(),
            asset.extensions.join(","),
            asset.base.name(),
            asset.patterns,
            asset.digest
        ),
    }
}

/// The ends of a count, each its name and its number.
pub(crate) fn ends(min: Option<u64>, max: Option<u64>) -> String {
    let ends = [("min", min), ("max", max)];
    let ends = ends.iter();
    let ends: Vec<String> = ends
        .filter_map(|(name, end)| Some(format!("{name} {}", (*end)?)))
        .collect();
    ends.join(" ")
}

/// When a constraint applies, after a space; nothing where it always does.
/// A value the schema itself gives a field that is `withheld` is not told:
/// that the rule applies tells what the field holds.
pub(crate) fn when(n: &Names, held: &Constraint, withheld: impl Fn(Sym) -> bool) -> String {
    let any = held.conditions().iter();
    let any: Vec<String> = any
        .map(|(field, equals)| {
            if withheld(*field) {
                return format!("{} is a withheld value", n.resolve(*field));
            }
            let equals = match equals {
                kdlith_model::Value::String(text) => format!("{text:?}"),
                kdlith_model::Value::Number(number) => number.clone(),
                equals => crate::message::shown(equals).unwrap_or_default(),
            };
            format!("{} is {equals}", n.resolve(*field))
        })
        .collect();
    if any.is_empty() {
        return String::new();
    }
    format!(" when {}", any.join(" or "))
}

pub(crate) fn constraint(n: &Names, held: &Constraint) -> String {
    match held {
        Constraint::AllOrNone(fields) => format!("all-or-none{}", list(n, fields)),
        Constraint::Requires { field, required } => {
            format!("requires {} {}", n.resolve(*field), n.resolve(*required))
        }
        Constraint::Bound { field, range } => {
            format!("bound {} {}", n.resolve(*field), range.spelled(" "))
        }
        Constraint::TextLength {
            field,
            min,
            max,
            unit,
        } => {
            let range = ends(*min, *max);
            format!("text-length {} {range} {}", n.resolve(*field), unit.name())
        }
        Constraint::Matches { field, pattern } => {
            format!("matches {} {:?}", n.resolve(*field), pattern.as_str())
        }
        Constraint::Excludes { field, pattern } => {
            format!("excludes {} {:?}", n.resolve(*field), pattern.as_str())
        }
        Constraint::Distinct { field } => format!("distinct {}", n.resolve(*field)),
        Constraint::When {
            constraint: inner, ..
        } => {
            format!("{}{}", constraint(n, inner), when(n, held, |_| false))
        }
        Constraint::Length { field, min, max } => {
            let end = |key: &str, end: &Option<u64>| {
                end.map(|end| format!(" {key} {end}")).unwrap_or_default()
            };
            let (min, max) = (end("min", min), end("max", max));
            format!("length {}{min}{max}", n.resolve(*field))
        }
        Constraint::AtMostOne(fields) => format!("at-most-one{}", list(n, fields)),
        Constraint::ExactlyOneField(fields) => {
            format!("exactly-one-field{}", list(n, fields))
        }
        Constraint::AtLeastOneField(fields) => {
            format!("at-least-one-field{}", list(n, fields))
        }
        Constraint::Warning(inner) => format!("{} warning", constraint(n, inner)),
        Constraint::Told {
            constraint: inner,
            message,
        } => format!("{} message={message:?}", constraint(n, inner)),
    }
}

fn node_line(n: &Names, node: &NodeDecl) -> String {
    let role = node.role.map_or("-", Role::name);
    let ty = node.ty.map_or("-", |ty| n.resolve(ty));
    let placement = match &node.placement {
        Placement::Root => "root".to_owned(),
        Placement::Under(parents) => list(n, parents),
        Placement::RootAndUnder(parents) => format!("root+{}", list(n, parents)),
    };
    let fields: Vec<String> = node.fields.iter().map(|f| field(n, f)).collect();
    let children: Vec<String> = node
        .children
        .iter()
        .map(|c| {
            let mut rule = format!("{}:{:?}..{:?}", n.resolve(c.name), c.min, c.max);
            if c.judged.severity == Severity::Warning {
                rule.push_str(" severity=warning");
            }
            if let Some(message) = &c.judged.message {
                let _ = write!(rule, " message={message:?}");
            }
            // Branches are written only when declared, so every rule
            // carrying none keeps its summary line and digest.
            for branch in &c.branches {
                let _ = write!(
                    rule,
                    " when {} {:?}..{:?}",
                    condition(n, &branch.condition),
                    branch.min,
                    branch.max
                );
            }
            rule
        })
        .collect();
    let effects: Vec<String> = node
        .effects
        .iter()
        .map(|group| {
            let target = match group.target {
                EffectTarget::Following => "following",
                EffectTarget::Children => "children",
            };
            let steps: Vec<String> = group.effects.iter().map(|e| effect(n, e)).collect();
            format!("{target}[{}]", steps.join(","))
        })
        .collect();
    let groups: Vec<String> = node
        .groups
        .iter()
        .map(|group| {
            // An exactly-one group that errs is written as its members
            // alone, as before the others existed.
            let mut line = match group.kind {
                GroupKind::ExactlyOne => list(n, &group.members),
                kind => format!("{}{}", kind.name(), list(n, &group.members)),
            };
            if group.severity == Severity::Warning {
                line.push_str(" warning");
            }
            if let Some(message) = &group.message {
                let _ = write!(line, " message={message:?}");
            }
            line
        })
        .collect();
    let value = node.value.as_ref().map_or_else(
        || "-".to_owned(),
        |value| {
            // A named choice set is written only when the binding names
            // one, so every digest of a definition using the default
            // stays unchanged.
            let choices = value.choices.map_or_else(String::new, |choices| {
                format!(" choices {}", n.resolve(choices))
            });
            format!(
                "against {} {}{choices} codec {}",
                n.resolve(value.target),
                n.resolve(value.member),
                value.codec.name()
            )
        },
    );
    let cases: Vec<String> = node
        .cases
        .iter()
        .map(|case| {
            format!(
                "{}={:?} {}",
                n.resolve(case.property),
                case.equals,
                expr(n, &case.ty)
            )
        })
        .collect();
    let otherwise = node
        .otherwise
        .as_ref()
        .map_or_else(|| "-".to_owned(), |ty| expr(n, ty));
    let profile = node.profile.map_or("-", |p| n.resolve(p));
    let descendants: Vec<String> = node
        .descendants
        .iter()
        .map(|rule| format!("{}:{:?}..{:?}", n.resolve(rule.name), rule.min, rule.max))
        .collect();
    let sequence = node.sequence.as_ref().map_or_else(
        || "-".to_owned(),
        |sequence| {
            let steps: Vec<String> = sequence
                .steps
                .iter()
                .map(|step| {
                    let alternatives: Vec<&str> =
                        step.alternatives.iter().map(|a| n.resolve(*a)).collect();
                    let max = step.max.map_or("*".to_owned(), |max| max.to_string());
                    format!("{}..{max} {}", step.min, alternatives.join("|"))
                })
                .collect();
            steps.join(";")
        },
    );
    let identity = node.identity.as_ref().map_or_else(
        || "-".to_owned(),
        |identity| {
            let fields: Vec<&str> = identity.fields.iter().map(|f| n.resolve(*f)).collect();
            let mut line = format!(
                "{} qualified-name [{}]",
                n.resolve(identity.domain),
                fields.join(",")
            );
            // The scope and the rule are written only when declared, so
            // an identity without them keeps its line and digest.
            if identity.scope != crate::bindings::DomainScope::Reading {
                let _ = write!(line, " scope={}", identity.scope.name());
            }
            if let Some(rule) = identity.referenced {
                let _ = write!(line, " referenced={:?}", rule.severity);
                if let Some(field) = rule.unless {
                    let _ = write!(line, " unless={}", n.resolve(field));
                }
            }
            line
        },
    );
    // Metadata is written only when declared, so every node carrying
    // none keeps its summary line and digest.
    let mut metadata = String::new();
    if let Some(description) = &node.description {
        let _ = write!(metadata, " description={description:?}");
    }
    if !node.annotations.is_empty() {
        let facts: Vec<String> = node
            .annotations
            .iter()
            .map(|fact| format!("{}={:?}", n.resolve(fact.name), fact.value))
            .collect();
        let _ = write!(metadata, " annotations [{}]", facts.join(","));
    }
    if let Some(layout) = &node.layout {
        let _ = write!(metadata, " layout {}", describe_layout(layout));
    }
    format!(
        "node {} role={role} type={ty} under={placement} profile={profile} fields [{}] children [{}] effects [{}] groups [{}] descendants [{}] sequence {sequence} value {value} cases [{}] otherwise {otherwise} identity {identity}{metadata}",
        n.resolve(node.name),
        fields.join("; "),
        children.join(","),
        effects.join(","),
        groups.join(","),
        descendants.join(","),
        cases.join(";")
    )
}

fn condition(n: &Names, held: &Condition) -> String {
    let members = |members: &[Condition]| {
        let members: Vec<String> = members.iter().map(|m| condition(n, m)).collect();
        members.join(",")
    };
    match held {
        Condition::Equals { property, equals } => format!("{}={equals:?}", n.resolve(*property)),
        Condition::All(all) => format!("all({})", members(all)),
        Condition::Any(any) => format!("any({})", members(any)),
    }
}

fn field(n: &Names, field: &FieldBinding) -> String {
    let ty = field
        .ty
        .as_ref()
        .map_or_else(|| "-".to_owned(), |t| expr(n, t));
    let sources: Vec<String> = field.sources.iter().map(|s| source(n, s)).collect();
    format!(
        "{}:{ty} [{}] collision={:?} duplicate-keys={:?}",
        n.resolve(field.name),
        sources.join(","),
        field.collision,
        field.duplicate_keys
    )
}

fn source(n: &Names, source: &Source) -> String {
    let nested = |sources: &[Source]| {
        let inner: Vec<String> = sources.iter().map(|s| self::source(n, s)).collect();
        inner.join(",")
    };
    match source {
        Source::Argument(index) => format!("argument {index}"),
        Source::Args => "args".to_owned(),
        Source::Property(name) => format!("property {}", n.resolve(*name)),
        // A source without the compact spelling summarizes exactly as
        // before the spelling existed, so no such digest moves.
        Source::Child {
            name,
            sources,
            compact,
        } => {
            let compact = if *compact { " compact" } else { "" };
            format!("child {}{compact}{{{}}}", n.resolve(*name), nested(sources))
        }
        Source::Children {
            name,
            sources,
            compact,
        } => {
            let compact = if *compact { " compact" } else { "" };
            format!(
                "children {}{compact}{{{}}}",
                n.resolve(*name),
                nested(sources)
            )
        }
        Source::Entries { node, key, value } => format!(
            "entries {} key={key} value={}",
            n.resolve(*node),
            n.resolve(*value)
        ),
        Source::Expand { target, member } => {
            format!(
                "expand {} member={}",
                n.resolve(*target),
                n.resolve(*member)
            )
        }
        Source::Context { slot, policy } => {
            let policy = match policy {
                None => "-",
                Some(ContextPolicy::Fallback) => "fallback",
                Some(ContextPolicy::Fixed) => "fixed",
            };
            format!("context {} policy={policy}", n.resolve(*slot))
        }
        Source::Ordinal { key } => match key {
            None => "ordinal".to_owned(),
            Some(key) => format!("ordinal key={}", n.resolve(*key)),
        },
        Source::Parent { field } => format!("parent {}", n.resolve(*field)),
        Source::Raw { schema, profile } => format!(
            "raw schema={} profile={}",
            schema.map_or("-", |s| n.resolve(s)),
            profile.map_or("-", |p| n.resolve(p))
        ),
    }
}

fn effect(n: &Names, effect: &Effect) -> String {
    match effect {
        Effect::Set { slot, from, layer } => {
            let set = match from {
                SetFrom::Field(field) => {
                    format!("set {} field={}", n.resolve(*slot), n.resolve(*field))
                }
                SetFrom::Value(value) => format!("set {} value={value:?}", n.resolve(*slot)),
            };
            // An unlayered set summarizes exactly as before its policy
            // existed, so every digest without a layer is unchanged.
            match layer {
                Some(layer) => format!("{set} layer={}", n.resolve(*layer)),
                None => set,
            }
        }
        Effect::Remove { slot } => format!("remove {}", n.resolve(*slot)),
        Effect::RemoveArgs { field } => {
            format!("remove-from-args field={}", n.resolve(*field))
        }
        Effect::Clear { namespace } => format!("clear {}", n.resolve(*namespace)),
        Effect::Handler { name } => format!("handler {name}"),
    }
}

/// A layout rule as summaries spell it.
fn describe_layout(layout: &crate::bindings::LayoutDecl) -> String {
    format!(
        "width={:?} content-width={:?} order={}",
        layout.width,
        layout.content_width,
        layout.order.map_or("-", crate::bindings::LayoutOrder::name)
    )
}
