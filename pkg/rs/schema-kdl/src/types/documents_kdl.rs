//! Logical types contributed by `documents.kdl`: definition roots,
//! structural document rules, source imports, and the documents
//! surface — profiles, sequences, locations, the symbol catalog, and
//! the descriptor types.

use kdlith_engine::{
    Shaped, TypeShape, ValueExpr, enum_type, object_type, string_type, union_type,
};

use super::{
    FieldName, NamespaceName, NodeName, ProjectionName, RuleSeverity, SlotName, TypeExpression,
    TypeName,
};

string_type! {
    pub struct SchemaName;
}

string_type! {
    pub struct ProfileName;
}

string_type! {
    pub struct ScopeName;
}

string_type! {
    pub struct DomainName;
}

string_type! {
    pub struct ResolverName;
}

string_type! {
    pub struct SecretId;
}

object_type! {
    pub struct SchemaDef {
        "name" => name: SchemaName,
        "version" => version: Option<String>,
    }
}

object_type! {
    pub struct DocumentRule {
        "first" => first: Option<FirstRule>,
        "following" => following: Vec<NodeName>,
    }
}

object_type! {
    pub struct FirstRule {
        "exactly-one" => exactly_one: Vec<NodeName>,
    }
}

object_type! {
    pub struct ExactlyOneGroup {
        "nodes" => nodes: Vec<NodeName>,
        "severity" => severity: Option<RuleSeverity>,
        "message" => message: Option<String>,
    }
}

object_type! {
    pub struct AtLeastOneGroup {
        "nodes" => nodes: Vec<NodeName>,
        "severity" => severity: Option<RuleSeverity>,
        "message" => message: Option<String>,
    }
}

enum_type! {
    pub enum RepeatedImport {
        "reject" => Reject,
        "coalesce" => Coalesce,
        "instantiate" => Instantiate,
    }
}

object_type! {
    pub struct ImportRequest {
        "path" => path: String,
        "project" => project: Option<Vec<ProjectionName>>,
        "repeated" => repeated: RepeatedImport,
        // The imported declarations are reachable through the namespace
        // and not by their unqualified names.
        "namespace" => namespace: Option<NamespaceName>,
    }
}

string_type! {
    pub struct UsePath;
}

object_type! {
    pub struct SchemaUse {
        "path" => path: UsePath,
        "namespace" => namespace: NamespaceName,
        "version" => version: String,
    }
}

object_type! {
    /// A named selection of root types; the invocation selects it by
    /// name, else by the first matching declared rule, else as the
    /// schema's default, never from document content.
    pub struct ProfileDef {
        "name" => name: ProfileName,
        // The profile this one extends: roots and match rules compose with
        // the parent's, and an own locations rule overrides the inherited one.
        "extends" => extends: Option<ProfileName>,
        // Marks the schema's default profile; at most one profile is the
        // default.
        "default" => default: Option<bool>,
        "roots" => roots: Option<RootsRule>,
        "locations" => locations: Option<LocationsRule>,
        "match" => r#match: Option<ProfileMatch>,
    }
}

impl ProfileDef {
    /// The identity domain its declarations register in.
    pub const DOMAIN: &str = "ProfileDef";
}

object_type! {
    pub struct RootsRule {
        "allow" => allow: Vec<TypeName>,
    }
}

object_type! {
    /// The match rules that select a profile from the source path as
    /// the invocation spells it; the first matching rule wins.
    pub struct ProfileMatch {
        "rules" => rules: Vec<MatchRule>,
    }
}

union_type! {
    /// One match rule, discriminated by its node name.
    pub enum MatchRule {
        "path-suffix" => PathSuffix(PathSuffixMatch),
        "path-prefix" => PathPrefix(PathPrefixMatch),
        "file-name" => FileName(FileNameMatch),
    }
}

string_type! {
    /// The text a match rule compares; never empty.
    pub struct MatchText;
}

object_type! {
    /// Matches when the source path ends with the text.
    pub struct PathSuffixMatch {
        "text" => text: MatchText,
    }
}

object_type! {
    /// Matches when the source path starts with the text.
    pub struct PathPrefixMatch {
        "text" => text: MatchText,
    }
}

object_type! {
    /// Matches when the source path's final component, extension
    /// included, equals the text.
    pub struct FileNameMatch {
        "text" => text: MatchText,
    }
}

