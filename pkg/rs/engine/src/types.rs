//! The TypeCatalog: built-in scalars, declared logical types, and the
//! compiled type expressions that name them.

use std::cmp::Ordering;
use std::collections::BTreeMap;
use std::sync::OnceLock;

use kdlith_diagnostic::Severity;
use kdlith_model::{Entry, FieldMerge, Value};

use crate::diag::Site;
use crate::formats;
use crate::names::{Names, Sym};

/// A type in its catalog; built-ins take the first ids.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct TypeId(pub(crate) u32);

impl TypeId {
    pub fn index(self) -> usize {
        self.0 as usize
    }
}

/// The built-in scalars a type expression names without a declaration.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[non_exhaustive]
pub enum Builtin {
    String,
    Bool,
    Integer,
    Decimal,
    U64,
    /// Any single KDL scalar, checked against the type of its field.
    ValueExpr,
}

impl Builtin {
    pub const ALL: [Builtin; 6] = [
        Builtin::String,
        Builtin::Bool,
        Builtin::Integer,
        Builtin::Decimal,
        Builtin::U64,
        Builtin::ValueExpr,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Builtin::String => "String",
            Builtin::Bool => "Bool",
            Builtin::Integer => "Integer",
            Builtin::Decimal => "Decimal",
            Builtin::U64 => "U64",
            Builtin::ValueExpr => "ValueExpr",
        }
    }
}

/// A compiled type expression. Names stay symbolic; linking checks that
/// each one is declared. An instantiation is the pre-monomorphization
/// form: the monomorphization pass replaces it with the substituted
/// declaration before linking, so none survives a complete compile.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum TypeExpr {
    Named(Sym),
    /// A generic instantiation `T<A, B>`; arguments are themselves type
    /// expressions.
    Instantiation(Sym, Vec<TypeExpr>),
    /// The field may be absent.
    Optional(Box<TypeExpr>),
    /// The field may explicitly hold null.
    Nullable(Box<TypeExpr>),
    List(Box<TypeExpr>),
    Map(Box<TypeExpr>, Box<TypeExpr>),
    /// Unique keys, declaration order retained.
    OrderedMap(Box<TypeExpr>, Box<TypeExpr>),
    Union(Vec<TypeExpr>),
    /// A symbolic reference to a declared entity of the target type.
    Ref(Box<TypeExpr>),
    /// `NAMESPACE.TypeName`: a type another schema declares, reached
    /// through the use whose `as=` is the namespace. Both names are
    /// interned in this definition's names; the type itself lives in
    /// the used schema's own definition and never joins this catalog.
    Foreign(Sym, Sym),
}

impl TypeExpr {
    /// The expression in the definition's own spelling, as diagnostics
    /// and views print it: `optional<list<Name>>`, `map<K, V>`.
    pub fn render(&self, names: &Names) -> String {
        self.render_as(names, true)
    }

    /// The expression as [`render`](Self::render) spells it, with a used
    /// schema's type spelled as that schema's own name for it, without
    /// the namespace: how a processor generated over the used schema's
    /// crate names the type it reads.
    pub fn render_unqualified(&self, names: &Names) -> String {
        self.render_as(names, false)
    }

    fn render_as(&self, names: &Names, qualified: bool) -> String {
        let apply = |head: &str, args: &[&TypeExpr]| {
            let args: Vec<String> = args
                .iter()
                .map(|arg| arg.render_as(names, qualified))
                .collect();
            format!("{head}<{}>", args.join(", "))
        };
        match self {
            TypeExpr::Named(name) => names.resolve(*name).to_owned(),
            TypeExpr::Instantiation(head, args) => {
                apply(names.resolve(*head), &args.iter().collect::<Vec<_>>())
            }
            TypeExpr::Optional(inner) => apply("optional", &[inner]),
            TypeExpr::Nullable(inner) => apply("nullable", &[inner]),
            TypeExpr::List(inner) => apply("list", &[inner]),
            TypeExpr::Ref(inner) => apply("ref", &[inner]),
            TypeExpr::Map(key, value) => apply("map", &[key, value]),
            TypeExpr::OrderedMap(key, value) => apply("ordered-map", &[key, value]),
            TypeExpr::Union(members) => apply("union", &members.iter().collect::<Vec<_>>()),
            TypeExpr::Foreign(namespace, name) if qualified => {
                format!("{}.{}", names.resolve(*namespace), names.resolve(*name))
            }
            TypeExpr::Foreign(_, name) => names.resolve(*name).to_owned(),
        }
    }
}

/// One declared or built-in type.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct TypeDecl {
    pub name: Sym,
    /// The type parameters the declaration names, in order; empty for a
    /// non-generic declaration. A codec may declare them too.
    pub parameters: Vec<Sym>,
    pub kind: TypeKind,
    /// Where it was declared; `None` for a built-in.
    pub site: Option<Site>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum TypeKind {
    Builtin(Builtin),
    String(Box<StringType>),
    Enum(EnumType),
    Object(ObjectType),
    Union(UnionType),
    Map(MapType),
    /// A pattern codec: a string decoder whose output is a declared type.
    Codec(CodecDecl),
    /// A location naming a file or directory that is not a KDL document.
    Asset(AssetDecl),
    /// The built-in `raw-kdl`: the verbatim text of a raw-bound node's
    /// children block, which only a raw binding fills.
    RawKdl,
}

