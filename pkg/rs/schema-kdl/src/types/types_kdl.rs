//! Logical types contributed by `types.kdl`: names, type expressions,
//! built-in scalars and formats, and the type declarations themselves.

use kdlith_engine::{
    Decimal, OrderedMap, Shaped, TypeShape, ValueExpr, enum_type, object_type, string_type,
    union_type,
};

use super::DefaultSpec;

string_type! {
    pub struct TypeName;
}

string_type! {
    pub struct NodeName;
}

string_type! {
    pub struct FieldName;
}

string_type! {
    pub struct MemberName;
}

string_type! {
    pub struct ValidatorName;
}

string_type! {
    /// A type-description grammar inside a quoted string.
    pub struct TypeExpression;
}

enum_type! {
    pub enum BuiltinType {
        "String" => String,
        "Bool" => Bool,
        "Integer" => Integer,
        "Decimal" => Decimal,
        "U64" => U64,
        "ValueExpr" => ValueExpr,
        "raw-kdl" => RawKdl,
    }
}

enum_type! {
    pub enum TypeConstructor {
        "optional" => Optional,
        "nullable" => Nullable,
        "list" => List,
        "map" => Map,
        "ordered-map" => OrderedMap,
        "union" => Union,
        "ref" => Ref,
    }
}

enum_type! {
    pub enum StringFormat {
        "kebab-case" => KebabCase,
        "camel-case" => CamelCase,
        "lower-snake" => LowerSnake,
        "upper-snake" => UpperSnake,
        "uuid" => Uuid,
        "zero-padded" => ZeroPadded,
        "duration" => Duration,
        "byte-size" => ByteSize,
        "url" => Url,
        "http-method" => HttpMethod,
        "glob" => Glob,
        "regex" => Regex,
        "timestamp" => Timestamp,
        "selector" => Selector,
        "date" => Date,
    }
}

enum_type! {
    /// The least precise form a `date` format admits; each admits the more
    /// precise ones too.
    pub enum DatePrecision {
        "year" => Year,
        "month" => Month,
        "day" => Day,
    }
}

enum_type! {
    /// How a `duration` or a `byte-size` may be written: the one form of its
    /// grammar, or the forms people write as well.
    pub enum QuantitySpelling {
        "strict" => Strict,
        "free" => Free,
    }
}

enum_type! {
    /// What a broken rule reports: an error rejects the node, a warning
    /// lets it bind.
    pub enum RuleSeverity {
        "error" => Error,
        "warning" => Warning,
    }
}

enum_type! {
    pub enum TextLayout {
        "prose" => Prose,
        "verbatim" => Verbatim,
    }
}

enum_type! {
    /// The sensitivity a logical field may declare; metadata that every
    /// output surface enforces through an explicit policy.
    pub enum Sensitivity {
        "secret" => Secret,
        "reference" => Reference,
    }
}

enum_type! {
    /// How a field declaring merge combines its contributions; the
    /// only policy is union, which appends to the field's list.
    pub enum MergePolicy {
        "union" => Union,
    }
}

union_type! {
    /// A type declaration, discriminated by the declaring node's name.
    pub enum TypeDef {
        "string" => String(StringType),
        "enum" => Enum(EnumType),
        "object" => Object(ObjectType),
        "union" => Union(UnionType),
        "map" => Map(MapType),
        "codec" => Codec(CodecType),
        "asset" => Asset(AssetType),
    }
}

object_type! {
    pub struct TextReference {
        "type" => ty: TypeName,
        "match" => r#match: String,
    }
}

object_type! {
    pub struct StringPattern {
        "regex" => regex: String,
        "message" => message: Option<String>,
    }
}

object_type! {
    pub struct StringLength {
        "characters" => characters: u64,
        "message" => message: Option<String>,
    }
}

object_type! {
    pub struct StringType {
        "name" => name: TypeName,
        "parameters" => parameters: Option<Vec<TypeName>>,
        "format" => format: Option<StringFormat>,
        "width" => width: Option<u64>,
        "precision" => precision: Option<DatePrecision>,
        "schemes" => schemes: Option<String>,
        "spelling" => spelling: Option<QuantitySpelling>,
        "least" => least: Option<String>,
        "format-message" => format_message: Option<String>,
        "references" => references: Option<Vec<TextReference>>,
        "pattern" => pattern: Option<StringPattern>,
        "validator" => validator: Option<ValidatorName>,
        "validator-version" => validator_version: Option<String>,
        "min-length" => min_length: Option<StringLength>,
        "max-length" => max_length: Option<StringLength>,
        "layout" => layout: Option<TextLayout>,
    }
}

impl StringType {
    /// The identity domain its declarations register in.
    pub const DOMAIN: &str = "StringType";
}

object_type! {
    pub struct EnumType {
        "name" => name: TypeName,
        "parameters" => parameters: Option<Vec<TypeName>>,
        "members" => members: OrderedMap<MemberName, EnumMember>,
    }
}