object_type! {
    /// An occurrence bound over the declaring node's whole subtree,
    /// checked when the declaring scope completes.
    pub struct DescendantRule {
        "name" => name: NodeName,
        "min-occurs" => min_occurs: Option<u64>,
        "max-occurs" => max_occurs: Option<u64>,
    }
}

object_type! {
    /// An ordered sequence the declaring node's immediate children must
    /// match; repetition stays with the step's occurrence bounds.
    pub struct SequenceRule {
        "steps" => steps: Vec<SequenceStep>,
    }
}

object_type! {
    pub struct SequenceStep {
        "name" => name: Option<NodeName>,
        "alternatives" => alternatives: Option<AlternativesRule>,
        "min-occurs" => min_occurs: Option<u64>,
        "max-occurs" => max_occurs: Option<u64>,
        "unbounded" => unbounded: Option<bool>,
    }
}

object_type! {
    pub struct AlternativesRule {
        "nodes" => nodes: Vec<NodeName>,
    }
}

object_type! {
    /// The pattern syntax import locations may use; matches are ordered
    /// by their portable path bytes.
    pub struct LocationsRule {
        "patterns" => patterns: Option<PatternsRule>,
        "allow-empty" => allow_empty: Option<bool>,
    }
}

object_type! {
    /// The pattern syntax a locations rule admits; absent means not
    /// admitted.
    pub struct PatternsRule {
        "star" => star: Option<bool>,
        "doublestar" => doublestar: Option<bool>,
        "braces" => braces: Option<bool>,
    }
}

object_type! {
    /// The identity block of a declaration: the domain its qualified
    /// symbol belongs to and how the symbol composes from bound fields.
    pub struct IdentityBlock {
        "domain" => domain: DomainDecl,
        "compose" => compose: ComposeRule,
        "referenced" => referenced: Option<ReferencedRule>,
    }
}

object_type! {
    pub struct DomainDecl {
        "name" => name: DomainName,
        "scope" => scope: Option<DomainScope>,
    }
}

enum_type! {
    pub enum DomainScope {
        "reading" => Reading,
        "document" => Document,
    }
}

object_type! {
    pub struct ReferencedRule {
        "severity" => severity: Option<RuleSeverity>,
        "unless" => unless: Option<FieldName>,
    }
}

object_type! {
    pub struct ComposeRule {
        "form" => form: ComposeForm,
        "fields" => fields: Vec<FieldName>,
    }
}

enum_type! {
    pub enum ComposeForm {
        "qualified-name" => QualifiedName,
    }
}

object_type! {
    /// A named reference type: its target, codec, lookup domain,
    /// qualification policy, qualifier context slot, and declared
    /// qualifiers.
    pub struct ReferenceDef {
        "name" => name: TypeName,
        "target" => target: TypeName,
        // Further declaration types the reference also resolves to in its
        // lookup domain, whitespace-separated in one string.
        "also-target" => also_target: Option<String>,
        "codec" => codec: Option<TypeName>,
        "lookup" => lookup: Option<DomainName>,
        // How the reference qualifies its target: explicitly in its
        // spelling, explicitly or from context, from imports or
        // context, or explicitly or from a sibling field of the same
        // record.
        "qualification" => qualification: Qualification,
        // The context slot an unqualified reference's qualifier comes from;
        // absent is the `namespace` slot.
        "qualify-from" => qualify_from: Option<SlotName>,
        "qualifiers" => qualifiers: Vec<QualifierRule>,
        "open-world" => open_world: Option<OpenWorldDef>,
        "acyclic" => acyclic: Option<AcyclicRule>,
    }
}

impl ReferenceDef {
    /// The identity domain its declarations register in.
    pub const DOMAIN: &str = "ReferenceDef";
}

object_type! {
    /// The rule that no declaration reaches itself through references of
    /// the type.
    pub struct AcyclicRule {
        "severity" => severity: Option<RuleSeverity>,
    }
}

object_type! {
    /// The open-world arm of a reference type: the member of the
    /// declaration its outermost identity segment names, and the
    /// values that mark that declaration defined upstream,
    /// whitespace-separated in one string.
    pub struct OpenWorldDef {
        "system-member" => system_member: FieldName,
        "values" => values: String,
    }
}

enum_type! {
    pub enum Qualification {
        "explicit" => Explicit,
        "explicit-or-context" => ExplicitOrContext,
        "imported-or-context" => ImportedOrContext,
        "explicit-or-sibling" => ExplicitOrSibling,
    }
}