/// The name of the built-in type a raw binding fills.
pub use kdlith_typed::RAW_KDL;

/// An asset type: what the location a field holds must name, and how
/// an unprefixed relative spelling resolves.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct AssetDecl {
    pub kind: AssetKind,
    /// The admitted file-name extensions, without the dot; empty admits
    /// any.
    pub extensions: Vec<String>,
    pub base: AssetBase,
    /// Whether a value may be a pattern; it expands only inside a list.
    pub patterns: bool,
    /// Whether the resolved asset records a content digest.
    pub digest: bool,
}

/// What an asset location must name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum AssetKind {
    File,
    Dir,
}

impl AssetKind {
    pub fn from_name(name: &str) -> Option<Self> {
        match name {
            "file" => Some(AssetKind::File),
            "dir" => Some(AssetKind::Dir),
            _ => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            AssetKind::File => "file",
            AssetKind::Dir => "dir",
        }
    }
}

/// Where an unprefixed relative asset spelling starts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum AssetBase {
    /// The referring document's directory.
    Document,
    /// The root of the referring document's source.
    Source,
}

impl AssetBase {
    pub fn from_name(name: &str) -> Option<Self> {
        match name {
            "document" => Some(AssetBase::Document),
            "source" => Some(AssetBase::Source),
            _ => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            AssetBase::Document => "document",
            AssetBase::Source => "source",
        }
    }
}

/// A pattern codec: one whole-string regular expression, the captures it
/// types, and the output type a decoded value carries.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct CodecDecl {
    /// The logical type a decoded value carries.
    pub output: TypeExpr,
    /// The whole-string match; no automatic trimming.
    pub pattern: String,
    /// One typed named capture group, in declaration order.
    pub captures: Vec<CaptureDef>,
    /// The reference namespace a decoded identity belongs to; metadata
    /// only, consumed when symbol-catalogs lands.
    pub namespace: Option<Sym>,
}

/// One typed capture group of a codec.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct CaptureDef {
    pub name: String,
    pub ty: TypeExpr,
}

/// A patterned string: a whole-string pattern, a built-in format, a
/// registered validator, and a minimum length, each optional.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct StringType {
    pub format: Option<FormatRule>,
    /// What a text the format refuses is reported with.
    pub format_message: Option<String>,
    pub pattern: Option<String>,
    /// What a text the pattern does not match is reported with.
    pub pattern_message: Option<String>,
    pub validator: Option<ValidatorUse>,
    pub min_length: Option<u64>,
    /// What a text that is too short is reported with.
    pub min_length_message: Option<String>,
    pub max_length: Option<u64>,
    /// What a text that is too long is reported with.
    pub max_length_message: Option<String>,
    /// How the type's values are read and formatted; absent keeps every
    /// value exactly as written.
    pub layout: Option<TextLayout>,
    /// The references a value holds inside its text.
    pub references: Vec<TextReference>,
}

/// A reference written inside a text: every match of the pattern is a
/// reference of the named reference type.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct TextReference {
    /// The declared reference type each match is read as.
    pub ty: Sym,
    /// Matched anywhere in the text; its first group, or the whole match
    /// when it has none, is the reference's spelling.
    pub pattern: String,
}

/// How a string type's values are laid out over lines.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum TextLayout {
    /// Paragraphs separated by empty lines: a reading folds each run of
    /// whitespace within a paragraph, line breaks included, to one space,
    /// so a formatter may refill the lines.
    Prose,
    /// Never broken over lines it does not already hold.
    Verbatim,
}

impl TextLayout {
    pub fn from_name(name: &str) -> Option<Self> {
        Some(match name {
            "prose" => TextLayout::Prose,
            "verbatim" => TextLayout::Verbatim,
            _ => return None,
        })
    }

    pub fn name(self) -> &'static str {
        match self {
            TextLayout::Prose => "prose",
            TextLayout::Verbatim => "verbatim",
        }
    }
}

/// `text` as a prose value reads: paragraphs (separated by lines holding
/// only whitespace) joined by one empty line, each paragraph's runs of
/// whitespace folded to one space, leading and trailing whitespace gone.
pub fn fold_prose(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut paragraph = String::new();
    let flush = |paragraph: &mut String, out: &mut String| {
        if !paragraph.is_empty() {
            if !out.is_empty() {
                out.push_str("\n\n");
            }
            out.push_str(paragraph);
            paragraph.clear();
        }
    };
    for line in text.split('\n') {
        let mut words = line.split_whitespace().peekable();
        if words.peek().is_none() {
            flush(&mut paragraph, &mut out);
            continue;
        }
        for word in words {
            if !paragraph.is_empty() {
                paragraph.push(' ');
            }
            paragraph.push_str(word);
        }
    }
    flush(&mut paragraph, &mut out);
    out
}

