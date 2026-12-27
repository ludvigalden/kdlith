//! A compiled definition as bytes, and back: the image a compiled-schema
//! cache stores, so a definition compiled once is read in place of being
//! compiled again.
//!
//! The image is internal. Its layout follows the engine's own types
//! field by field, it changes whenever they do, and it is read only by
//! the build that wrote it: a reader names the build it expects
//! ([`IMAGE_FORMAT`], [`image_layout`]) and refuses any other. Nothing
//! derived is stored — the binding tables and the compiled patterns a
//! reading builds on first use are built again — and a definition that
//! holds a used schema it resolved has no image, since the tree it was
//! read from is a live handle of the reading that resolved it.
//!
//! Every type the image holds is listed once below. A struct names every
//! field and an enum every variant, so a field or a variant added to one
//! of them without a place here fails to compile, never to store.

use std::collections::{BTreeMap, BTreeSet};

use kdlith_diagnostic::{ByteSpan, DiagnosticRecord, Label, Severity};
use kdlith_model::{
    DuplicateTreatment, FieldMerge, MissingRequirement, Repeated, ResolutionSelection, Value,
};
use kdlith_runtime::{ContextLayout, NamespaceId, SlotId};

use crate::bindings::{
    Arity, BindingCatalog, BindingCodec, CaseRule, ChildGroup, ChildPlan, ChildRule, Collision,
    Condition, ContextPolicy, DependentBinding, DescendantRule, DomainScope, DuplicateKeys, Effect,
    EffectGroup, EffectTarget, FieldBinding, GroupKind, GroupSourceKind, IdentityDecl, Judged,
    LayoutDecl, LayoutOrder, NodeAnnotation, NodeDecl, NodeDeclId, ParentKey, PathValueBinding,
    PendingGroupSource, Placement, ReferencedRule, Role, Scope, ScopeId, SequenceDecl,
    SequenceStep, SetFrom, Source as FieldSource, WhenBranch,
};
use crate::definition::{
    AccumulateOp, AnnotationDecl, CheckScope, Definition, DefinitionKind, DocumentRule, ImportDecl,
    LocationsDecl, MatchKind, MatchRule, MergeDuplicates, OpenWorldDecl, Patterns, ProfileDecl,
    ProviderDecl, Qualification, QualifierDecl, ReferenceDecl, ResolutionPolicyDecl, SlotDecl,
    SlotDuplicates, SourceContextDecl, SourceContextMode, SourceFieldDecl, UseDecl,
};
use crate::diag::Site;
use crate::names::{Names, Sym};
use crate::plan::{
    ContextPlan, ContextRead, DeferredBinding, EffectStep, EffectSteps, NodePlan, ProcessingPlan,
};
use crate::structure::{Occurs, OrderRule, ScopeGroup, ScopeRules};
use crate::symbols::{
    ContributionDescriptor, DeclarationDescriptor, ReferencePolicy, SymbolCatalog,
};
use crate::types::{
    AssetBase, AssetDecl, AssetKind, Builtin, CaptureDef, CodecDecl, Constraint, DatePrecision,
    DefaultSpec, EnumMember, EnumType, ExpandedGroup, FieldDef, FormatRule, MapType, ObjectType,
    QuantitySpelling, Range, Sensitivity, StringFormat, StringType, TextLayout, TextPattern,
    TextReference, TextUnit, TypeCatalog, TypeDecl, TypeExpr, TypeId, TypeKind, UnionType,
    UrlScheme, ValidatorUse, Variant,
};

/// The image format's own number, raised by hand when the encoding
/// below changes in a way the type listing does not show (a primitive's
/// encoding, the order of the image's parts).
pub const IMAGE_FORMAT: u32 = 1;

/// The image layout: every type the image holds, with its fields or its
/// variants and their tags, in the order they are written. A reader
/// keys what it stores by it (with [`IMAGE_FORMAT`] and the build), so
/// a build whose types differ never reads an image of another.
pub fn image_layout() -> impl Iterator<Item = &'static str> {
    STRUCTS.iter().chain(ENUMS).chain(MANUAL).copied()
}

