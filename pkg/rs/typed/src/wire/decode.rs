//! Reading `kdlith-wire/1` back: batches out of a byte stream, items out
//! of a batch (skipping kinds this version does not know), and values
//! into the model's own, names restored from the schema's index tables.

use std::sync::Arc;

use kdlith_diagnostic::ByteSpan;
use kdlith_model::{
    Asset, BoundContribution, BoundDeclaration, BoundRecord, DocumentPlace, Entry,
    ExpansionRequest, Field, Identity, ImportRequest, Item, Location, NodeId, OriginId,
    PendingBinding, Position, QualifiedName, RawSubtree, RawValidated, Reference, Repeated,
    ResolvedContribution, ScopeCompletion, SourceDocument, SourceId, Span, ValidationState, Value,
};
use serde_json::{Map, Value as Json, json};

use super::format::{
    Cursor, FLAG_ORIGINS, FLAG_TEXTS, HEADER_LEN, MAGIC, RawValue, VERSION, WireError, kind,
    skip_site, tag,
};
use super::schema::{EntryKind, WireSchema};

/// One batch of a wire stream: its header and its items' bytes.
#[derive(Clone, Copy, Debug)]
pub struct Batch<'a> {
    pub flags: u16,
    pub digest: u64,
    pub count: u32,
    body: &'a [u8],
}

impl<'a> Batch<'a> {
    /// The batch at the start of `bytes`, and the bytes after it.
    pub fn split(bytes: &'a [u8]) -> Result<(Self, &'a [u8]), WireError> {
        if bytes.len() < HEADER_LEN {
            return Err(WireError::new("the bytes end inside a batch header"));
        }
        if bytes[..4] != MAGIC {
            return Err(WireError::new("a batch does not begin with KDLW"));
        }
        let version = u16::from_le_bytes([bytes[4], bytes[5]]);
        if version != VERSION {
            return Err(WireError::new(format!(
                "batch version {version} is not kdlith-wire/1"
            )));
        }
        let flags = u16::from_le_bytes([bytes[6], bytes[7]]);
        let word = |at: usize| {
            u32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]])
        };
        let count = word(8);
        let len = word(12) as usize;
        let mut digest = [0; 8];
        digest.copy_from_slice(&bytes[16..24]);
        let end = HEADER_LEN
            .checked_add(len)
            .filter(|end| *end <= bytes.len())
            .ok_or_else(|| WireError::new("the bytes end inside a batch"))?;
        let batch = Self {
            flags,
            digest: u64::from_le_bytes(digest),
            count,
            body: &bytes[HEADER_LEN..end],
        };
        Ok((batch, &bytes[end..]))
    }

    /// Each item's kind and payload, in order; a reader skips a kind it
    /// does not know by its length.
    pub fn items(&self) -> impl Iterator<Item = Result<(u64, &'a [u8]), WireError>> + 'a {
        let mut cursor = Cursor::new(self.body);
        let mut left = self.count;
        std::iter::from_fn(move || {
            if left == 0 {
                return (!cursor.is_empty())
                    .then(|| Err(WireError::new("a batch holds more bytes than its items")));
            }
            left -= 1;
            Some(cursor.u().and_then(|kind| Ok((kind, cursor.bytes()?))))
        })
    }
}

/// One decoded item as the JSON item stream shows it, with the sites
/// its values carried, or the kind of an item this version skipped.
#[derive(Debug)]
#[non_exhaustive]
pub enum Decoded {
    Item(Json),
    Skipped(u64),
}

/// An object's fields as the wire holds them: each name with its value,
/// still to be read, its place among the layout's, and the order the
/// document wrote them in.
struct Parts<'b> {
    held: Vec<(String, RawValue<'b>)>,
    slots: Vec<usize>,
    order: Vec<usize>,
}

/// Reads items and values of one schema's batches.
pub struct Decoder<'s> {
    schema: &'s WireSchema,
    origins: bool,
    texts: bool,
}