#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct FormatRule {
    pub format: StringFormat,
    /// The digit count of `zero-padded`; absent for every other format.
    pub width: Option<u64>,
    /// The least precise form a `date` admits; absent means `day`.
    pub precision: Option<DatePrecision>,
    /// The schemes a `url` admits; empty means http and https.
    pub schemes: Vec<UrlScheme>,
    /// The spelling a `duration` or a `byte-size` admits; absent means
    /// `strict`.
    pub spelling: Option<QuantitySpelling>,
    /// The least `duration` or `byte-size` admitted, as the schema writes
    /// it.
    pub least: Option<String>,
}

impl FormatRule {
    /// Whether `text` follows the format under the rule's parameters.
    pub fn matches(&self, text: &str) -> bool {
        match self.parameterized(text) {
            Some(checked) => checked.is_ok(),
            None => self.format.matches(text, self.width),
        }
    }

    /// The rule a value breaks, as [`StringFormat::violation`] names it.
    pub fn violation(&self, text: &str) -> Option<String> {
        match self.parameterized(text) {
            Some(checked) => checked.err(),
            None if self.format.matches(text, self.width) => None,
            None => self
                .format
                .violation(text)
                .or_else(|| self.format.shape(self.width)),
        }
    }

    /// The check of a `duration` or a `byte-size`: how it is written, and
    /// that it is not less than the least admitted.
    fn quantity(&self, text: &str) -> Result<(), String> {
        let spelling = self.spelling.unwrap_or_default();
        let read = |text: &str| match self.format {
            StringFormat::Duration => formats::nanoseconds(text, spelling),
            _ => formats::bytes(text, spelling),
        };
        let held = read(text)?;
        match &self.least {
            Some(least) if read(least).is_ok_and(|least| held < least) => {
                Err(format!("it is less than {least}, the least admitted"))
            }
            _ => Ok(()),
        }
    }

    /// The check of a semantic format whose grammar takes parameters.
    fn parameterized(&self, text: &str) -> Option<Result<(), String>> {
        match self.format {
            StringFormat::Date => Some(formats::date(
                text,
                self.precision.unwrap_or(DatePrecision::Day),
            )),
            StringFormat::Url if !self.schemes.is_empty() => {
                Some(formats::url(text, &self.schemes))
            }
            StringFormat::Duration | StringFormat::ByteSize => Some(self.quantity(text)),
            _ => None,
        }
    }
}

/// How a `duration` or a `byte-size` may be written.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum QuantitySpelling {
    /// The one form of the format's grammar.
    #[default]
    Strict,
    /// The forms people write as well.
    Free,
}

impl QuantitySpelling {
    pub fn from_name(name: &str) -> Option<Self> {
        Some(match name {
            "strict" => QuantitySpelling::Strict,
            "free" => QuantitySpelling::Free,
            _ => return None,
        })
    }

    pub fn name(self) -> &'static str {
        match self {
            QuantitySpelling::Strict => "strict",
            QuantitySpelling::Free => "free",
        }
    }
}

/// The least precise form a `date` admits: each admits the more precise
/// ones too.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum DatePrecision {
    /// `YYYY`, `YYYY-MM` and `YYYY-MM-DD`.
    Year,
    /// `YYYY-MM` and `YYYY-MM-DD`.
    Month,
    /// `YYYY-MM-DD`.
    Day,
}

impl DatePrecision {
    pub fn from_name(name: &str) -> Option<Self> {
        Some(match name {
            "year" => DatePrecision::Year,
            "month" => DatePrecision::Month,
            "day" => DatePrecision::Day,
            _ => return None,
        })
    }

    pub fn name(self) -> &'static str {
        match self {
            DatePrecision::Year => "year",
            DatePrecision::Month => "month",
            DatePrecision::Day => "day",
        }
    }
}

/// A scheme a `url` may admit: those whose grammar the engine checks.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum UrlScheme {
    Http,
    Https,
    Mailto,
    Tel,
}

impl UrlScheme {
    pub fn from_name(name: &str) -> Option<Self> {
        Some(match name {
            "http" => UrlScheme::Http,
            "https" => UrlScheme::Https,
            "mailto" => UrlScheme::Mailto,
            "tel" => UrlScheme::Tel,
            _ => return None,
        })
    }

    pub fn name(self) -> &'static str {
        match self {
            UrlScheme::Http => "http",
            UrlScheme::Https => "https",
            UrlScheme::Mailto => "mailto",
            UrlScheme::Tel => "tel",
        }
    }
}