impl Definition {
    /// This definition as an image, or `None` when it has none: it holds
    /// a used schema it resolved, or a value of a kind the image cannot
    /// hold. Not part of the API: the compiled-schema cache's.
    #[doc(hidden)]
    pub fn to_image(&self) -> Option<Vec<u8>> {
        if self.uses.iter().any(|decl| decl.resolved.is_some()) {
            return None;
        }
        let mut writer = Writer::default();
        self.put(&mut writer);
        writer.ok.then_some(writer.buf)
    }

    /// The definition an image holds, or `None` when the bytes are not
    /// a whole image of this build's layout. Not part of the API.
    #[doc(hidden)]
    pub fn from_image(bytes: &[u8]) -> Option<Definition> {
        let mut reader = Reader { buf: bytes, at: 0 };
        let definition = Definition::get(&mut reader).ok()?;
        (reader.at == bytes.len()).then_some(definition)
    }
}

/// Why an image did not read: it is not one of this layout's.
pub(crate) struct Bad;

/// The bytes being written, and whether every value had a place in them.
pub(crate) struct Writer {
    buf: Vec<u8>,
    ok: bool,
}

impl Default for Writer {
    fn default() -> Self {
        Self {
            buf: Vec::with_capacity(4096),
            ok: true,
        }
    }
}

impl Writer {
    fn byte(&mut self, byte: u8) {
        self.buf.push(byte);
    }

    /// An unsigned number, seven bits a byte, low bits first.
    fn uint(&mut self, mut value: u64) {
        loop {
            let low = (value & 0x7f) as u8;
            value >>= 7;
            if value == 0 {
                self.buf.push(low);
                return;
            }
            self.buf.push(low | 0x80);
        }
    }

    fn len(&mut self, len: usize) {
        self.uint(len as u64);
    }

    fn bytes(&mut self, bytes: &[u8]) {
        self.len(bytes.len());
        self.buf.extend_from_slice(bytes);
    }

    /// A value the image has no place for: the image is not written.
    fn fail(&mut self) {
        self.ok = false;
    }
}

/// The bytes being read and how far.
pub(crate) struct Reader<'b> {
    buf: &'b [u8],
    at: usize,
}

impl<'b> Reader<'b> {
    fn byte(&mut self) -> Result<u8, Bad> {
        let byte = *self.buf.get(self.at).ok_or(Bad)?;
        self.at += 1;
        Ok(byte)
    }

    fn uint(&mut self) -> Result<u64, Bad> {
        let mut value = 0u64;
        let mut shift = 0u32;
        loop {
            let byte = self.byte()?;
            let low = u64::from(byte & 0x7f);
            if shift >= 64 || (shift == 63 && low > 1) {
                return Err(Bad);
            }
            value |= low << shift;
            if byte & 0x80 == 0 {
                return Ok(value);
            }
            shift += 7;
        }
    }

    fn len(&mut self) -> Result<usize, Bad> {
        let len = usize::try_from(self.uint()?).map_err(|_| Bad)?;
        // A length past the bytes left is damage, not an allocation.
        if len > self.buf.len() - self.at {
            return Err(Bad);
        }
        Ok(len)
    }

    fn bytes(&mut self) -> Result<&'b [u8], Bad> {
        let len = self.len()?;
        let bytes = &self.buf[self.at..self.at + len];
        self.at += len;
        Ok(bytes)
    }

    fn str(&mut self) -> Result<&'b str, Bad> {
        std::str::from_utf8(self.bytes()?).map_err(|_| Bad)
    }
}