/// What a record or declaration item holds before its field block.
pub struct RecordHead<'a> {
    pub(crate) node: u32,
    pub(crate) ty: u32,
    pub(crate) id: NodeId,
    pub(crate) origin: OriginId,
    pub(crate) validation: ValidationState,
    pub(crate) span: ByteSpan,
    pub(crate) site: Option<Location>,
    pub(crate) parent: Option<NodeId>,
    pub(crate) identity: Option<Identity>,
    /// The field block and what follows it.
    pub(crate) block: &'a [u8],
}

impl<'a> RecordHead<'a> {
    /// The head of the record (`kind::RECORD`) or declaration
    /// (`kind::DECLARATION`) item whose payload is `body`.
    pub(crate) fn read(item: u64, body: &'a [u8]) -> Result<Self, WireError> {
        let mut c = Cursor::new(body);
        let node = c.u32()?;
        let ty = c.u32()?;
        let id = node_id(&mut c)?;
        let origin = OriginId(c.u32()?);
        let validation = validation(c.byte()?);
        let (span, site) = place(&mut c, id.source)?;
        let parent = opt(&mut c, node_id)?;
        let identity = (item == kind::DECLARATION)
            .then(|| identity(&mut c))
            .transpose()?;
        Ok(Self {
            node,
            ty,
            id,
            origin,
            validation,
            span,
            site,
            parent,
            identity,
            block: c.rest(),
        })
    }
}

impl<'s> Decoder<'s> {
    pub fn new(schema: &'s WireSchema, flags: u16) -> Self {
        Self {
            schema,
            origins: flags & FLAG_ORIGINS != 0,
            texts: flags & FLAG_TEXTS != 0,
        }
    }