impl EnumType {
    /// The identity domain its declarations register in.
    pub const DOMAIN: &str = "EnumType";
}

object_type! {
    pub struct EnumMember {
        "description" => description: Option<String>,
    }
}

object_type! {
    pub struct ObjectType {
        "name" => name: TypeName,
        "parameters" => parameters: Option<Vec<TypeName>>,
        "fields" => fields: OrderedMap<FieldName, FieldDef>,
        "constraints" => constraints: Vec<Constraint>,
    }
}

impl ObjectType {
    /// The identity domain its declarations register in.
    pub const DOMAIN: &str = "ObjectType";
}

object_type! {
    pub struct FieldDef {
        "type" => ty: TypeExpression,
        "description" => description: Option<String>,
        "documented-default" => documented_default: Option<ValueExpr>,
        "fallback" => fallback: Option<DefaultSpec>,
        "sensitivity" => sensitivity: Option<Sensitivity>,
        "merge" => merge: Option<MergePolicy>,
    }
}

object_type! {
    pub struct UnionType {
        "name" => name: TypeName,
        "parameters" => parameters: Option<Vec<TypeName>>,
        "variants" => variants: OrderedMap<NodeName, Variant>,
    }
}

impl UnionType {
    /// The identity domain its declarations register in.
    pub const DOMAIN: &str = "UnionType";
}

object_type! {
    pub struct Variant {
        "type" => ty: TypeExpression,
        "prefix" => prefix: Option<String>,
    }
}

object_type! {
    pub struct MapType {
        "name" => name: TypeName,
        "parameters" => parameters: Option<Vec<TypeName>>,
        "key-type" => key_type: TypeExpression,
        "value-type" => value_type: TypeExpression,
    }
}

impl MapType {
    /// The identity domain its declarations register in.
    pub const DOMAIN: &str = "MapType";
}

object_type! {
    /// A pattern codec declaration: one whole-string match, the named
    /// captures it types, and the output type a decoded value carries.
    pub struct CodecType {
        "name" => name: TypeName,
        "parameters" => parameters: Option<Vec<TypeName>>,
        "output" => output: TypeExpression,
        "match" => r#match: String,
        "captures" => captures: OrderedMap<MemberName, Capture>,
        "namespace" => namespace: Option<MemberName>,
    }
}

impl CodecType {
    /// The identity domain its declarations register in.
    pub const DOMAIN: &str = "CodecType";
}

object_type! {
    /// The capture's name is the key of the enclosing ordered map.
    pub struct Capture {
        "type" => ty: TypeExpression,
    }
}

object_type! {
    /// An asset declaration: what a location naming a non-KDL file or
    /// directory must name, and where an unprefixed relative spelling starts.
    pub struct AssetType {
        "name" => name: TypeName,
        "kind" => kind: Option<AssetKind>,
        "extensions" => extensions: Option<Vec<String>>,
        "base" => base: Option<AssetBase>,
        "patterns" => patterns: Option<bool>,
        "digest" => digest: Option<bool>,
    }
}

impl AssetType {
    /// The identity domain its declarations register in.
    pub const DOMAIN: &str = "AssetType";
}

enum_type! {
    pub enum AssetKind {
        "file" => File,
        "dir" => Dir,
    }
}

enum_type! {
    pub enum AssetBase {
        "document" => Document,
        "source" => Source,
    }
}

object_type! {
    /// An include directive among a declaring container's like members.
    pub struct IncludeRef {
        "target" => target: TypeName,
    }
}

union_type! {
    pub enum Constraint {
        "all-or-none" => AllOrNone(AllOrNone),
        "requires" => Requires(Requires),
        "bound" => Bound(Bound),
        "at-most-one" => AtMostOne(AtMostOne),
        "exactly-one-field" => ExactlyOneField(ExactlyOneField),
        "at-least-one-field" => AtLeastOneField(AtLeastOneField),
        "length" => Length(Length),
        "text-length" => TextLength(TextLength),
        "matches" => Matches(TextPattern),
        "excludes" => Excludes(TextPattern),
        "distinct" => Distinct(Distinct),
    }
}

object_type! {
    /// When a constraint applies: while `field` holds `equals`.
    pub struct FieldCondition {
        "field" => field: FieldName,
        "equals" => equals: ValueExpr,
    }
}

object_type! {
    pub struct AllOrNone {
        "fields" => fields: Vec<FieldName>,
        "severity" => severity: Option<RuleSeverity>,
        "message" => message: Option<String>,
        "conditions" => conditions: Option<Vec<FieldCondition>>,
    }
}

object_type! {
    pub struct Requires {
        "field" => field: FieldName,
        "other-field" => other_field: FieldName,
        "severity" => severity: Option<RuleSeverity>,
        "message" => message: Option<String>,
        "conditions" => conditions: Option<Vec<FieldCondition>>,
    }
}