object_type! {
    pub struct QualifierRule {
        "name" => name: FieldName,
        "type" => ty: Option<TypeExpression>,
        // The record field a sibling-qualified reference takes its
        // qualifying segments from; exactly one of type and from-field.
        "from-field" => from_field: Option<FieldName>,
        // A declared qualifier is required unless it says otherwise.
        "required" => required: Option<bool>,
    }
}

object_type! {
    /// The contribution-resolution policy: the registered resolver and
    /// the descriptors of how it applies contributions across layers.
    pub struct ResolutionPolicyDef {
        "resolver" => resolver: ResolverName,
        "layers" => layers: Option<Vec<String>>,
        "selection" => selection: ResolutionSelection,
        "duplicates" => duplicates: DuplicateTreatment,
        "missing" => missing: MissingRequirement,
    }
}

impl ResolutionPolicyDef {
    /// The identity domain its declarations register in.
    pub const DOMAIN: &str = "ResolutionPolicyDef";
}

enum_type! {
    pub enum ResolutionSelection {
        "replace" => Replace,
        "union" => Union,
    }
}

enum_type! {
    pub enum DuplicateTreatment {
        "reject" => Reject,
        "last-wins" => LastWins,
    }
}

enum_type! {
    pub enum MissingRequirement {
        "reject" => Reject,
        "allow" => Allow,
    }
}

union_type! {
    /// A field's fallback: a literal value that supplies an absent
    /// field, or a computed descriptor the processor never computes.
    pub enum DefaultSpec {
        "literal" => Literal(LiteralDefault),
        "computed" => Computed(ComputedDefault),
    }
}

object_type! {
    pub struct LiteralDefault {
        "value" => value: ValueExpr,
    }
}

object_type! {
    /// A computed default: computation belongs to the owning domain
    /// process, never to the processor.
    pub struct ComputedDefault {
        "dependencies" => dependencies: Vec<String>,
    }
}

object_type! {
    /// A secret provider: descriptor data only, never executed and
    /// never reinterpreted as a shell command string.
    pub struct SecretProvider {
        "id" => id: SecretId,
        "ttl" => ttl: Option<u64>,
        "command" => command: Vec<String>,
    }
}

impl SecretProvider {
    /// The identity domain its declarations register in.
    pub const DOMAIN: &str = "SecretProvider";
}

/// The shapes of this document's types, in declaration order.
pub(crate) const TYPES: &[TypeShape] = &[
    SchemaName::SHAPE,
    ProfileName::SHAPE,
    ScopeName::SHAPE,
    DomainName::SHAPE,
    ResolverName::SHAPE,
    SecretId::SHAPE,
    SchemaDef::SHAPE,
    DocumentRule::SHAPE,
    FirstRule::SHAPE,
    ExactlyOneGroup::SHAPE,
    AtLeastOneGroup::SHAPE,
    RepeatedImport::SHAPE,
    ImportRequest::SHAPE,
    UsePath::SHAPE,
    SchemaUse::SHAPE,
    ProfileDef::SHAPE,
    RootsRule::SHAPE,
    ProfileMatch::SHAPE,
    MatchRule::SHAPE,
    MatchText::SHAPE,
    PathSuffixMatch::SHAPE,
    PathPrefixMatch::SHAPE,
    FileNameMatch::SHAPE,
    DescendantRule::SHAPE,
    SequenceRule::SHAPE,
    SequenceStep::SHAPE,
    AlternativesRule::SHAPE,
    LocationsRule::SHAPE,
    PatternsRule::SHAPE,
    IdentityBlock::SHAPE,
    DomainDecl::SHAPE,
    DomainScope::SHAPE,
    ReferencedRule::SHAPE,
    ComposeRule::SHAPE,
    ComposeForm::SHAPE,
    ReferenceDef::SHAPE,
    AcyclicRule::SHAPE,
    OpenWorldDef::SHAPE,
    Qualification::SHAPE,
    QualifierRule::SHAPE,
    ResolutionPolicyDef::SHAPE,
    ResolutionSelection::SHAPE,
    DuplicateTreatment::SHAPE,
    MissingRequirement::SHAPE,
    DefaultSpec::SHAPE,
    LiteralDefault::SHAPE,
    ComputedDefault::SHAPE,
    SecretProvider::SHAPE,
];