    /// The item of kind `item` whose payload is `body`.
    pub fn item(&self, item: u64, body: &[u8]) -> Result<Decoded, WireError> {
        let mut c = Cursor::new(body);
        let mut sites = Vec::new();
        let decoded = match item {
            kind::DOCUMENT => Item::Document(document_in(&mut c, self.texts)?),
            kind::RECORD | kind::DECLARATION => {
                let head = RecordHead::read(item, body)?;
                let mut c = Cursor::new(head.block);
                let fields = self.fields(&mut c, (head.node, head.ty), head.origin, &mut sites)?;
                let node_name = self.schema.node_name(head.node).unwrap_or_default();
                let type_name = match head.ty {
                    0 => node_name,
                    ty => self.schema.type_name(ty).unwrap_or_default(),
                };
                let mut record = BoundRecord::new(
                    head.id,
                    node_name,
                    type_name,
                    fields,
                    head.origin,
                    head.validation,
                    head.span,
                )
                .with_parent(head.parent)
                .with_decl(Some(head.node));
                record.site = head.site;
                match head.identity {
                    Some(identity) => {
                        Item::Declaration(BoundDeclaration::from_record(record, identity))
                    }
                    None => Item::Record(record),
                }
            }
            kind::CONTRIBUTION => {
                let node = node_id(&mut c)?;
                let target = reference(&mut c)?;
                let value = self.value(c.value()?)?;
                let layer = c.opt_str()?.map(str::to_owned);
                let scope = c.opt_str()?.map(str::to_owned);
                let origin = OriginId(c.u32()?);
                let validation = validation(c.byte()?);
                let (span, site) = place(&mut c, node.source)?;
                let mut contribution =
                    BoundContribution::new(node, target, value, origin, validation, span);
                contribution.layer = layer;
                contribution.scope = scope;
                contribution.site = site;
                Item::Contribution(contribution)
            }
            kind::IMPORT => {
                let node = node_id(&mut c)?;
                let expression = c.str()?.to_owned();
                let targets = strings(&mut c)?;
                let namespace = c.opt_str()?.map(str::to_owned);
                let project = strings(&mut c)?;
                let repeated = match c.byte()? {
                    0 => Repeated::Reject,
                    1 => Repeated::Coalesce,
                    _ => Repeated::Instantiate,
                };
                let site = location(&mut c)?;
                let origin = OriginId(c.u32()?);
                let mut request = ImportRequest::new(node, expression, site, origin)
                    .with_policy(project, repeated);
                request.targets = targets;
                request.namespace = namespace;
                Item::Import(request)
            }
            kind::PENDING_BINDING => {
                let node = node_id(&mut c)?;
                let field = c.str()?.to_owned();
                let against = reference(&mut c)?;
                let raw = self.value(c.value()?)?;
                let origin = OriginId(c.u32()?);
                let node_name = c.str()?.to_owned();
                let member = c.str()?.to_owned();
                let choices = c.opt_str()?.map(str::to_owned);
                let codec = c.str()?.to_owned();
                Item::PendingBinding(
                    PendingBinding::new(node, field, against, raw, origin)
                        .with_dependent(node_name, member, codec)
                        .with_choices(choices),
                )
            }
            kind::EXPANSION => {
                let node = node_id(&mut c)?;
                let target = reference(&mut c)?;
                let member = c.opt_str()?.map(str::to_owned);
                let site = location(&mut c)?;
                let origin = OriginId(c.u32()?);
                let owner = c.opt_str()?.map(str::to_owned);
                let at = c.usize()?;
                let mut request = ExpansionRequest::new(node, target, site, origin);
                request.member = member;
                if let Some(owner) = owner {
                    request = request.among(owner, at);
                }
                Item::Expansion(request)
            }
            kind::SCOPE_COMPLETE => {
                let source = SourceId(c.u32()?);
                let scope = opt(&mut c, node_id)?;
                Item::ScopeComplete(ScopeCompletion::new(source, scope))
            }
            kind::RESOLUTION => {
                let target = reference(&mut c)?;
                let value = self.value(c.value()?)?;
                let layers = strings(&mut c)?;
                let scope = c.opt_str()?.map(str::to_owned);
                Item::Resolution(ResolvedContribution::new(target, value, layers, scope))
            }
            kind::DIAGNOSTIC | kind::SOURCES => {
                let name = if item == kind::DIAGNOSTIC {
                    "diagnostic"
                } else {
                    "sources"
                };
                let data: Json = serde_json::from_str(c.str()?)
                    .map_err(|e| WireError::new(format!("a {name} payload is not JSON: {e}")))?;
                return Ok(Decoded::Item(json!({ "item": name, "data": data })));
            }
            kind::LINK => return self.link(&mut c).map(Decoded::Item),
            other => return Ok(Decoded::Skipped(other)),
        };
        let mut json = serde_json::to_value(&decoded)
            .map_err(|e| WireError::new(format!("an item does not serialize: {e}")))?;
        if !sites.is_empty()
            && let Some(Json::Object(data)) = json.get_mut("data")
        {
            data.insert("sites".to_owned(), Json::Array(sites));
        }
        Ok(Decoded::Item(json))
    }

    /// A record's or declaration's field block, names restored by its
    /// node and type.
    fn fields(
        &self,
        c: &mut Cursor<'_>,
        (node, ty): (u32, u32),
        origin: OriginId,
        sites: &mut Vec<Json>,
    ) -> Result<Vec<Field>, WireError> {
        let layout = self.schema.block_layout(node, ty);
        let count = c.usize()?;
        let mut fields = Vec::new();
        let mut slots = Vec::new();
        for at in 0..count {
            let raw = c.raw()?;
            if raw.tag == tag::ABSENT {
                continue;
            }
            let name = layout
                .names
                .get(at)
                .map_or_else(|| format!("#{at}"), ToString::to_string);
            let value = self.sited(raw, &name, sites)?;
            fields.push(Field::new(name, value, origin));
            slots.push(at);
        }
        for extra in 0..c.usize()? {
            let name = c.str()?.to_owned();
            let value = self.sited(c.raw()?, &name, sites)?;
            fields.push(Field::new(name, value, origin));
            slots.push(count + extra);
        }
        let order = order(c)?;
        if self.origins {
            for field in &mut fields {
                field.origin = OriginId(c.u32()?);
                field.redacted = c.flag()?;
                skip_trace(c)?;
            }
        }
        reorder(fields, &slots, &order)
    }

