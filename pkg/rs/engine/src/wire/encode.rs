//! Writing items as `kdlith-wire/1`: values by the shape their declared
//! type gives them (objects by field index, enum members and union
//! variants by index), generically where the type gives nothing, and
//! every item kind with its length so a reader can skip it.

use std::collections::HashMap;

use kdlith_diagnostic::ByteSpan;
use kdlith_model::{
    Asset, BoundContribution, Derivation, Entry, ExpansionRequest, Field, HeldNode, Identity,
    ImportRequest, Item, Location, NodeId, Origin, PendingBinding, RawSubtree, Reference, Repeated,
    ResolvedContribution, ScopeCompletion, SourceDocument, SourceId, Span, Trace, ValidationState,
    Value, Within,
};

use super::format::{close, kind, open, put_opt_str, put_scalar, put_str, put_u, tag};
use crate::decode::{Class, class};
use crate::link::{Link, LinkOutcome};
use crate::syntax::{parse_i64, parse_u64};
use kdlith_typed::wire::schema::{EntryKind, Layout, Scalar, Shape, VariantEntry, WireSchema};

/// What a writer adds beyond the values: each value's site, the sites
/// of the values within it, each
/// field's origins, and each document's text. All are off unless asked
/// for.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct WireOptions {
    pub sites: bool,
    pub origins: bool,
    pub texts: bool,
    pub value_sites: bool,
}

impl WireOptions {
    pub fn new() -> Self {
        Self::default()
    }

    /// Wrap every field value, and every element of a collection
    /// gathered from several places, in the site it was written at.
    #[must_use]
    pub fn with_sites(mut self) -> Self {
        self.sites = true;
        self
    }

    /// Wrap every value a node within an item supplies in its site too,
    /// which the reading must keep
    /// ([`crate::ReadOptions::with_value_sites`]); it asks for
    /// [`WireOptions::with_sites`] as well.
    #[must_use]
    pub fn with_value_sites(mut self) -> Self {
        self.sites = true;
        self.value_sites = true;
        self
    }

    /// Carry each record and declaration field's origin and trace.
    #[must_use]
    pub fn with_origins(mut self) -> Self {
        self.origins = true;
        self
    }

    /// End each document item with the document's text, which the
    /// reading must carry ([`crate::ReadOptions::with_document_texts`]);
    /// a document item without one ends with an empty text.
    #[must_use]
    pub fn with_texts(mut self) -> Self {
        self.texts = true;
        self
    }
}

/// Writes values and items under one schema's index tables.
pub(crate) struct Encoder<'s> {
    pub(crate) schema: &'s WireSchema,
    pub(crate) options: WireOptions,
}

impl<'s> Encoder<'s> {
    pub(crate) fn new(schema: &'s WireSchema, options: WireOptions) -> Self {
        Self { schema, options }
    }

    /// The field block of a record or declaration: the layout's fields
    /// by index, absent ones marked, then any field the layout does not
    /// declare by name, then (when asked) each written field's origins.
    pub(crate) fn fields(
        &self,
        buf: &mut Vec<u8>,
        layout: Option<&Layout>,
        fields: &[Field],
        within: Option<&Within>,
    ) {
        let nodes = match within {
            Some(within) if self.options.value_sites => Nodes::new(&within.nodes),
            _ => Nodes::default(),
        };
        let names = layout.map_or(&[][..], Layout::names);
        put_u(buf, names.len() as u64);
        let mut taken = Taken::new(fields.len());
        // Fields usually arrive in declaration order: each search starts
        // where the last one matched.
        let mut hint = 0;
        let mut written: Vec<usize> = Vec::new();
        let mut order = Order::new();
        for (at, name) in names.iter().enumerate() {
            let found = find(fields, hint, |field| *field.name == **name, &taken);
            match found {
                Some(index) => {
                    taken.set(index);
                    order.declared(index);
                    hint = index + 1;
                    let field = &fields[index];
                    let shape = layout.map_or(&Shape::Unknown, |l| &l.shapes[at]);
                    self.field_value(buf, shape, field, &nodes);
                    if self.options.origins {
                        written.push(index);
                    }
                }
                None => {
                    buf.push(tag::ABSENT);
                    buf.push(0);
                }
            }
        }
        let extras = fields.len() - taken.count();
        put_u(buf, extras as u64);
        if extras > 0 {
            for (index, field) in fields.iter().enumerate() {
                if !taken.get(index) {
                    order.extra(index);
                    put_str(buf, &field.name);
                    self.field_value(buf, &Shape::Unknown, field, &nodes);
                    if self.options.origins {
                        written.push(index);
                    }
                }
            }
        }
        order.write(buf, names, fields, |field| &field.name);
        if self.options.origins {
            for index in written {
                let field = &fields[index];
                put_u(buf, u64::from(field.origin.0));
                buf.push(u8::from(field.redacted));
                trace(buf, &field.trace);
            }
        }
    }