/// A value the image holds.
pub(crate) trait Persist: Sized {
    fn put(&self, w: &mut Writer);
    fn get(r: &mut Reader<'_>) -> Result<Self, Bad>;
}

impl Persist for bool {
    fn put(&self, w: &mut Writer) {
        w.byte(u8::from(*self));
    }
    fn get(r: &mut Reader<'_>) -> Result<Self, Bad> {
        match r.byte()? {
            0 => Ok(false),
            1 => Ok(true),
            _ => Err(Bad),
        }
    }
}

impl Persist for u32 {
    fn put(&self, w: &mut Writer) {
        w.uint(u64::from(*self));
    }
    fn get(r: &mut Reader<'_>) -> Result<Self, Bad> {
        u32::try_from(r.uint()?).map_err(|_| Bad)
    }
}

impl Persist for u64 {
    fn put(&self, w: &mut Writer) {
        w.uint(*self);
    }
    fn get(r: &mut Reader<'_>) -> Result<Self, Bad> {
        r.uint()
    }
}

impl Persist for usize {
    fn put(&self, w: &mut Writer) {
        w.uint(*self as u64);
    }
    fn get(r: &mut Reader<'_>) -> Result<Self, Bad> {
        usize::try_from(r.uint()?).map_err(|_| Bad)
    }
}

impl Persist for String {
    fn put(&self, w: &mut Writer) {
        w.bytes(self.as_bytes());
    }
    fn get(r: &mut Reader<'_>) -> Result<Self, Bad> {
        r.str().map(str::to_owned)
    }
}

impl Persist for Box<str> {
    fn put(&self, w: &mut Writer) {
        w.bytes(self.as_bytes());
    }
    fn get(r: &mut Reader<'_>) -> Result<Self, Bad> {
        r.str().map(Box::from)
    }
}

impl<T: Persist> Persist for Box<T> {
    fn put(&self, w: &mut Writer) {
        (**self).put(w);
    }
    fn get(r: &mut Reader<'_>) -> Result<Self, Bad> {
        T::get(r).map(Box::new)
    }
}

impl<T: Persist> Persist for Option<T> {
    fn put(&self, w: &mut Writer) {
        match self {
            None => w.byte(0),
            Some(value) => {
                w.byte(1);
                value.put(w);
            }
        }
    }
    fn get(r: &mut Reader<'_>) -> Result<Self, Bad> {
        match r.byte()? {
            0 => Ok(None),
            1 => T::get(r).map(Some),
            _ => Err(Bad),
        }
    }
}

impl<T: Persist> Persist for Vec<T> {
    fn put(&self, w: &mut Writer) {
        w.len(self.len());
        for value in self {
            value.put(w);
        }
    }
    fn get(r: &mut Reader<'_>) -> Result<Self, Bad> {
        let len = r.len()?;
        let mut values = Vec::with_capacity(len);
        for _ in 0..len {
            values.push(T::get(r)?);
        }
        Ok(values)
    }
}

impl<K: Persist + Ord, V: Persist> Persist for BTreeMap<K, V> {
    fn put(&self, w: &mut Writer) {
        w.len(self.len());
        for (key, value) in self {
            key.put(w);
            value.put(w);
        }
    }
    fn get(r: &mut Reader<'_>) -> Result<Self, Bad> {
        let len = r.len()?;
        let mut map = BTreeMap::new();
        for _ in 0..len {
            let key = K::get(r)?;
            let value = V::get(r)?;
            map.insert(key, value);
        }
        // A key written twice is damage: the map would read shorter.
        (map.len() == len).then_some(map).ok_or(Bad)
    }
}

impl<T: Persist + Ord> Persist for BTreeSet<T> {
    fn put(&self, w: &mut Writer) {
        w.len(self.len());
        for value in self {
            value.put(w);
        }
    }
    fn get(r: &mut Reader<'_>) -> Result<Self, Bad> {
        let len = r.len()?;
        let mut set = BTreeSet::new();
        for _ in 0..len {
            set.insert(T::get(r)?);
        }
        (set.len() == len).then_some(set).ok_or(Bad)
    }
}

impl<A: Persist, B: Persist> Persist for (A, B) {
    fn put(&self, w: &mut Writer) {
        self.0.put(w);
        self.1.put(w);
    }
    fn get(r: &mut Reader<'_>) -> Result<Self, Bad> {
        Ok((A::get(r)?, B::get(r)?))
    }
}

/// The numbered identities: each is its number.
macro_rules! numbered {
    ($($ty:ident),* $(,)?) => {
        $(impl Persist for $ty {
            fn put(&self, w: &mut Writer) {
                w.uint(u64::from(self.0));
            }
            fn get(r: &mut Reader<'_>) -> Result<Self, Bad> {
                u32::try_from(r.uint()?).map($ty).map_err(|_| Bad)
            }
        })*
    };
}

numbered!(Sym, TypeId, NodeDeclId, ScopeId);

impl Persist for SlotId {
    fn put(&self, w: &mut Writer) {
        w.len(self.index());
    }
    fn get(r: &mut Reader<'_>) -> Result<Self, Bad> {
        SlotId::from_index(usize::get(r)?).ok_or(Bad)
    }
}

impl Persist for NamespaceId {
    fn put(&self, w: &mut Writer) {
        w.len(self.index());
    }
    fn get(r: &mut Reader<'_>) -> Result<Self, Bad> {
        NamespaceId::from_index(usize::get(r)?).ok_or(Bad)
    }
}

/// A context layout as its namespace count and each slot's namespace,
/// declared again in that order through the layout's own API.
impl Persist for ContextLayout {
    fn put(&self, w: &mut Writer) {
        w.len(self.namespace_count());
        w.len(self.slot_count());
        for slot in self.slots() {
            self.namespace_of(slot).put(w);
        }
    }
    fn get(r: &mut Reader<'_>) -> Result<Self, Bad> {
        let namespaces = r.len()?;
        let slots = r.len()?;
        let mut layout = ContextLayout::new();
        for _ in 0..namespaces {
            layout.namespace();
        }
        for _ in 0..slots {
            let namespace = Option::<NamespaceId>::get(r)?;
            layout.slot(namespace).ok_or(Bad)?;
        }
        Ok(layout)
    }
}

impl Persist for ByteSpan {
    fn put(&self, w: &mut Writer) {
        self.start.put(w);
        self.end.put(w);
    }
    fn get(r: &mut Reader<'_>) -> Result<Self, Bad> {
        Ok(ByteSpan::new(u32::get(r)?, u32::get(r)?))
    }
}

/// A bound value, in the serialized form the item stream gives it.
impl Persist for Value {
    fn put(&self, w: &mut Writer) {
        match serde_json::to_string(self) {
            Ok(text) => w.bytes(text.as_bytes()),
            Err(_) => w.fail(),
        }
    }
    fn get(r: &mut Reader<'_>) -> Result<Self, Bad> {
        serde_json::from_str(r.str()?).map_err(|_| Bad)
    }
}

/// A pattern as written: it is compiled when first used.
impl Persist for TextPattern {
    fn put(&self, w: &mut Writer) {
        w.bytes(self.as_str().as_bytes());
    }
    fn get(r: &mut Reader<'_>) -> Result<Self, Bad> {
        Ok(TextPattern::new(r.str()?.to_owned()))
    }
}

impl Persist for serde_json::Value {
    fn put(&self, w: &mut Writer) {
        match serde_json::to_string(self) {
            Ok(text) => w.bytes(text.as_bytes()),
            Err(_) => w.fail(),
        }
    }
    fn get(r: &mut Reader<'_>) -> Result<Self, Bad> {
        serde_json::from_str(r.str()?).map_err(|_| Bad)
    }
}

/// The policies another crate names, by the names they read from.
macro_rules! named {
    ($($ty:ident),* $(,)?) => {
        $(impl Persist for $ty {
            fn put(&self, w: &mut Writer) {
                w.bytes(self.name().as_bytes());
            }
            fn get(r: &mut Reader<'_>) -> Result<Self, Bad> {
                $ty::from_name(r.str()?).ok_or(Bad)
            }
        })*
    };
}

named!(
    DuplicateTreatment,
    FieldMerge,
    MissingRequirement,
    ResolutionSelection
);

impl Persist for Repeated {
    fn put(&self, w: &mut Writer) {
        let name = match self {
            Repeated::Reject => "reject",
            Repeated::Coalesce => "coalesce",
            Repeated::Instantiate => "instantiate",
            _ => return w.fail(),
        };
        w.bytes(name.as_bytes());
    }
    fn get(r: &mut Reader<'_>) -> Result<Self, Bad> {
        Repeated::from_name(r.str()?).ok_or(Bad)
    }
}

impl Persist for Severity {
    fn put(&self, w: &mut Writer) {
        w.byte(match self {
            Severity::Error => 0,
            Severity::Warning => 1,
            Severity::Note => 2,
            _ => return w.fail(),
        });
    }
    fn get(r: &mut Reader<'_>) -> Result<Self, Bad> {
        match r.byte()? {
            0 => Ok(Severity::Error),
            1 => Ok(Severity::Warning),
            2 => Ok(Severity::Note),
            _ => Err(Bad),
        }
    }
}

impl Persist for Label {
    fn put(&self, w: &mut Writer) {
        self.source_path.put(w);
        self.span.put(w);
        self.line.put(w);
        self.col.put(w);
        self.message.put(w);
    }
    fn get(r: &mut Reader<'_>) -> Result<Self, Bad> {
        let source_path = Option::<String>::get(r)?;
        let span = ByteSpan::get(r)?;
        let mut label = Label::new(source_path, span, String::new());
        label.line = Option::get(r)?;
        label.col = Option::get(r)?;
        label.message = String::get(r)?;
        Ok(label)
    }
}

/// A definition's advisory diagnostics: a record of a registered code,
/// every field as it was raised.
impl Persist for DiagnosticRecord {
    fn put(&self, w: &mut Writer) {
        self.code.put(w);
        self.severity.put(w);
        self.source_path.put(w);
        self.span.put(w);
        self.line.put(w);
        self.col.put(w);
        self.origin.put(w);
        self.labels.put(w);
        self.related.put(w);
        self.correction.put(w);
        self.message.put(w);
        self.facts.put(w);
    }
    fn get(r: &mut Reader<'_>) -> Result<Self, Bad> {
        let code = String::get(r)?;
        let mut record = DiagnosticRecord::from_code(&code).ok_or(Bad)?;
        record.severity = Severity::get(r)?;
        record.source_path = Option::get(r)?;
        record.span = Option::get(r)?;
        record.line = Option::get(r)?;
        record.col = Option::get(r)?;
        record.origin = Option::get(r)?;
        record.labels = Vec::get(r)?;
        record.related = Vec::get(r)?;
        record.correction = String::get(r)?;
        record.message = Option::get(r)?;
        record.facts = <BTreeMap<String, serde_json::Value> as Persist>::get(r)?;
        Ok(record)
    }
}

/// The interned names: their spellings in first-use order, the index
/// rebuilt from them.
impl Persist for Names {
    fn put(&self, w: &mut Writer) {
        self.spelled.put(w);
    }
    fn get(r: &mut Reader<'_>) -> Result<Self, Bad> {
        let spelled = Vec::<Box<str>>::get(r)?;
        let mut names = Names::default();
        for name in &spelled {
            names.intern(name);
        }
        // A spelling written twice would intern once: damage.
        (names.spelled == spelled).then_some(names).ok_or(Bad)
    }
}

/// A use as written. Only an unresolved use has an image
/// ([`Definition::to_image`] refuses a resolved one).
impl Persist for UseDecl {
    fn put(&self, w: &mut Writer) {
        if self.resolved.is_some() {
            return w.fail();
        }
        self.namespace.put(w);
        self.path.put(w);
        self.version.put(w);
        self.site.put(w);
        self.typed.put(w);
    }
    fn get(r: &mut Reader<'_>) -> Result<Self, Bad> {
        let mut decl = UseDecl::new(
            Sym::get(r)?,
            String::get(r)?,
            String::get(r)?,
            Site::get(r)?,
        );
        decl.typed = bool::get(r)?;
        Ok(decl)
    }
}

/// The definition: every field but the lazily built runtime, which a
/// definition read from its image builds again on first use.
impl Persist for Definition {
    fn put(&self, w: &mut Writer) {
        let Definition {
            kind,
            name,
            version,
            documents,
            texts,
            names,
            types,
            bindings,
            symbols,
            plan,
            slots,
            imports,
            profiles,
            locations,
            layout,
            references,
            annotations,
            resolution,
            providers,
            source_context,
            document_rule,
            uses,
            scope,
            notes,
            runtime: _,
        } = self;
        kind.put(w);
        name.put(w);
        version.put(w);
        documents.put(w);
        texts.put(w);
        names.put(w);
        types.put(w);
        bindings.put(w);
        symbols.put(w);
        plan.put(w);
        slots.put(w);
        imports.put(w);
        profiles.put(w);
        locations.put(w);
        layout.put(w);
        references.put(w);
        annotations.put(w);
        resolution.put(w);
        providers.put(w);
        source_context.put(w);
        document_rule.put(w);
        uses.put(w);
        scope.put(w);
        notes.put(w);
    }
    fn get(r: &mut Reader<'_>) -> Result<Self, Bad> {
        Ok(Definition {
            kind: Persist::get(r)?,
            name: Persist::get(r)?,
            version: Persist::get(r)?,
            documents: Persist::get(r)?,
            texts: Persist::get(r)?,
            names: Persist::get(r)?,
            types: Persist::get(r)?,
            bindings: Persist::get(r)?,
            symbols: Persist::get(r)?,
            plan: Persist::get(r)?,
            slots: Persist::get(r)?,
            imports: Persist::get(r)?,
            profiles: Persist::get(r)?,
            locations: Persist::get(r)?,
            layout: Persist::get(r)?,
            references: Persist::get(r)?,
            annotations: Persist::get(r)?,
            resolution: Persist::get(r)?,
            providers: Persist::get(r)?,
            source_context: Persist::get(r)?,
            document_rule: Persist::get(r)?,
            uses: Persist::get(r)?,
            scope: Persist::get(r)?,
            notes: Persist::get(r)?,
            runtime: crate::bind::RuntimeCell::default(),
        })
    }
}

/// The types written by hand above, as the layout names them.
const MANUAL: &[&str] = &[
    "Sym(u32) TypeId(u32) NodeDeclId(u32) ScopeId(u32) SlotId(index) NamespaceId(index)",
    "ContextLayout { namespaces, slots: [Option<NamespaceId>] }",
    "ByteSpan { start, end }",
    "Value(json) serde_json::Value(json)",
    "DuplicateTreatment FieldMerge MissingRequirement ResolutionSelection Repeated (name)",
    "Severity { 0 Error, 1 Warning, 2 Note }",
    "Label { source_path, span, line, col, message }",
    "DiagnosticRecord { code, severity, source_path, span, line, col, origin, labels, related, correction, message, facts }",
    "Names { spelled }",
    "UseDecl { namespace, path, version, site, typed }",
    "Definition { kind, name, version, documents, texts, names, types, bindings, symbols, plan, slots, imports, profiles, locations, layout, references, annotations, resolution, providers, source_context, document_rule, uses, scope, notes }",
];

/// Structs written field by field, in declaration order.
macro_rules! structs {
    ($($ty:ident { $($field:ident),* $(,)? })*) => {
        $(impl Persist for $ty {
            fn put(&self, w: &mut Writer) {
                let $ty { $($field),* } = self;
                $( Persist::put($field, w); )*
            }
            fn get(r: &mut Reader<'_>) -> Result<Self, Bad> {
                Ok($ty { $( $field: Persist::get(r)? ),* })
            }
        })*

        const STRUCTS: &[&str] = &[$(stringify!($ty { $($field),* })),*];
    };
}

/// Enums written as their variant's tag, then its fields in order.
macro_rules! enums {
    ($($ty:ident { $( $tag:literal $var:ident $( ( $($t:ident),+ ) )? $( { $($f:ident),+ } )? ),+ $(,)? })*) => {
        $(impl Persist for $ty {
            fn put(&self, w: &mut Writer) {
                match self {
                    $( $ty::$var $( ( $($t),+ ) )? $( { $($f),+ } )? => {
                        w.byte($tag);
                        $( $( Persist::put($t, w); )+ )?
                        $( $( Persist::put($f, w); )+ )?
                    } )+
                }
            }
            fn get(r: &mut Reader<'_>) -> Result<Self, Bad> {
                Ok(match r.byte()? {
                    $( $tag => $ty::$var
                        $( ( $( { let $t = Persist::get(r)?; $t } ),+ ) )?
                        $( { $( $f: Persist::get(r)? ),+ } )?, )+
                    _ => return Err(Bad),
                })
            }
        })*

        const ENUMS: &[&str] = &[$(stringify!($ty { $( $tag $var $( ( $($t),+ ) )? $( { $($f),+ } )? ),+ })),*];
    };
}

structs! {
    Site { document, span }
    SlotDecl { name, ty, namespace, description, accumulate, merge_duplicates, duplicates, layers, site }
    ImportDecl { path, project, repeated, namespace, site }
    ProfileDecl { name, extends, default, roots, locations, rules, site }
    MatchRule { kind, text }
    Patterns { star, doublestar, braces }
    LocationsDecl { patterns, allow_empty, site }
    ReferenceDecl { name, target, also_targets, codec, namespace, lookup, qualification, qualify_from, qualifiers, open_world, acyclic, site }
    OpenWorldDecl { system_field, identity_len, system_member, values, site }
    AnnotationDecl { name, ty, required, site }
    QualifierDecl { name, ty, from_field, required, site }
    DocumentRule { first, following, site }
    ResolutionPolicyDecl { resolver, layers, selection, duplicates, missing, site }
    ProviderDecl { id, ttl, command, site }
    SourceContextDecl { mode, fields, site }
    SourceFieldDecl { name, ty, sources, site }
    TypeDecl { name, parameters, kind, site }
    AssetDecl { kind, extensions, base, patterns, digest }
    CodecDecl { output, pattern, captures, namespace }
    CaptureDef { name, ty }
    Range { min, max, above, below }
    StringType { format, format_message, pattern, pattern_message, validator, min_length, min_length_message, max_length, max_length_message, layout, references }
    TextReference { ty, pattern }
    FormatRule { format, width, precision, schemes, spelling, least }
    ValidatorUse { name, version }
    EnumType { members }
    EnumMember { name, description }
    ObjectType { fields, constraints }
    FieldDef { name, ty, description, documented_default, fallback, sensitivity, merge }
    UnionType { variants }
    Variant { discriminator, ty, prefix }
    MapType { key, value }
    TypeCatalog { types, by_name, expanded }
    ExpandedGroup { target, declared, included }
    NodeDecl { name, role, ty, placement, parent_group, profile, fields, children, children_groups, effects, groups, descendants, sequence, value, path_value, cases, otherwise, identity, description, annotations, layout, site }
    LayoutDecl { width, content_width, order }
    NodeAnnotation { name, value }
    DescendantRule { name, min, max, site }
    ChildGroup { kind, members, severity, message }
    SequenceDecl { steps, site }
    SequenceStep { alternatives, min, max, site }
    IdentityDecl { domain, scope, fields, referenced, site }
    ReferencedRule { severity, unless }
    DependentBinding { target, member, choices, codec, site }
    PathValueBinding { field, site }
    CaseRule { property, equals, ty, fields, children, children_groups, site }
    Arity { indexed, rest }
    FieldBinding { name, ty, sources, qualify_from, pending_groups, collision, duplicate_keys, site }
    PendingGroupSource { position, name, kind, site }
    ChildRule { name, min, max, branches, judged, site }
    WhenBranch { condition, min, max, judged }
    Judged { severity, message, single }
    EffectGroup { target, effects, replace, site }
    Scope { name, decl, rules, arity, properties, plans, case_plans, compact, case_compact }
    BindingCatalog { nodes, dispatch, scopes, decl_scopes, root }
    ContextPlan { layout, slots, namespaces }
    EffectSteps { steps, replace }
    ContextRead { field, slot, policy }
    NodePlan { role, scope, children_effects, following_effects, context_reads, deferred, dependent, path_value, declaration }
    ProcessingPlan { context, nodes }
    DeclarationDescriptor { node, domain, identity, identity_fields, policy }
    ContributionDescriptor { node, target }
    SymbolCatalog { declarations, nested, contributions, references }
    ScopeRules { counters, by_name, groups, order, sequence, descendants, conditional, judged }
    ScopeGroup { kind, members, severity, message }
    Occurs { name, min, max }
    OrderRule { first, following }
}

enums! {
    DefinitionKind { 0 MetaSchema, 1 Schema }
    CheckScope { 0 Local, 1 Complete }
    DomainScope { 0 Reading, 1 Document }
    SlotDuplicates { 0 Reject, 1 RejectDifferent, 2 LastWins, 3 Layered }
    MergeDuplicates { 0 Reject, 1 LastWins }
    AccumulateOp { 0 Append, 1 Merge }
    MatchKind { 0 PathSuffix, 1 PathPrefix, 2 FileName }
    Qualification { 0 Explicit, 1 ExplicitOrContext, 2 ImportedOrContext, 3 ExplicitOrSibling }
    SourceContextMode { 0 Initial, 1 Fallback, 2 Fixed }
    Builtin { 0 String, 1 Bool, 2 Integer, 3 Decimal, 4 U64, 5 ValueExpr }
    TypeExpr {
        0 Named(a),
        1 Instantiation(a, b),
        2 Optional(a),
        3 Nullable(a),
        4 List(a),
        5 Map(a, b),
        6 OrderedMap(a, b),
        7 Union(a),
        8 Ref(a),
        9 Foreign(a, b),
    }
    TypeKind {
        0 Builtin(a),
        1 String(a),
        2 Enum(a),
        3 Object(a),
        4 Union(a),
        5 Map(a),
        6 Codec(a),
        7 Asset(a),
        8 RawKdl,
    }
    AssetKind { 0 File, 1 Dir }
    AssetBase { 0 Document, 1 Source }
    TextLayout { 0 Prose, 1 Verbatim }
    TextUnit { 0 Characters, 1 Words }
    StringFormat {
        0 KebabCase, 1 CamelCase, 2 LowerSnake, 3 UpperSnake, 4 Uuid, 5 ZeroPadded, 6 Duration,
        7 ByteSize, 8 Url, 9 HttpMethod, 10 Glob, 11 Regex, 12 Timestamp, 13 Selector,
        14 Date,
    }
    DatePrecision { 0 Year, 1 Month, 2 Day }
    QuantitySpelling { 0 Strict, 1 Free }
    UrlScheme { 0 Http, 1 Https, 2 Mailto, 3 Tel }
    DefaultSpec { 0 Literal(a), 1 Computed { dependencies } }
    Sensitivity { 0 Secret, 1 Reference }
    Constraint {
        0 AllOrNone(a),
        1 Requires { field, required },
        2 Bound { field, range },
        3 AtMostOne(a),
        4 ExactlyOneField(a),
        5 AtLeastOneField(a),
        6 Length { field, min, max },
        7 Warning(a),
        8 Told { constraint, message },
        9 TextLength { field, min, max, unit },
        10 Matches { field, pattern },
        11 Excludes { field, pattern },
        12 When { constraint, any },
        13 Distinct { field },
    }
    GroupKind { 0 ExactlyOne, 1 AtLeastOne }
    Role { 0 Record, 1 Declaration, 2 Contribution, 3 ContextControl, 4 SourceImport, 5 Container }
    Placement { 0 Root, 1 Under(a), 2 RootAndUnder(a) }
    ParentKey { 0 Root, 1 Under(a) }
    LayoutOrder { 0 Declared, 1 Authored }
    BindingCodec { 0 ArgumentTail, 1 FixtureValue, 2 FromKind, 3 FromTypeName }
    FieldSource {
        0 Argument(a),
        1 Args,
        2 Property(a),
        3 Child { name, sources, compact },
        4 Children { name, sources, compact },
        5 Entries { node, key, value },
        6 Expand { target, member },
        7 Context { slot, policy },
        8 Ordinal { key },
        9 Parent { field },
        10 Raw { schema, profile },
    }
    GroupSourceKind { 0 Child, 1 Children }
    Collision { 0 Reject }
    DuplicateKeys { 0 Reject }
    ContextPolicy { 0 Fallback, 1 Fixed }
    Condition { 0 Equals { property, equals }, 1 All(a), 2 Any(a) }
    EffectTarget { 0 Following, 1 Children }
    Effect {
        0 Set { slot, from, layer },
        1 Remove { slot },
        2 RemoveArgs { field },
        3 Clear { namespace },
        4 Handler { name },
    }
    SetFrom { 0 Field(a), 1 Value(a) }
    ChildPlan { 0 Declared { decl, key }, 1 Nested(a), 2 Scalar }
    EffectStep {
        0 Set { slot, from, layer },
        1 Remove { slot },
        2 RemoveArgs { field },
        3 Clear { namespace },
        4 Handler { name },
    }
    DeferredBinding { 0 Reference { field, target, reference }, 1 Contribution }
    ReferencePolicy { 0 ByName }
}