    /// A value, each site wrapper on it or on a value within it noted
    /// under its path from `path`, in the order written.
    fn sited(
        &self,
        raw: RawValue<'_>,
        path: &str,
        sites: &mut Vec<Json>,
    ) -> Result<Value, WireError> {
        // Walked on a stack of its own: a path grows with every level,
        // and the call stack is the value's alone.
        let mut open = vec![(path.to_owned(), raw)];
        while let Some((path, raw)) = open.pop() {
            let mut c = Cursor::new(raw.body);
            let within = open.len();
            match raw.tag {
                tag::SITE => {
                    let at = location(&mut c)?;
                    sites.push(site_json(&path, &at));
                    open.push((path, c.raw()?));
                }
                tag::LIST => {
                    for at in 0..c.usize()? {
                        open.push((format!("{path}.{at}"), c.raw()?));
                    }
                }
                tag::MAP => {
                    for _ in 0..c.usize()? {
                        let key = self.key(c.value()?)?;
                        open.push((format!("{path}.{}", key.key), c.raw()?));
                    }
                }
                tag::OBJECT => {
                    let held = self.object(&mut c)?.held.into_iter();
                    open.extend(held.map(|(name, raw)| (format!("{path}.{name}"), raw)));
                }
                tag::VARIANT => match self.variant(&mut c)? {
                    (Some(name), raw) => open.push((format!("{path}.{name}"), raw)),
                    (None, raw) => open.push((path, raw)),
                },
                _ => {}
            }
            open[within..].reverse();
        }
        self.value(raw)
    }