/// The built-in string formats.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum StringFormat {
    /// Lowercase ASCII words of letters and digits joined by single `-`.
    KebabCase,
    /// A lowercase ASCII letter, then ASCII letters and digits.
    CamelCase,
    /// Lowercase ASCII words of letters and digits joined by single `_`.
    LowerSnake,
    /// Uppercase ASCII words of letters and digits joined by single `_`.
    UpperSnake,
    /// Hex digits grouped 8-4-4-4-12 by `-`, either case.
    Uuid,
    /// Exactly `width` ASCII digits, leading zeros kept.
    ZeroPadded,
    /// `<digits><unit>` groups in descending order of `d h m s ms`.
    Duration,
    /// `<digits>` and one of `B KB MB GB TB KiB MiB GiB TiB`.
    ByteSize,
    /// An absolute URL: `http` or `https`, or the schemes the rule names.
    Url,
    /// An uppercase HTTP request method.
    HttpMethod,
    /// A glob of `*`, `**`, `?`, classes, and alternations.
    Glob,
    /// A regular expression the engine's regex support compiles.
    Regex,
    /// An RFC 3339 date-time with a mandatory offset.
    Timestamp,
    /// A comma list of CSS selectors in the Selectors Level 4 grammar.
    Selector,
    /// A calendar date, as precise as the rule asks.
    Date,
}

impl StringFormat {
    pub fn from_name(name: &str) -> Option<Self> {
        Some(match name {
            "kebab-case" => StringFormat::KebabCase,
            "camel-case" => StringFormat::CamelCase,
            "lower-snake" => StringFormat::LowerSnake,
            "upper-snake" => StringFormat::UpperSnake,
            "uuid" => StringFormat::Uuid,
            "zero-padded" => StringFormat::ZeroPadded,
            "duration" => StringFormat::Duration,
            "byte-size" => StringFormat::ByteSize,
            "url" => StringFormat::Url,
            "http-method" => StringFormat::HttpMethod,
            "glob" => StringFormat::Glob,
            "regex" => StringFormat::Regex,
            "timestamp" => StringFormat::Timestamp,
            "selector" => StringFormat::Selector,
            "date" => StringFormat::Date,
            _ => return None,
        })
    }

    pub fn name(self) -> &'static str {
        match self {
            StringFormat::KebabCase => "kebab-case",
            StringFormat::CamelCase => "camel-case",
            StringFormat::LowerSnake => "lower-snake",
            StringFormat::UpperSnake => "upper-snake",
            StringFormat::Uuid => "uuid",
            StringFormat::ZeroPadded => "zero-padded",
            StringFormat::Duration => "duration",
            StringFormat::ByteSize => "byte-size",
            StringFormat::Url => "url",
            StringFormat::HttpMethod => "http-method",
            StringFormat::Glob => "glob",
            StringFormat::Regex => "regex",
            StringFormat::Timestamp => "timestamp",
            StringFormat::Selector => "selector",
            StringFormat::Date => "date",
        }
    }

    /// Whether `text` follows the format; `width` applies to `zero-padded`.
    pub fn matches(self, text: &str, width: Option<u64>) -> bool {
        match self.semantic_check(text) {
            Some(checked) => checked.is_ok(),
            None => self.matches_lexical(text, width),
        }
    }

    /// The shape a lexical format asks for.
    fn shape(self, width: Option<u64>) -> Option<String> {
        let shape = match self {
            StringFormat::KebabCase => "kebab-case is lowercase words joined by -, as in two-words",
            StringFormat::LowerSnake => {
                "lower-snake is lowercase words joined by _, as in two_words"
            }
            StringFormat::UpperSnake => {
                "upper-snake is uppercase words joined by _, as in TWO_WORDS"
            }
            StringFormat::CamelCase => {
                "camel-case is letters and digits starting in lowercase, as in twoWords"
            }
            StringFormat::Uuid => "a uuid is 32 hexadecimal digits grouped 8-4-4-4-12",
            StringFormat::ZeroPadded => {
                return width.map(|width| format!("zero-padded here is exactly {width} digits"));
            }
            _ => return None,
        };
        Some(shape.to_owned())
    }

    /// The rule a value breaks, for the semantic formats, which name
    /// theirs; `None` for a value that follows the format and for the
    /// lexical formats, whose rule is their shape.
    pub fn violation(self, text: &str) -> Option<String> {
        self.semantic_check(text)?.err()
    }

    /// The result of the grammar check of a semantic format.
    fn semantic_check(self, text: &str) -> Option<Result<(), String>> {
        Some(match self {
            StringFormat::Duration => {
                formats::nanoseconds(text, QuantitySpelling::Strict).map(|_| ())
            }
            StringFormat::ByteSize => formats::bytes(text, QuantitySpelling::Strict).map(|_| ()),
            StringFormat::Url => formats::url(text, &[UrlScheme::Http, UrlScheme::Https]),
            StringFormat::HttpMethod => formats::http_method(text),
            StringFormat::Glob => formats::glob(text),
            StringFormat::Regex => formats::regex(text),
            StringFormat::Timestamp => formats::timestamp(text),
            StringFormat::Selector => formats::selector(text),
            StringFormat::Date => formats::date(text, DatePrecision::Day),
            _ => return None,
        })
    }

    fn matches_lexical(self, text: &str, width: Option<u64>) -> bool {
        match self {
            StringFormat::KebabCase => words(text, '-', |b| b.is_ascii_lowercase()),
            StringFormat::LowerSnake => words(text, '_', |b| b.is_ascii_lowercase()),
            StringFormat::UpperSnake => words(text, '_', |b| b.is_ascii_uppercase()),
            StringFormat::CamelCase => {
                let mut bytes = text.bytes();
                bytes.next().is_some_and(|b| b.is_ascii_lowercase())
                    && bytes.all(|b| b.is_ascii_alphanumeric())
            }
            StringFormat::Uuid => {
                let groups: Vec<&str> = text.split('-').collect();
                groups.len() == 5
                    && groups.iter().zip([8, 4, 4, 4, 12]).all(|(group, len)| {
                        group.len() == len && group.bytes().all(|b| b.is_ascii_hexdigit())
                    })
            }
            StringFormat::ZeroPadded => {
                width.is_some_and(|width| text.len() as u64 == width)
                    && text.bytes().all(|b| b.is_ascii_digit())
            }
            // The semantic formats are checked by `semantic_check`; a new
            // lexical format fails to compile until it has a rule here.
            StringFormat::Duration
            | StringFormat::ByteSize
            | StringFormat::Url
            | StringFormat::HttpMethod
            | StringFormat::Glob
            | StringFormat::Regex
            | StringFormat::Timestamp
            | StringFormat::Selector
            | StringFormat::Date => false,
        }
    }
}