    /// One field's value, wrapped in its site when sites were asked for:
    /// the site of its trace's root, and for a collection gathered from
    /// several supplies, each element's own.
    fn field_value(&self, buf: &mut Vec<u8>, shape: &Shape, field: &Field, nodes: &Nodes<'_>) {
        if !self.options.sites {
            return self.value(buf, shape, &field.value);
        }
        self.traced(buf, shape, &field.value, &field.trace, nodes);
    }

    /// A value wrapped in the site `trace` gives it; the values within it
    /// take theirs from the node, of `nodes`, that supplied it.
    fn traced(
        &self,
        buf: &mut Vec<u8>,
        shape: &Shape,
        value: &Value,
        trace: &Trace,
        nodes: &Nodes<'_>,
    ) {
        let Some(root) = trace.origins().first() else {
            return self.value(buf, shape, value);
        };
        let Some(location) = root.location() else {
            return self.value(buf, shape, value);
        };
        let mark = open(buf, tag::SITE);
        site(buf, location);
        let elements = match root {
            Origin::Derived {
                operation: Derivation::Merge,
                inputs,
                ..
            } => element_sites(trace.origins(), inputs, value),
            // One supply is a collection's only element.
            Origin::Literal { location } if self.options.value_sites => match value {
                Value::List(items) if items.len() == 1 => Some(vec![(root, location)]),
                Value::Map(entries)
                    if entries.len() == 1 && matches!(self.resolve(shape), Shaped::Map(..)) =>
                {
                    Some(vec![(root, location)])
                }
                _ => None,
            },
            _ => None,
        };
        match elements {
            Some(sites) => self.collection(buf, shape, value, &sites, nodes),
            None => self.placed(buf, shape, value, nodes.at(root)),
        }
        close(buf, mark);
    }

    /// A gathered list or map whose elements carry the sites `sites`
    /// lists, one per element.
    fn collection(
        &self,
        buf: &mut Vec<u8>,
        shape: &Shape,
        value: &Value,
        sites: &[(&Origin, &Location)],
        nodes: &Nodes<'_>,
    ) {
        let shape = self.resolve(shape);
        match (shape, value) {
            (Shaped::List(inner), Value::List(items)) => {
                let mark = open(buf, tag::LIST);
                put_u(buf, items.len() as u64);
                for (item, (origin, location)) in items.iter().zip(sites) {
                    let at = open(buf, tag::SITE);
                    site(buf, location);
                    self.placed(buf, inner, item, nodes.at(origin));
                    close(buf, at);
                }
                close(buf, mark);
            }
            (Shaped::Map(key, inner), Value::Map(entries)) => {
                let mark = open(buf, tag::MAP);
                put_u(buf, entries.len() as u64);
                for (entry, (origin, location)) in entries.iter().zip(sites) {
                    self.key(buf, key, entry);
                    let at = open(buf, tag::SITE);
                    site(buf, location);
                    self.placed(buf, inner, &entry.value, nodes.at(origin));
                    close(buf, at);
                }
                close(buf, mark);
            }
            (Shaped::Generic, Value::List(_) | Value::Map(_)) => self.collection(
                buf,
                &Shape::List(Box::new(Shape::Unknown)),
                value,
                sites,
                nodes,
            ),
            _ => self.value(buf, &Shape::Unknown, value),
        }
    }