    /// An object's fields, their names restored, each value still to be
    /// read.
    fn object<'b>(&self, c: &mut Cursor<'b>) -> Result<Parts<'b>, WireError> {
        let ty = c.u32()?;
        let layout = self.schema.object(ty);
        let count = c.usize()?;
        let mut held = Vec::with_capacity(count.min(1024));
        let mut slots = Vec::new();
        for at in 0..count {
            let value = c.raw()?;
            if value.tag == tag::ABSENT {
                continue;
            }
            let name = layout
                .and_then(|l| l.names.get(at))
                .map_or_else(|| format!("#{at}"), ToString::to_string);
            held.push((name, value));
            slots.push(at);
        }
        for extra in 0..c.usize()? {
            let name = c.str()?.to_owned();
            held.push((name, c.raw()?));
            slots.push(count + extra);
        }
        let order = order(c)?;
        Ok(Parts { held, slots, order })
    }

    /// A union's value, still to be read, under the discriminator a node
    /// form spells.
    fn variant<'b>(&self, c: &mut Cursor<'b>) -> Result<(Option<String>, RawValue<'b>), WireError> {
        let ty = c.u32()?;
        let variant = c.usize()?;
        let form = c.byte()?;
        let inner = c.raw()?;
        if form == 1 {
            return Ok((None, inner));
        }
        match self.schema.kind(ty) {
            Some(EntryKind::Union(variants)) => variants
                .get(variant)
                .map(|v| (Some(v.discriminator.to_string()), inner))
                .ok_or_else(|| WireError::new("a variant index is out of range")),
            _ => Err(WireError::new("a variant names no union type")),
        }
    }

    /// A map key as an entry holding no value yet; [`keyed`] gives it
    /// its value.
    fn key(&self, raw: RawValue<'_>) -> Result<Entry, WireError> {
        match self.value(raw)? {
            Value::Reference(reference) => Ok(Entry::referenced(reference, Value::Null)),
            Value::String(key) => Ok(Entry::new(key, Value::Null)),
            other => Err(WireError::new(format!(
                "a map key is {other:?}, not a string"
            ))),
        }
    }

    /// A value, site wrappers dropped and declared names restored.
    pub fn value(&self, raw: RawValue<'_>) -> Result<Value, WireError> {
        let mut c = Cursor::new(raw.body);
        Ok(match raw.tag {
            tag::NULL => Value::Null,
            tag::BOOL => Value::Bool(c.byte()? != 0),
            tag::NUMBER => Value::Number(text(raw.body)?.to_owned()),
            tag::STRING => Value::String(text(raw.body)?.to_owned()),
            tag::LIST => {
                let count = c.usize()?;
                let mut items = Vec::with_capacity(count.min(1024));
                for _ in 0..count {
                    items.push(self.value(c.value()?)?);
                }
                Value::List(items)
            }
            tag::MAP => {
                let count = c.usize()?;
                let mut entries = Vec::with_capacity(count.min(1024));
                for _ in 0..count {
                    let key = self.key(c.value()?)?;
                    let value = self.value(c.value()?)?;
                    entries.push(keyed(key, value));
                }
                Value::Map(entries)
            }
            tag::REFERENCE => Value::Reference(reference(&mut c)?),
            tag::ASSET => Value::Asset(asset(&mut c)?),
            tag::RAW => Value::Raw(Box::new(raw_subtree(&mut c)?)),
            tag::OBJECT => {
                let parts = self.object(&mut c)?;
                let mut entries = Vec::with_capacity(parts.held.len());
                for (name, raw) in parts.held {
                    entries.push(Entry::new(name, self.value(raw)?));
                }
                Value::Map(reorder(entries, &parts.slots, &parts.order)?)
            }
            tag::ENUM => {
                let ty = c.u32()?;
                let member = c.usize()?;
                match self.schema.kind(ty) {
                    Some(EntryKind::Enum(members)) => match members.get(member) {
                        Some(name) => Value::String(name.to_string()),
                        None => return Err(WireError::new("an enum member index is out of range")),
                    },
                    _ => return Err(WireError::new("an enum value names no enum type")),
                }
            }
            tag::VARIANT => match self.variant(&mut c)? {
                (Some(name), raw) => Value::Map(vec![Entry::new(name, self.value(raw)?)]),
                (None, raw) => return self.value(raw),
            },
            tag::SITE => {
                skip_site(&mut c)?;
                return self.value(c.raw()?);
            }
            other => return Err(WireError::new(format!("value tag {other} is unknown"))),
        })
    }

    fn link(&self, c: &mut Cursor<'_>) -> Result<Json, WireError> {
        let reference_type = c.u()?;
        let target = reference(c)?;
        let node = c.opt_str()?;
        let field = c.opt_str()?;
        let key = c.flag()?;
        let attempt = c.opt_str()?;
        let (outcome, unmet) = match c.byte()? {
            0 => ("resolved", Vec::new()),
            1 => ("external", Vec::new()),
            2 => ("unresolved", Vec::new()),
            3 => ("ambiguous", Vec::new()),
            4 => {
                let mut unmet = Vec::new();
                for _ in 0..c.usize()? {
                    unmet.push(json!({
                        "qualifier": c.str()?,
                        "spelled": c.opt_str()?,
                        "declared": c.opt_str()?,
                    }));
                }
                ("unmet-qualifier", unmet)
            }
            _ => ("unknown", Vec::new()),
        };
        let mut candidates = Vec::new();
        for _ in 0..c.usize()? {
            let node = node_id(c)?;
            let identity = identity(c)?;
            candidates.push(json!({ "node": node, "identity": identity }));
        }
        let gated = strings(c)?;
        let mistyped = strings(c)?;
        let mut data = Map::new();
        data.insert("reference-type".to_owned(), json!(reference_type));
        data.insert("reference".to_owned(), json!(target));
        data.insert("node".to_owned(), json!(node));
        data.insert("field".to_owned(), json!(field));
        data.insert("key".to_owned(), json!(key));
        data.insert("attempt".to_owned(), json!(attempt));
        data.insert("outcome".to_owned(), json!(outcome));
        if !unmet.is_empty() {
            data.insert("unmet".to_owned(), Json::Array(unmet));
        }
        data.insert("candidates".to_owned(), Json::Array(candidates));
        data.insert("gated".to_owned(), json!(gated));
        data.insert("mistyped".to_owned(), json!(mistyped));
        Ok(json!({ "item": "link", "data": data }))
    }
}