/// Words of letters (in the given case) and digits, starting with a
/// letter, joined by single separators.
fn words(text: &str, separator: char, letter: impl Fn(u8) -> bool) -> bool {
    text.bytes().next().is_some_and(&letter)
        && text
            .split(separator)
            .all(|word| !word.is_empty() && word.bytes().all(|b| letter(b) || b.is_ascii_digit()))
}

/// A registered validator a string type names, with its version.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct ValidatorUse {
    pub name: String,
    pub version: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct EnumType {
    pub members: Vec<EnumMember>,
}

/// An enum member; its description stays as metadata.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct EnumMember {
    pub name: String,
    pub description: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct ObjectType {
    pub fields: Vec<FieldDef>,
    pub constraints: Vec<Constraint>,
}

/// A logical field. `documented_default` is metadata and never fills an
/// absent value; `fallback` does, when it is a literal.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct FieldDef {
    pub name: Sym,
    pub ty: TypeExpr,
    pub description: Option<String>,
    pub documented_default: Option<Value>,
    /// The field's fallback: a literal value the engine applies to an
    /// absent field, or a computed default it never computes — a
    /// descriptor carrying its dependencies for the owning domain
    /// process.
    pub fallback: Option<DefaultSpec>,
    /// Whether the field holds a resolved sensitive value or a locator
    /// for one; metadata that an output policy enforces.
    pub sensitivity: Option<Sensitivity>,
    /// How layered contributions combine the field's values.
    pub merge: Option<FieldMerge>,
}

/// A declared default: a literal value, or a computed descriptor. A
/// computed default is never computed by the processor — computation
/// belongs to the owning domain process — so only the literal variant
/// ever supplies an absent field.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum DefaultSpec {
    /// A literal value, decoded against the field's type at compile time.
    Literal(Value),
    /// A computed default: its dependencies as typed references, preserved
    /// as descriptor data for the owning domain process.
    Computed { dependencies: Vec<String> },
}

impl DefaultSpec {
    /// The literal a default supplies, when it is one. A computed default
    /// supplies nothing; the field stays absent for the domain process to
    /// fill.
    pub fn literal(&self) -> Option<&Value> {
        match self {
            DefaultSpec::Literal(value) => Some(value),
            DefaultSpec::Computed { .. } => None,
        }
    }

    /// The default as the bound value a reader holds: the part's fields
    /// wrapped under the union member its case dispatch selected.
    pub fn to_bound(&self) -> Value {
        match self {
            DefaultSpec::Literal(value) => Value::Map(vec![Entry::new(
                "literal".to_owned(),
                Value::Map(vec![Entry::new("value".to_owned(), value.clone())]),
            )]),
            DefaultSpec::Computed { dependencies } => Value::Map(vec![Entry::new(
                "computed".to_owned(),
                Value::Map(vec![Entry::new(
                    "dependencies".to_owned(),
                    Value::List(
                        dependencies
                            .iter()
                            .map(|dep| Value::String(dep.clone()))
                            .collect(),
                    ),
                )]),
            )]),
        }
    }

    /// The default a bound value spells: a scalar is a literal (the
    /// spelling every pre-computed default used), a single-key map names
    /// the union member a case dispatch selected. `None` spells no
    /// recognizable default and the caller rejects it.
    pub fn from_bound(value: &Value) -> Option<Self> {
        match value {
            Value::Map(entries) => match entries.as_slice() {
                [entry] if entry.key == "literal" => {
                    let Value::Map(inner) = &entry.value else {
                        return None;
                    };
                    let value = inner.iter().find(|field| field.key == "value")?;
                    Some(DefaultSpec::Literal(value.value.clone()))
                }
                [entry] if entry.key == "computed" => {
                    let Value::Map(inner) = &entry.value else {
                        return None;
                    };
                    let dependencies = inner.iter().find(|field| field.key == "dependencies")?;
                    let Value::List(items) = &dependencies.value else {
                        return None;
                    };
                    let mut spelled = Vec::new();
                    for item in items {
                        let Value::String(dep) = item else {
                            return None;
                        };
                        spelled.push(dep.clone());
                    }
                    Some(DefaultSpec::Computed {
                        dependencies: spelled,
                    })
                }
                _ => None,
            },
            Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) => {
                Some(DefaultSpec::Literal(value.clone()))
            }
            _ => None,
        }
    }
}