object_type! {
    /// A range over a numeric field's value: `min` and `max` are in it, `above`
    /// and `below` are not. A list field is bounded per element.
    pub struct Bound {
        "field" => field: FieldName,
        "min" => min: Option<Decimal>,
        "above" => above: Option<Decimal>,
        "max" => max: Option<Decimal>,
        "below" => below: Option<Decimal>,
        "severity" => severity: Option<RuleSeverity>,
        "message" => message: Option<String>,
        "conditions" => conditions: Option<Vec<FieldCondition>>,
    }
}

object_type! {
    pub struct AtMostOne {
        "fields" => fields: Vec<FieldName>,
        "severity" => severity: Option<RuleSeverity>,
        "message" => message: Option<String>,
        "conditions" => conditions: Option<Vec<FieldCondition>>,
    }
}

object_type! {
    pub struct ExactlyOneField {
        "fields" => fields: Vec<FieldName>,
        "severity" => severity: Option<RuleSeverity>,
        "message" => message: Option<String>,
        "conditions" => conditions: Option<Vec<FieldCondition>>,
    }
}

object_type! {
    pub struct AtLeastOneField {
        "fields" => fields: Vec<FieldName>,
        "severity" => severity: Option<RuleSeverity>,
        "message" => message: Option<String>,
        "conditions" => conditions: Option<Vec<FieldCondition>>,
    }
}

object_type! {
    /// An inclusive bound on how many elements a list field holds; either
    /// end may be absent.
    pub struct Length {
        "field" => field: FieldName,
        "min" => min: Option<u64>,
        "max" => max: Option<u64>,
        "severity" => severity: Option<RuleSeverity>,
        "message" => message: Option<String>,
        "conditions" => conditions: Option<Vec<FieldCondition>>,
    }
}

enum_type! {
    /// What a text is measured in.
    pub enum TextUnit {
        "characters" => Characters,
        "words" => Words,
    }
}

object_type! {
    /// An inclusive bound on how long the text of a field is; a list field is
    /// bounded per element.
    pub struct TextLength {
        "field" => field: FieldName,
        "min" => min: Option<u64>,
        "max" => max: Option<u64>,
        "unit" => unit: Option<TextUnit>,
        "severity" => severity: Option<RuleSeverity>,
        "message" => message: Option<String>,
        "conditions" => conditions: Option<Vec<FieldCondition>>,
    }
}

object_type! {
    /// A pattern the text of a field is judged by, per element of a list:
    /// `matches` asks that it match the whole text, `excludes` that it be
    /// found nowhere in it.
    pub struct TextPattern {
        "field" => field: FieldName,
        "pattern" => pattern: String,
        "severity" => severity: Option<RuleSeverity>,
        "message" => message: Option<String>,
        "conditions" => conditions: Option<Vec<FieldCondition>>,
    }
}

object_type! {
    /// A list field holds no element twice.
    pub struct Distinct {
        "field" => field: FieldName,
        "severity" => severity: Option<RuleSeverity>,
        "message" => message: Option<String>,
        "conditions" => conditions: Option<Vec<FieldCondition>>,
    }
}

/// The shapes of this document's types, in declaration order.
pub(crate) const TYPES: &[TypeShape] = &[
    TypeName::SHAPE,
    NodeName::SHAPE,
    FieldName::SHAPE,
    MemberName::SHAPE,
    ValidatorName::SHAPE,
    TypeExpression::SHAPE,
    BuiltinType::SHAPE,
    TypeConstructor::SHAPE,
    StringFormat::SHAPE,
    DatePrecision::SHAPE,
    QuantitySpelling::SHAPE,
    RuleSeverity::SHAPE,
    TextLayout::SHAPE,
    Sensitivity::SHAPE,
    MergePolicy::SHAPE,
    TypeDef::SHAPE,
    TextReference::SHAPE,
    StringPattern::SHAPE,
    StringLength::SHAPE,
    StringType::SHAPE,
    EnumType::SHAPE,
    EnumMember::SHAPE,
    ObjectType::SHAPE,
    FieldDef::SHAPE,
    UnionType::SHAPE,
    Variant::SHAPE,
    MapType::SHAPE,
    CodecType::SHAPE,
    Capture::SHAPE,
    AssetType::SHAPE,
    AssetKind::SHAPE,
    AssetBase::SHAPE,
    IncludeRef::SHAPE,
    Constraint::SHAPE,
    FieldCondition::SHAPE,
    AllOrNone::SHAPE,
    Requires::SHAPE,
    Bound::SHAPE,
    AtMostOne::SHAPE,
    ExactlyOneField::SHAPE,
    AtLeastOneField::SHAPE,
    Length::SHAPE,
    TextUnit::SHAPE,
    TextLength::SHAPE,
    TextPattern::SHAPE,
    Distinct::SHAPE,
];