/// The entry `key` holding `value`.
fn keyed(key: Entry, value: Value) -> Entry {
    match key.reference {
        Some(reference) => Entry::referenced(reference, value),
        None => Entry::new(key.key, value),
    }
}

fn text(bytes: &[u8]) -> Result<&str, WireError> {
    std::str::from_utf8(bytes).map_err(|_| WireError::new("a string is not UTF-8"))
}

fn site_json(path: &str, at: &Location) -> Json {
    json!({
        "path": path,
        "source": at.source.0,
        "span": [at.span.start.offset, at.span.end.offset],
        "line": at.span.start.line,
        "column": at.span.start.column,
    })
}

fn validation(state: u8) -> ValidationState {
    match state {
        0 => ValidationState::Valid,
        1 => ValidationState::Provisional,
        _ => ValidationState::Invalid,
    }
}

fn opt<T>(
    c: &mut Cursor<'_>,
    read: impl Fn(&mut Cursor<'_>) -> Result<T, WireError>,
) -> Result<Option<T>, WireError> {
    if c.flag()? {
        read(c).map(Some)
    } else {
        Ok(None)
    }
}

/// An item node's span and site, as the encoder's `place` writes them.
fn place(c: &mut Cursor<'_>, source: SourceId) -> Result<(ByteSpan, Option<Location>), WireError> {
    let start = c.u32()?;
    let end = start
        .checked_add(c.u32()?)
        .ok_or_else(|| WireError::new("a span ends past the largest offset"))?;
    let site = match c.byte()? {
        0 => None,
        1 => Some(location(c)?),
        2 => {
            let (line, column) = (c.u32()?, c.u32()?);
            let end_line = line
                .checked_add(c.u32()?)
                .ok_or_else(|| WireError::new("a site ends past the largest line"))?;
            let end_column = c.u32()?;
            Some(Location::new(
                source,
                Span::new(
                    Position::new(start, line, column),
                    Position::new(end, end_line, end_column),
                ),
            ))
        }
        other => return Err(WireError::new(format!("unknown site form {other}"))),
    };
    Ok((ByteSpan::new(start, end), site))
}

pub fn node_id(c: &mut Cursor<'_>) -> Result<NodeId, WireError> {
    Ok(NodeId::new(SourceId(c.u32()?), c.u32()?))
}

fn positions(c: &mut Cursor<'_>) -> Result<Span, WireError> {
    let start = Position::new(c.u32()?, c.u32()?, c.u32()?);
    let end = Position::new(c.u32()?, c.u32()?, c.u32()?);
    Ok(Span::new(start, end))
}

pub fn location(c: &mut Cursor<'_>) -> Result<Location, WireError> {
    let source = SourceId(c.u32()?);
    Ok(Location::new(source, positions(c)?))
}

fn strings(c: &mut Cursor<'_>) -> Result<Vec<String>, WireError> {
    let count = c.usize()?;
    let mut items = Vec::with_capacity(count.min(1024));
    for _ in 0..count {
        items.push(c.str()?.to_owned());
    }
    Ok(items)
}

fn identity(c: &mut Cursor<'_>) -> Result<Identity, WireError> {
    let domain = c.str()?.to_owned();
    Ok(Identity::new(domain, QualifiedName(strings(c)?)))
}

pub fn reference(c: &mut Cursor<'_>) -> Result<Reference, WireError> {
    let domain = c.str()?.to_owned();
    let name = QualifiedName(strings(c)?);
    let written = c.str()?.to_owned();
    let mut qualifiers = Vec::new();
    for _ in 0..c.usize()? {
        qualifiers.push((c.str()?.to_owned(), c.str()?.to_owned()));
    }
    let context = c.opt_str()?.map(Into::into);
    let site = location(c)?;
    let mut reference = Reference::new(domain, name, written, site);
    reference.qualifiers = qualifiers;
    reference.context = context;
    Ok(reference)
}

fn asset(c: &mut Cursor<'_>) -> Result<Asset, WireError> {
    let location_text = c.str()?.to_owned();
    let source = c.str()?.to_owned();
    let digest = c.opt_str()?.map(str::to_owned);
    Ok(match c.byte()? {
        1 => {
            let ty = c.str()?.to_owned();
            let text = c.str()?.to_owned();
            Asset::written(ty, text, location(c)?)
        }
        // Resolved by the reading that wrote it, whose source set this
        // process cannot vouch for: no fingerprint opens it here.
        2 => Asset::resolved(location_text, source, digest, 0),
        // An asset no reading vouches for reads back detached, as the
        // model's own serialized form does.
        _ => serde_json::from_value(json!({
            "location": location_text,
            "source": source,
            "digest": digest,
        }))
        .map_err(|e| WireError::new(format!("an asset does not read back: {e}")))?,
    })
}

fn raw_subtree(c: &mut Cursor<'_>) -> Result<RawSubtree, WireError> {
    let text: Arc<str> = c.str()?.into();
    let source = SourceId(c.u32()?);
    let span = positions(c)?;
    let schema = c.opt_str()?.map(str::to_owned);
    let profile = c.opt_str()?.map(str::to_owned);
    let validated = if c.flag()? {
        Some(RawValidated::new(c.str()?, c.str()?, c.str()?))
    } else {
        None
    };
    let document = c.str()?;
    let mut raw = RawSubtree::new(text, source, span, document).with_schema(schema, profile);
    raw.validated = validated;
    Ok(raw)
}

/// Step over a field's trace without keeping it.
fn skip_trace(c: &mut Cursor<'_>) -> Result<(), WireError> {
    for _ in 0..c.usize()? {
        match c.byte()? {
            0 => {
                location(c)?;
            }
            1 => {
                c.byte()?;
                location(c)?;
                for _ in 0..c.usize()? {
                    c.u()?;
                }
            }
            2 => {
                c.str()?;
            }
            3 => {
                location(c)?;
                strings(c)?;
            }
            other => return Err(WireError::new(format!("origin kind {other} is unknown"))),
        }
    }
    Ok(())
}

/// A field block's order trailer: empty when the block's own order is
/// the item's, else each present field's slot in the item's order.
fn order(c: &mut Cursor<'_>) -> Result<Vec<usize>, WireError> {
    let count = c.usize()?;
    let mut order = Vec::with_capacity(count.min(1024));
    for _ in 0..count {
        order.push(c.usize()?);
    }
    Ok(order)
}

/// `items`, whose slots are `slots` (ascending), in the item order
/// `order` gives, or as they are when it is empty.
fn reorder<T>(items: Vec<T>, slots: &[usize], order: &[usize]) -> Result<Vec<T>, WireError> {
    if order.is_empty() {
        return Ok(items);
    }
    if order.len() != items.len() {
        return Err(WireError::new(
            "a field block's order names another count of fields",
        ));
    }
    let mut items: Vec<Option<T>> = items.into_iter().map(Some).collect();
    order
        .iter()
        .map(|slot| {
            slots
                .binary_search(slot)
                .ok()
                .and_then(|at| items[at].take())
                .ok_or_else(|| {
                    WireError::new("a field block's order names a slot it does not hold")
                })
        })
        .collect()
}

/// The document item whose payload is `body`, in a batch whose header
/// flags are `flags`: under [`FLAG_TEXTS`] it carries the document's
/// text.
pub fn document(body: &[u8], flags: u16) -> Result<SourceDocument, WireError> {
    document_in(&mut Cursor::new(body), flags & FLAG_TEXTS != 0)
}

fn document_in(c: &mut Cursor<'_>, texts: bool) -> Result<SourceDocument, WireError> {
    let source = SourceId(c.u32()?);
    let path = c.str()?.to_owned();
    let digest = c.opt_str()?.map(str::to_owned);
    let place = if c.flag()? {
        let source = c.opt_str()?.map(str::to_owned);
        Some(DocumentPlace::new(source, c.str()?))
    } else {
        None
    };
    let mut document = SourceDocument::new(source, path).with_place(place);
    if let Some(digest) = digest {
        document = document.with_digest(digest);
    }
    if texts {
        document = document.with_text(c.str()?);
    }
    Ok(document)
}