/// What a sensitive field holds. A type modeling a secret and its
/// locator keeps two separate fields, each tagged.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Sensitivity {
    /// A resolved sensitive value; emitted only when the output policy
    /// explicitly says emit.
    Secret,
    /// An identifier that locates a sensitive value.
    Reference,
}

impl Sensitivity {
    pub fn from_name(name: &str) -> Option<Self> {
        Some(match name {
            "secret" => Sensitivity::Secret,
            "reference" => Sensitivity::Reference,
            _ => return None,
        })
    }

    pub fn name(self) -> &'static str {
        match self {
            Sensitivity::Secret => "secret",
            Sensitivity::Reference => "reference",
        }
    }
}

/// The explicit output policy every serialization and diagnostic surface
/// applies to sensitive fields. The fail-closed default redacts a secret;
/// a reference defaults to emit.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum OutputPolicy {
    Emit,
    Omit,
    Redact,
}

impl OutputPolicy {
    pub fn from_name(name: &str) -> Option<Self> {
        Some(match name {
            "emit" => OutputPolicy::Emit,
            "omit" => OutputPolicy::Omit,
            "redact" => OutputPolicy::Redact,
            _ => return None,
        })
    }

    pub fn name(self) -> &'static str {
        match self {
            OutputPolicy::Emit => "emit",
            OutputPolicy::Omit => "omit",
            OutputPolicy::Redact => "redact",
        }
    }

    /// The policy a sensitivity carries when no explicit policy is set:
    /// redact for a secret (fail closed), emit for a reference.
    pub fn default_for(sensitivity: Sensitivity) -> Self {
        match sensitivity {
            Sensitivity::Secret => OutputPolicy::Redact,
            Sensitivity::Reference => OutputPolicy::Emit,
        }
    }

    /// The value a field's content takes under this policy: the value
    /// itself under emit, a redaction marker under redact, and nothing
    /// under omit.
    pub fn apply(self, value: Value) -> Option<Value> {
        match self {
            OutputPolicy::Emit => Some(value),
            OutputPolicy::Redact => Some(Value::String(kdlith_model::WITHHELD.to_owned())),
            OutputPolicy::Omit => None,
        }
    }
}

/// A declarative object constraint an author states explicitly.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Constraint {
    AllOrNone(Vec<Sym>),
    Requires {
        field: Sym,
        required: Sym,
    },
    /// A range over a numeric field's value; a list field is bounded per
    /// element.
    Bound {
        field: Sym,
        range: Range,
    },
    /// At most one of the listed fields holds a value.
    AtMostOne(Vec<Sym>),
    /// Exactly one of the listed fields holds a value.
    ExactlyOneField(Vec<Sym>),
    /// At least one of the listed fields holds a value.
    AtLeastOneField(Vec<Sym>),
    /// An inclusive bound on how many elements a list field holds.
    Length {
        field: Sym,
        min: Option<u64>,
        max: Option<u64>,
    },
    /// An inclusive bound on how long a field's text is; a list field is
    /// bounded per element.
    TextLength {
        field: Sym,
        min: Option<u64>,
        max: Option<u64>,
        unit: TextUnit,
    },
    /// A pattern the whole text of a field matches; a list field is
    /// judged per element.
    Matches {
        field: Sym,
        pattern: TextPattern,
    },
    /// A pattern found nowhere in the text of a field; a list field is
    /// judged per element.
    Excludes {
        field: Sym,
        pattern: TextPattern,
    },
    /// A list field holds no element twice.
    Distinct {
        field: Sym,
    },
    /// A constraint that applies only while one of the conditions holds:
    /// a field, and the value it then has.
    When {
        constraint: Box<Constraint>,
        any: Vec<(Sym, Value)>,
    },
    /// A constraint whose breach warns and lets the node bind.
    Warning(Box<Constraint>),
    /// A constraint whose breach reports the author's own message.
    Told {
        constraint: Box<Constraint>,
        message: String,
    },
}

/// The ends of a `bound`, each the number as the schema spells it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct Range {
    pub min: Option<String>,
    pub max: Option<String>,
    /// The end the numbers stay above, itself outside.
    pub above: Option<String>,
    /// The end the numbers stay below, itself outside.
    pub below: Option<String>,
}

impl Range {
    /// The ends as a schema writes them, `between` its name and number.
    pub(crate) fn spelled(&self, between: &str) -> String {
        let ends = [
            ("min", &self.min),
            ("above", &self.above),
            ("max", &self.max),
            ("below", &self.below),
        ];
        let ends = ends.iter();
        let ends: Vec<String> = ends
            .filter_map(|(name, end)| Some(format!("{name}{between}{}", end.as_ref()?)))
            .collect();
        ends.join(" ")
    }
}