    /// A value `node` supplied, each of its fields in its own site; any
    /// other value as it is written without them.
    fn placed(
        &self,
        buf: &mut Vec<u8>,
        shape: &Shape,
        value: &Value,
        node: Option<(&HeldNode, &Nodes<'_>)>,
    ) {
        let Some((held, nodes)) = node else {
            return self.value(buf, shape, value);
        };
        match (self.resolve(shape), value) {
            (Shaped::Object(ty, layout), Value::Map(entries)) => {
                let mark = open(buf, tag::OBJECT);
                put_u(buf, u64::from(ty));
                self.object(buf, layout, entries, Some((held, nodes)));
                close(buf, mark);
            }
            (Shaped::Union(ty, variants), value) => match self.variant(variants, value) {
                Some((at, inner, form)) => {
                    let mark = open(buf, tag::VARIANT);
                    put_u(buf, u64::from(ty));
                    put_u(buf, at as u64);
                    buf.push(form);
                    self.placed(buf, &variants[at].shape, inner, node);
                    close(buf, mark);
                }
                None => self.generic(buf, value),
            },
            (Shaped::Nullable(inner), value) if !matches!(value, Value::Null) => {
                self.placed(buf, inner, value, node);
            }
            _ => self.value(buf, shape, value),
        }
    }

    /// The shape a value is written by, with declared names resolved.
    fn resolve<'a>(&'a self, shape: &'a Shape) -> Shaped<'a> {
        match shape {
            Shape::Named(ty) => match self.schema.kind(*ty) {
                Some(EntryKind::Enum(members)) => Shaped::Enum(*ty, members),
                Some(EntryKind::Object(layout)) => Shaped::Object(*ty, layout),
                Some(EntryKind::Union(variants)) => Shaped::Union(*ty, variants),
                Some(EntryKind::Map(key, value)) => Shaped::Map(key, value),
                Some(EntryKind::Codec(output)) => self.resolve(output),
                Some(EntryKind::Scalar(scalar)) => Shaped::Scalar(*scalar),
                _ => Shaped::Generic,
            },
            Shape::List(inner) => Shaped::List(inner),
            Shape::Map(key, value) => Shaped::Map(key, value),
            Shape::Optional(inner) => self.resolve(inner),
            Shape::Nullable(inner) => Shaped::Nullable(inner),
            Shape::Scalar(scalar) => Shaped::Scalar(*scalar),
            Shape::Unknown => Shaped::Generic,
        }
    }

    /// One value by its shape; a value the shape does not fit is written
    /// generically, so a writer never fails on what binding produced.
    pub(crate) fn value(&self, buf: &mut Vec<u8>, shape: &Shape, value: &Value) {
        match (self.resolve(shape), value) {
            (Shaped::Enum(ty, members), Value::String(text)) => {
                match members.iter().position(|m| **m == **text) {
                    Some(member) => {
                        let mark = open(buf, tag::ENUM);
                        put_u(buf, u64::from(ty));
                        put_u(buf, member as u64);
                        close(buf, mark);
                    }
                    None => put_scalar(buf, tag::STRING, text.as_bytes()),
                }
            }
            (Shaped::Object(ty, layout), Value::Map(entries)) => {
                let mark = open(buf, tag::OBJECT);
                put_u(buf, u64::from(ty));
                self.object(buf, layout, entries, None);
                close(buf, mark);
            }
            (Shaped::Union(ty, variants), value) => match self.variant(variants, value) {
                Some((at, inner, form)) => {
                    let mark = open(buf, tag::VARIANT);
                    put_u(buf, u64::from(ty));
                    put_u(buf, at as u64);
                    buf.push(form);
                    self.value(buf, &variants[at].shape, inner);
                    close(buf, mark);
                }
                None => self.generic(buf, value),
            },
            (Shaped::List(inner), Value::List(items)) => {
                let mark = open(buf, tag::LIST);
                put_u(buf, items.len() as u64);
                for item in items {
                    self.value(buf, inner, item);
                }
                close(buf, mark);
            }
            (Shaped::Map(key, inner), Value::Map(entries)) => {
                let mark = open(buf, tag::MAP);
                put_u(buf, entries.len() as u64);
                for entry in entries {
                    self.key(buf, key, entry);
                    self.value(buf, inner, &entry.value);
                }
                close(buf, mark);
            }
            (Shaped::Nullable(inner), value) => match value {
                Value::Null => put_scalar(buf, tag::NULL, &[]),
                value => self.value(buf, inner, value),
            },
            (_, value) => self.generic(buf, value),
        }
    }

    /// A map entry's key: its reference when it spells one, else its
    /// text by the key type.
    fn key(&self, buf: &mut Vec<u8>, shape: &Shape, entry: &Entry) {
        match &entry.reference {
            Some(reference) => {
                let mark = open(buf, tag::REFERENCE);
                reference_body(buf, reference);
                close(buf, mark);
            }
            None => match self.resolve(shape) {
                Shaped::Enum(ty, members) => match members.iter().position(|m| **m == *entry.key) {
                    Some(member) => {
                        let mark = open(buf, tag::ENUM);
                        put_u(buf, u64::from(ty));
                        put_u(buf, member as u64);
                        close(buf, mark);
                    }
                    None => put_scalar(buf, tag::STRING, entry.key.as_bytes()),
                },
                _ => put_scalar(buf, tag::STRING, entry.key.as_bytes()),
            },
        }
    }

    /// An object's fields by index, then the entries it does not declare.
    /// Under `node`, the node that supplied them, each in its site.
    fn object(
        &self,
        buf: &mut Vec<u8>,
        layout: &Layout,
        entries: &[Entry],
        node: Option<(&HeldNode, &Nodes<'_>)>,
    ) {
        let write = |buf: &mut Vec<u8>, shape: &Shape, entry: &Entry| {
            let traced = node.and_then(|(held, nodes)| Some((held.trace(&entry.key)?, nodes)));
            match traced {
                Some((trace, nodes)) => self.traced(buf, shape, &entry.value, trace, nodes),
                None => self.value(buf, shape, &entry.value),
            }
        };
        put_u(buf, layout.names.len() as u64);
        let mut taken = Taken::new(entries.len());
        let mut hint = 0;
        let mut order = Order::new();
        for (at, name) in layout.names.iter().enumerate() {
            match find(entries, hint, |entry| *entry.key == **name, &taken) {
                Some(index) => {
                    taken.set(index);
                    order.declared(index);
                    hint = index + 1;
                    write(buf, &layout.shapes[at], &entries[index]);
                }
                None => {
                    buf.push(tag::ABSENT);
                    buf.push(0);
                }
            }
        }
        let extras = entries.len() - taken.count();
        put_u(buf, extras as u64);
        if extras > 0 {
            for (index, entry) in entries.iter().enumerate() {
                if !taken.get(index) {
                    order.extra(index);
                    put_str(buf, &entry.key);
                    write(buf, &Shape::Unknown, entry);
                }
            }
        }
        order.write(buf, &layout.names, entries, |entry| &entry.key);
    }

    /// The variant a union value selects, as binding selected it: a
    /// node-form value by its discriminator; a scalar by the variant
    /// whose prefix its text starts with, else the first un-prefixed
    /// variant whose type accepts it. The form byte is `0` for a node
    /// form, `1` for a scalar.
    fn variant<'v>(
        &self,
        variants: &[VariantEntry],
        value: &'v Value,
    ) -> Option<(usize, &'v Value, u8)> {
        let text = match value {
            Value::Map(entries) if entries.len() == 1 => {
                let entry = &entries[0];
                let at = variants
                    .iter()
                    .position(|v| *v.discriminator == *entry.key)?;
                return Some((at, &entry.value, 0));
            }
            Value::String(text) => Some(text.as_str()),
            Value::Reference(reference) => Some(reference.written.as_str()),
            Value::Number(_) | Value::Bool(_) => None,
            _ => return None,
        };
        if let Some(text) = text
            && let Some(at) = variants
                .iter()
                .position(|v| v.prefix.as_deref().is_some_and(|p| text.starts_with(p)))
        {
            return Some((at, value, 1));
        }
        variants
            .iter()
            .position(|v| v.prefix.is_none() && self.accepts(&v.shape, value))
            .map(|at| (at, value, 1))
    }

    /// Whether a value decodes as the type `shape` names, as the
    /// generated type's own decoding would decide.
    fn accepts(&self, shape: &Shape, value: &Value) -> bool {
        match (self.resolve(shape), value) {
            (Shaped::Scalar(scalar), value) => scalar_accepts(scalar, value),
            (Shaped::Enum(_, members), Value::String(text)) => {
                members.iter().any(|m| **m == **text)
            }
            (Shaped::Object(..) | Shaped::Map(..), Value::Map(_)) => true,
            (Shaped::Union(_, variants), value) => self.variant(variants, value).is_some(),
            (Shaped::List(_), Value::List(_)) => true,
            (Shaped::Nullable(inner), value) => {
                matches!(value, Value::Null) || self.accepts(inner, value)
            }
            _ => false,
        }
    }

    /// A value written by its own kind alone.
    pub(crate) fn generic(&self, buf: &mut Vec<u8>, value: &Value) {
        match value {
            Value::Null => put_scalar(buf, tag::NULL, &[]),
            Value::Bool(flag) => put_scalar(buf, tag::BOOL, &[u8::from(*flag)]),
            Value::Number(spelled) => put_scalar(buf, tag::NUMBER, spelled.as_bytes()),
            Value::String(text) => put_scalar(buf, tag::STRING, text.as_bytes()),
            Value::List(items) => {
                let mark = open(buf, tag::LIST);
                put_u(buf, items.len() as u64);
                for item in items {
                    self.generic(buf, item);
                }
                close(buf, mark);
            }
            Value::Map(entries) => {
                let mark = open(buf, tag::MAP);
                put_u(buf, entries.len() as u64);
                for entry in entries {
                    self.key(buf, &Shape::Unknown, entry);
                    self.generic(buf, &entry.value);
                }
                close(buf, mark);
            }
            Value::Reference(reference) => {
                let mark = open(buf, tag::REFERENCE);
                reference_body(buf, reference);
                close(buf, mark);
            }
            Value::Asset(asset) => {
                let mark = open(buf, tag::ASSET);
                asset_body(buf, asset);
                close(buf, mark);
            }
            Value::Raw(raw) => {
                let mark = open(buf, tag::RAW);
                raw_body(buf, raw);
                close(buf, mark);
            }
            // A value kind this contract version does not know is
            // written as null rather than dropped silently.
            #[allow(unreachable_patterns)]
            _ => put_scalar(buf, tag::NULL, &[]),
        }
    }

    /// One item: its kind, its length, its payload.
    pub(crate) fn item(&self, buf: &mut Vec<u8>, item: &Item) {
        match item {
            Item::Document(document) => self.framed(buf, kind::DOCUMENT, |buf| {
                document_body(buf, document);
                if self.options.texts {
                    put_str(buf, document.text.as_deref().unwrap_or_default());
                }
            }),
            Item::Record(record) => self.framed(buf, kind::RECORD, |buf| {
                let at =
                    self.schema
                        .record_layout(record.decl, &record.node_name, &record.type_name);
                header(buf, (at.node, at.ty), record.node, record.origin.0);
                buf.push(validation(record.validation));
                place(buf, record.node.source, record.span, record.site.as_ref());
                opt_node(buf, record.parent);
                self.fields(buf, at.layout, &record.fields, record.within.as_deref());
            }),
            Item::Declaration(declaration) => self.framed(buf, kind::DECLARATION, |buf| {
                let at = self.schema.record_layout(
                    declaration.decl,
                    &declaration.node_name,
                    &declaration.type_name,
                );
                header(
                    buf,
                    (at.node, at.ty),
                    declaration.node,
                    declaration.origin.0,
                );
                buf.push(validation(declaration.validation));
                place(
                    buf,
                    declaration.node.source,
                    declaration.span,
                    declaration.site.as_ref(),
                );
                opt_node(buf, declaration.parent);
                identity(buf, &declaration.identity);
                let within = declaration.within.as_deref();
                self.fields(buf, at.layout, &declaration.fields, within);
            }),
            Item::Contribution(contribution) => self.framed(buf, kind::CONTRIBUTION, |buf| {
                self.contribution(buf, contribution);
            }),
            Item::Import(request) => self.framed(buf, kind::IMPORT, |buf| {
                import_body(buf, request);
            }),
            Item::PendingBinding(pending) => self.framed(buf, kind::PENDING_BINDING, |buf| {
                self.pending(buf, pending);
            }),
            Item::Expansion(request) => self.framed(buf, kind::EXPANSION, |buf| {
                expansion_body(buf, request);
            }),
            Item::Diagnostic(record) => self.framed(buf, kind::DIAGNOSTIC, |buf| {
                let json = serde_json::to_string(record).unwrap_or_default();
                put_str(buf, &json);
            }),
            Item::ScopeComplete(completion) => self.framed(buf, kind::SCOPE_COMPLETE, |buf| {
                scope_body(buf, completion);
            }),
            Item::Resolution(resolved) => self.framed(buf, kind::RESOLUTION, |buf| {
                self.resolution(buf, resolved);
            }),
            Item::Sources(set) => self.framed(buf, kind::SOURCES, |buf| {
                let json = serde_json::to_string(set).unwrap_or_default();
                put_str(buf, &json);
            }),
            // An item kind this contract version does not know is not
            // written; a reader would skip it anyway.
            #[allow(unreachable_patterns)]
            _ => {}
        }
    }

    /// One link the link stage made, as a `link` item.
    pub(crate) fn link(&self, buf: &mut Vec<u8>, reference_type: usize, link: &Link) {
        self.framed(buf, kind::LINK, |buf| {
            put_u(buf, reference_type as u64);
            reference_body(buf, &link.reference);
            put_opt_str(buf, link.node.as_deref());
            put_opt_str(buf, link.field.as_deref());
            buf.push(u8::from(link.key));
            put_opt_str(buf, link.attempt.as_deref());
            match &link.outcome {
                LinkOutcome::Resolved => buf.push(0),
                LinkOutcome::External => buf.push(1),
                LinkOutcome::Unresolved => buf.push(2),
                LinkOutcome::Ambiguous => buf.push(3),
                LinkOutcome::UnmetQualifier(unmet) => {
                    buf.push(4);
                    put_u(buf, unmet.len() as u64);
                    for qualifier in unmet {
                        put_str(buf, &qualifier.qualifier);
                        put_opt_str(buf, qualifier.spelled.as_deref());
                        put_opt_str(buf, qualifier.declared.as_deref());
                    }
                }
                #[allow(unreachable_patterns)]
                _ => buf.push(255),
            }
            put_u(buf, link.candidates.len() as u64);
            for candidate in &link.candidates {
                node_id(buf, candidate.node);
                identity(buf, &candidate.identity);
            }
            strings(buf, &link.gated);
            strings(buf, &link.mistyped);
        });
    }

    fn contribution(&self, buf: &mut Vec<u8>, contribution: &BoundContribution) {
        node_id(buf, contribution.node);
        reference_body(buf, &contribution.target);
        self.generic(buf, &contribution.value);
        put_opt_str(buf, contribution.layer.as_deref());
        put_opt_str(buf, contribution.scope.as_deref());
        put_u(buf, u64::from(contribution.origin.0));
        buf.push(validation(contribution.validation));
        place(
            buf,
            contribution.node.source,
            contribution.span,
            contribution.site.as_ref(),
        );
    }

    fn pending(&self, buf: &mut Vec<u8>, pending: &PendingBinding) {
        node_id(buf, pending.node);
        put_str(buf, &pending.field);
        reference_body(buf, &pending.against);
        self.generic(buf, &pending.raw);
        put_u(buf, u64::from(pending.origin.0));
        put_str(buf, &pending.node_name);
        put_str(buf, &pending.member);
        put_opt_str(buf, pending.choices.as_deref());
        put_str(buf, &pending.codec);
    }

    fn resolution(&self, buf: &mut Vec<u8>, resolved: &ResolvedContribution) {
        reference_body(buf, &resolved.target);
        self.generic(buf, &resolved.value);
        strings(buf, &resolved.layers);
        put_opt_str(buf, resolved.scope.as_deref());
    }

    /// An item's kind, then its payload behind its length.
    fn framed(&self, buf: &mut Vec<u8>, item: u64, body: impl FnOnce(&mut Vec<u8>)) {
        put_u(buf, item);
        buf.push(0);
        let mark = buf.len();
        body(buf);
        close(buf, mark);
    }
}

/// A shape with its declared names looked up.
enum Shaped<'a> {
    Generic,
    Scalar(Scalar),
    Enum(u32, &'a [Box<str>]),
    Object(u32, &'a Layout),
    Union(u32, &'a [VariantEntry]),
    List(&'a Shape),
    Map(&'a Shape, &'a Shape),
    Nullable(&'a Shape),
}

fn scalar_accepts(scalar: Scalar, value: &Value) -> bool {
    match (scalar, value) {
        (Scalar::Text, Value::String(_)) | (Scalar::Bool, Value::Bool(_)) => true,
        (Scalar::U64, Value::Number(spelled)) => parse_u64(spelled).is_some(),
        (Scalar::Integer, Value::Number(spelled)) => parse_i64(spelled).is_some(),
        (Scalar::Decimal, Value::Number(spelled)) => class(spelled) != Class::Special,
        (Scalar::Any, Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_)) => true,
        (Scalar::Reference, Value::Reference(_)) | (Scalar::Raw, Value::Raw(_)) => true,
        (Scalar::Asset, Value::Asset(asset)) => asset.spelling().is_none(),
        _ => false,
    }
}

/// The nodes within an item, found by where they were written.
#[derive(Default)]
struct Nodes<'i>(HashMap<Location, &'i HeldNode>);

impl<'i> Nodes<'i> {
    fn new(nodes: &'i [HeldNode]) -> Self {
        Self(nodes.iter().map(|node| (node.site, node)).collect())
    }

    /// The node written where `origin` says a value was: a derived value
    /// names the node that lacked it, not one that supplied it.
    fn at(&self, origin: &Origin) -> Option<(&'i HeldNode, &Self)> {
        match origin {
            Origin::Literal { location } => Some((self.0.get(location)?, self)),
            _ => None,
        }
    }
}

/// The sites of a gathered collection's elements: each input of the
/// merge that gathered it, when every input is a location and there is
/// one per element.
fn element_sites<'t>(
    records: &'t [Origin],
    inputs: &[kdlith_model::OriginId],
    value: &Value,
) -> Option<Vec<(&'t Origin, &'t Location)>> {
    let count = match value {
        Value::List(items) => items.len(),
        Value::Map(entries) => entries.len(),
        _ => return None,
    };
    if inputs.len() != count {
        return None;
    }
    inputs
        .iter()
        .map(|input| {
            let origin = records.get(input.0 as usize)?;
            Some((origin, origin.location()?))
        })
        .collect()
}

/// Which entries a search already took: a bit set, inline up to 128.
struct Taken {
    small: u128,
    large: Vec<bool>,
    count: usize,
}

impl Taken {
    fn new(len: usize) -> Self {
        Self {
            small: 0,
            large: if len > 128 {
                vec![false; len]
            } else {
                Vec::new()
            },
            count: 0,
        }
    }

    #[inline]
    fn get(&self, at: usize) -> bool {
        if self.large.is_empty() {
            self.small & (1 << at) != 0
        } else {
            self.large[at]
        }
    }

    #[inline]
    fn set(&mut self, at: usize) {
        if self.large.is_empty() {
            self.small |= 1 << at;
        } else {
            self.large[at] = true;
        }
        self.count += 1;
    }

    fn count(&self) -> usize {
        self.count
    }
}

/// Whether a field block's present fields were in the item in the
/// order the block writes them: its declared fields in declaration
/// order, then its extras. When they were not, the block's order
/// trailer lists each present field's slot (declared index, or the
/// declared count plus the extra's position) in the item's order, so a
/// decoder restores the item exactly; when they were, it is one `0`.
struct Order {
    last: Option<usize>,
    ordered: bool,
}

impl Order {
    fn new() -> Self {
        Self {
            last: None,
            ordered: true,
        }
    }

    #[inline]
    fn declared(&mut self, index: usize) {
        if self.last.is_some_and(|last| index < last) {
            self.ordered = false;
        }
        self.last = Some(index);
    }

    #[inline]
    fn extra(&mut self, index: usize) {
        self.declared(index);
    }

    /// The trailer; out of order, the declared fields are matched again
    /// exactly as the block matched them.
    fn write<T>(
        &self,
        buf: &mut Vec<u8>,
        names: &[Box<str>],
        items: &[T],
        key: impl Fn(&T) -> &str,
    ) {
        if self.ordered {
            buf.push(0);
            return;
        }
        let mut slots = vec![0u64; items.len()];
        let mut taken = Taken::new(items.len());
        let mut hint = 0;
        for (at, name) in names.iter().enumerate() {
            if let Some(index) = find(items, hint, |item| key(item) == &**name, &taken) {
                taken.set(index);
                hint = index + 1;
                slots[index] = at as u64;
            }
        }
        let mut extra = names.len() as u64;
        for (index, slot) in slots.iter_mut().enumerate() {
            if !taken.get(index) {
                *slot = extra;
                extra += 1;
            }
        }
        put_u(buf, items.len() as u64);
        for slot in slots {
            put_u(buf, slot);
        }
    }
}

/// The first untaken element matching `test`, searched from `hint`
/// around to the start.
#[inline]
fn find<T>(items: &[T], hint: usize, test: impl Fn(&T) -> bool, taken: &Taken) -> Option<usize> {
    let hint = hint.min(items.len());
    (hint..items.len())
        .chain(0..hint)
        .find(|at| !taken.get(*at) && test(&items[*at]))
}

fn validation(state: ValidationState) -> u8 {
    match state {
        ValidationState::Valid => 0,
        ValidationState::Provisional => 1,
        _ => 2,
    }
}

fn header(buf: &mut Vec<u8>, (node, ty): (u32, u32), id: NodeId, origin: u32) {
    put_u(buf, u64::from(node));
    put_u(buf, u64::from(ty));
    node_id(buf, id);
    put_u(buf, u64::from(origin));
}

pub(crate) fn node_id(buf: &mut Vec<u8>, id: NodeId) {
    put_u(buf, u64::from(id.source.0));
    put_u(buf, u64::from(id.index));
}

fn opt_node(buf: &mut Vec<u8>, id: Option<NodeId>) {
    match id {
        Some(id) => {
            buf.push(1);
            node_id(buf, id);
        }
        None => buf.push(0),
    }
}

/// Where an item's node is: its span as start offset and length, then
/// its site — `0` none, `1` a whole location, `2` the span's own source
/// and offsets, so only start line, start column, the end line's
/// distance from the start line, and end column follow.
fn place(buf: &mut Vec<u8>, source: SourceId, span: ByteSpan, site: Option<&Location>) {
    put_u(buf, u64::from(span.start));
    put_u(buf, u64::from(span.end.saturating_sub(span.start)));
    match site {
        None => buf.push(0),
        Some(at)
            if at.source == source
                && at.span.start.offset == span.start
                && at.span.end.offset == span.end
                && at.span.end.line >= at.span.start.line =>
        {
            buf.push(2);
            put_u(buf, u64::from(at.span.start.line));
            put_u(buf, u64::from(at.span.start.column));
            put_u(buf, u64::from(at.span.end.line - at.span.start.line));
            put_u(buf, u64::from(at.span.end.column));
        }
        Some(at) => {
            buf.push(1);
            location(buf, at);
        }
    }
}

/// A source span by both positions: offset, line, column each.
fn positions(buf: &mut Vec<u8>, span: &Span) {
    for position in [span.start, span.end] {
        put_u(buf, u64::from(position.offset));
        put_u(buf, u64::from(position.line));
        put_u(buf, u64::from(position.column));
    }
}

/// A location: its source, then its span's two positions.
pub(crate) fn location(buf: &mut Vec<u8>, location: &Location) {
    put_u(buf, u64::from(location.source.0));
    positions(buf, &location.span);
}

/// The location a site wrapper begins with.
fn site(buf: &mut Vec<u8>, at: &Location) {
    location(buf, at);
}

fn strings(buf: &mut Vec<u8>, items: &[String]) {
    put_u(buf, items.len() as u64);
    for item in items {
        put_str(buf, item);
    }
}

fn identity(buf: &mut Vec<u8>, identity: &Identity) {
    put_str(buf, &identity.domain);
    strings(buf, &identity.name.0);
}

pub(crate) fn reference_body(buf: &mut Vec<u8>, reference: &Reference) {
    put_str(buf, &reference.domain);
    strings(buf, &reference.name.0);
    put_str(buf, &reference.written);
    put_u(buf, reference.qualifiers.len() as u64);
    for (key, value) in &reference.qualifiers {
        put_str(buf, key);
        put_str(buf, value);
    }
    put_opt_str(buf, reference.context.as_deref());
    location(buf, &reference.site);
}

fn asset_body(buf: &mut Vec<u8>, asset: &Asset) {
    put_str(buf, &asset.location);
    put_str(buf, &asset.source);
    put_opt_str(buf, asset.digest.as_deref());
    match (asset.spelling(), asset.source_set()) {
        (Some(spelling), _) => {
            buf.push(1);
            put_str(buf, &spelling.ty);
            put_str(buf, &spelling.text);
            location(buf, &spelling.site);
        }
        // The set fingerprint is the writing process's own: a reader of
        // the bytes learns only that the reading resolved the asset.
        (None, Some(_)) => buf.push(2),
        (None, None) => buf.push(0),
    }
}

fn raw_body(buf: &mut Vec<u8>, raw: &RawSubtree) {
    put_str(buf, &raw.text);
    put_u(buf, u64::from(raw.source.0));
    positions(buf, &raw.span);
    put_opt_str(buf, raw.schema.as_deref());
    put_opt_str(buf, raw.profile.as_deref());
    match &raw.validated {
        Some(validated) => {
            buf.push(1);
            put_str(buf, &validated.schema);
            put_str(buf, &validated.version);
            put_str(buf, &validated.digest);
        }
        None => buf.push(0),
    }
    put_str(buf, raw.document());
}

fn document_body(buf: &mut Vec<u8>, document: &SourceDocument) {
    put_u(buf, u64::from(document.source.0));
    put_str(buf, &document.path);
    put_opt_str(buf, document.digest.as_deref());
    match &document.place {
        Some(place) => {
            buf.push(1);
            put_opt_str(buf, place.source.as_deref());
            put_str(buf, &place.dir);
        }
        None => buf.push(0),
    }
}

fn import_body(buf: &mut Vec<u8>, request: &ImportRequest) {
    node_id(buf, request.node);
    put_str(buf, &request.expression);
    strings(buf, &request.targets);
    put_opt_str(buf, request.namespace.as_deref());
    strings(buf, &request.project);
    buf.push(match request.repeated {
        Repeated::Reject => 0,
        Repeated::Coalesce => 1,
        _ => 2,
    });
    location(buf, &request.site);
    put_u(buf, u64::from(request.origin.0));
}

fn expansion_body(buf: &mut Vec<u8>, request: &ExpansionRequest) {
    node_id(buf, request.node);
    reference_body(buf, &request.target);
    put_opt_str(buf, request.member.as_deref());
    location(buf, &request.site);
    put_u(buf, u64::from(request.origin.0));
    put_opt_str(buf, request.owner.as_deref());
    put_u(buf, request.at as u64);
}

fn scope_body(buf: &mut Vec<u8>, completion: &ScopeCompletion) {
    put_u(buf, u64::from(completion.source.0));
    opt_node(buf, completion.scope);
}

/// A field's trace: its origin records, the value's own first.
fn trace(buf: &mut Vec<u8>, trace: &Trace) {
    let records = trace.origins();
    put_u(buf, records.len() as u64);
    for origin in records {
        match origin {
            Origin::Literal { location: at } => {
                buf.push(0);
                location(buf, at);
            }
            Origin::Derived {
                operation,
                location: at,
                inputs,
            } => {
                buf.push(1);
                buf.push(derivation(*operation));
                location(buf, at);
                put_u(buf, inputs.len() as u64);
                for input in inputs {
                    put_u(buf, u64::from(input.0));
                }
            }
            Origin::Provided { provider } => {
                buf.push(2);
                put_str(buf, provider);
            }
            Origin::Resolved {
                location: at,
                providers,
            } => {
                buf.push(3);
                location(buf, at);
                strings(buf, providers);
            }
            #[allow(unreachable_patterns)]
            _ => buf.push(255),
        }
    }
}

/// Each derivation's number, in the order the contract lists them.
pub(crate) const DERIVATIONS: [Derivation; 9] = [
    Derivation::Reference,
    Derivation::Override,
    Derivation::Merge,
    Derivation::Expansion,
    Derivation::Default,
    Derivation::Context,
    Derivation::Import,
    Derivation::Ordinal,
    Derivation::Parent,
];

fn derivation(operation: Derivation) -> u8 {
    DERIVATIONS
        .iter()
        .position(|held| *held == operation)
        .map_or(255, |at| at as u8)
}