/// What the length of a text is counted in.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub enum TextUnit {
    /// Unicode scalar values.
    #[default]
    Characters,
    /// Runs of anything but whitespace.
    Words,
}

impl TextUnit {
    pub fn name(self) -> &'static str {
        match self {
            TextUnit::Characters => "characters",
            TextUnit::Words => "words",
        }
    }

    pub(crate) fn count(self, text: &str) -> u64 {
        let count = match self {
            TextUnit::Characters => text.chars().count(),
            TextUnit::Words => text.split_whitespace().count(),
        };
        count as u64
    }
}

/// The pattern of a `matches` or an `excludes`, compiled when a text is
/// first judged by it.
#[derive(Clone, Debug)]
pub struct TextPattern {
    pub(crate) text: String,
    pub(crate) compiled: OnceLock<Option<crate::pattern::Regex>>,
}

impl TextPattern {
    pub(crate) fn new(text: String) -> Self {
        TextPattern {
            text,
            compiled: OnceLock::new(),
        }
    }

    /// The pattern as the schema writes it.
    pub fn as_str(&self) -> &str {
        &self.text
    }

    /// Whether it matches the whole of `text`.
    pub(crate) fn covers(&self, text: &str) -> bool {
        let compiled = || crate::pattern::anchored(&self.text).ok();
        let compiled = self.compiled.get_or_init(compiled);
        compiled.as_ref().is_some_and(|regex| regex.is_match(text))
    }

    /// The first place in `text` it is found.
    pub(crate) fn found<'t>(&self, text: &'t str) -> Option<&'t str> {
        let compiled = || crate::pattern::compile(&self.text).ok();
        let compiled = self.compiled.get_or_init(compiled).as_ref()?;
        Some(compiled.find(text)?.as_str())
    }
}

impl PartialEq for TextPattern {
    fn eq(&self, other: &Self) -> bool {
        self.text == other.text
    }
}

impl Eq for TextPattern {}

impl Constraint {
    /// The fields the constraint judges, in its spelling's order.
    pub fn fields(&self) -> Vec<Sym> {
        match self {
            Constraint::AllOrNone(list)
            | Constraint::AtMostOne(list)
            | Constraint::ExactlyOneField(list)
            | Constraint::AtLeastOneField(list) => list.clone(),
            Constraint::Requires { field, required } => vec![*field, *required],
            Constraint::Bound { field, .. }
            | Constraint::Length { field, .. }
            | Constraint::TextLength { field, .. }
            | Constraint::Matches { field, .. }
            | Constraint::Excludes { field, .. }
            | Constraint::Distinct { field } => vec![*field],
            Constraint::Warning(inner)
            | Constraint::When {
                constraint: inner, ..
            }
            | Constraint::Told {
                constraint: inner, ..
            } => inner.fields(),
        }
    }

    /// The conditions one of which holds where the constraint applies;
    /// none where it always does.
    pub fn conditions(&self) -> &[(Sym, Value)] {
        match self {
            Constraint::When { any, .. } => any,
            Constraint::Warning(inner)
            | Constraint::Told {
                constraint: inner, ..
            } => inner.conditions(),
            _ => &[],
        }
    }

    /// Whether the constraint applies to an object that holds in its
    /// fields what `held` answers.
    pub(crate) fn applies<'v>(&self, held: impl Fn(Sym) -> Option<&'v Value>) -> bool {
        let equal = |held: &Value, equals: &Value| match (held, equals) {
            (Value::Number(held), Value::Number(equals)) => {
                held == equals || crate::bind::bound::compare(held, equals) == Some(Ordering::Equal)
            }
            _ => held == equals,
        };
        let any = self.conditions();
        any.is_empty()
            || (any.iter())
                .any(|(field, equals)| held(*field).is_some_and(|held| equal(held, equals)))
    }

    /// The constraint itself, and the severity its breach reports.
    pub fn severity(&self) -> (&Constraint, Severity) {
        match self {
            Constraint::Warning(inner) => (inner.severity().0, Severity::Warning),
            Constraint::Told { constraint, .. } | Constraint::When { constraint, .. } => {
                constraint.severity()
            }
            own => (own, Severity::Error),
        }
    }

    /// The constraint's name as a schema writes it.
    pub(crate) fn kind(&self) -> &'static str {
        match self {
            Constraint::AllOrNone(_) => "all-or-none",
            Constraint::Requires { .. } => "requires",
            Constraint::Bound { .. } => "bound",
            Constraint::AtMostOne(_) => "at-most-one",
            Constraint::ExactlyOneField(_) => "exactly-one-field",
            Constraint::AtLeastOneField(_) => "at-least-one-field",
            Constraint::Length { .. } => "length",
            Constraint::TextLength { .. } => "text-length",
            Constraint::Matches { .. } => "matches",
            Constraint::Excludes { .. } => "excludes",
            Constraint::Distinct { .. } => "distinct",
            Constraint::Warning(inner)
            | Constraint::When {
                constraint: inner, ..
            }
            | Constraint::Told {
                constraint: inner, ..
            } => inner.kind(),
        }
    }

    /// The author's own message for its breach.
    pub fn message(&self) -> Option<&str> {
        match self {
            Constraint::Warning(inner)
            | Constraint::When {
                constraint: inner, ..
            } => inner.message(),
            Constraint::Told { message, .. } => Some(message),
            _ => None,
        }
    }
}

/// A union discriminated by the node name that spells each variant.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct UnionType {
    pub variants: Vec<Variant>,
}

/// A union variant. The node name that spells a child-bound variant is
/// its discriminator; a value-bound variant is selected by the prefix
/// its text starts with.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Variant {
    pub discriminator: Sym,
    pub ty: TypeExpr,
    /// Selects the variant for a value-bound union when the value's text
    /// starts with it.
    pub prefix: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct MapType {
    pub key: TypeExpr,
    pub value: TypeExpr,
}

/// Every type of one definition: the built-ins, then declarations in
/// contribution order, looked up by interned name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TypeCatalog {
    pub(crate) types: Vec<TypeDecl>,
    pub(crate) by_name: BTreeMap<Sym, TypeId>,
    /// The member groups each declaration's includes spliced in.
    pub(crate) expanded: BTreeMap<TypeId, Vec<ExpandedGroup>>,
}

/// One member group an `include` spliced into a declaration: the
/// provenance its expanded members share — where the group was
/// declared, and where it was included.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct ExpandedGroup {
    /// The declaration whose member group was spliced in.
    pub target: Sym,
    /// Where the target was declared.
    pub declared: Option<Site>,
    /// Where the include was written.
    pub included: Site,
}

impl TypeCatalog {
    pub(crate) fn with_builtins(names: &mut Names) -> Self {
        let mut catalog = Self {
            types: Vec::new(),
            by_name: BTreeMap::new(),
            expanded: BTreeMap::new(),
        };
        for builtin in Builtin::ALL {
            // Built-in names are distinct, so registering one never collides.
            let _ = catalog.push(TypeDecl {
                name: names.intern(builtin.name()),
                parameters: Vec::new(),
                kind: TypeKind::Builtin(builtin),
                site: None,
            });
        }
        let _ = catalog.push(TypeDecl {
            name: names.intern(RAW_KDL),
            parameters: Vec::new(),
            kind: TypeKind::RawKdl,
            site: None,
        });
        catalog
    }

    /// Add a declaration; on a name already taken, returns the earlier
    /// declaration's id and adds nothing.
    pub(crate) fn push(&mut self, decl: TypeDecl) -> Result<TypeId, TypeId> {
        if let Some(earlier) = self.by_name.get(&decl.name) {
            return Err(*earlier);
        }
        let id = TypeId(u32::try_from(self.types.len()).unwrap_or(u32::MAX));
        self.by_name.insert(decl.name, id);
        self.types.push(decl);
        Ok(id)
    }

    pub fn lookup(&self, name: Sym) -> Option<TypeId> {
        self.by_name.get(&name).copied()
    }

    pub fn get(&self, id: TypeId) -> Option<&TypeDecl> {
        self.types.get(id.index())
    }

    /// Take one declaration out, leaving a placeholder that keeps the
    /// name and site; compile passes rewrite the taken declaration while
    /// freely reading and extending the rest of the catalog. Put it back
    /// with [`put_decl`][Self::put_decl].
    pub(crate) fn take_decl(&mut self, id: TypeId) -> Option<TypeDecl> {
        let decl = self.types.get_mut(id.index())?;
        let placeholder = TypeDecl {
            name: decl.name,
            parameters: Vec::new(),
            kind: TypeKind::Builtin(Builtin::ValueExpr),
            site: decl.site,
        };
        Some(std::mem::replace(decl, placeholder))
    }

    /// Return a declaration taken by [`take_decl`][Self::take_decl].
    pub(crate) fn put_decl(&mut self, id: TypeId, decl: TypeDecl) {
        if let Some(slot) = self.types.get_mut(id.index()) {
            *slot = decl;
        }
    }

    /// Record a group an include spliced into `id`, keeping the groups
    /// in the order their includes were written.
    pub(crate) fn record_expansion(&mut self, id: TypeId, group: ExpandedGroup) {
        let groups = self.expanded.entry(id).or_default();
        let written = |g: &ExpandedGroup| (g.included.document, g.included.span.start);
        let at = groups.partition_point(|held| written(held) <= written(&group));
        groups.insert(at, group);
    }

    /// The member groups includes spliced into `id`, in written order;
    /// empty for a declaration that includes nothing.
    pub fn expanded(&self, id: TypeId) -> &[ExpandedGroup] {
        self.expanded.get(&id).map_or(&[], Vec::as_slice)
    }

    /// Every type in id order.
    pub fn iter(&self) -> impl Iterator<Item = (TypeId, &TypeDecl)> {
        self.types
            .iter()
            .enumerate()
            .map(|(at, decl)| (TypeId(u32::try_from(at).unwrap_or(u32::MAX)), decl))
    }

    pub fn len(&self) -> usize {
        self.types.len()
    }

    pub fn is_empty(&self) -> bool {
        self.types.is_empty()
    }
}
