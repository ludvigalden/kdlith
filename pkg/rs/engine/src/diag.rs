//! Diagnostic construction for definition documents: registered codes,
//! rendered messages, located spans, and duplicate labels.

use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

use kdlith_diagnostic::registry::{CODES, lookup, render};
use kdlith_diagnostic::{ByteSpan, DiagnosticRecord, Label};
use kdlith_model::{SourceId, Untold, Value, words};
use kdlith_parse::Locator;

use crate::bind::{CONCEALED, UNNAMED};
use crate::definition::DefinitionKind;
use crate::names::Names;
use crate::syntax::{ParsedDocument, Scalar, SyntaxNode};

pub(crate) const DUPLICATE_CONSTRUCT: &str = "KDLITH-DLC002";
pub(crate) const ROOT_MISMATCH: &str = "KDLITH-DLC004";
pub(crate) const MALFORMED: &str = "KDLITH-DLC005";
pub(crate) const NOT_INSTALLED: &str = "KDLITH-DLC006";
pub(crate) const TYPE_EXPRESSION: &str = "KDLITH-DLC007";
pub(crate) const DUPLICATE_TYPE: &str = "KDLITH-SCH002";
pub(crate) const CONFLICTING_BINDING: &str = "KDLITH-SCH003";
pub(crate) const DUPLICATE_DECLARATION: &str = "KDLITH-SCH004";
pub(crate) const INVALID_BINDING: &str = "KDLITH-SCH005";
pub(crate) const DUPLICATE_PROPERTY: &str = "KDLITH-SYN003";
pub(crate) const UNRESOLVED_META_SCHEMA: &str = "KDLITH-DLC008";
pub(crate) const UNKNOWN_TYPE: &str = "KDLITH-SCH001";
pub(crate) const UNRESOLVED_SCHEMA: &str = "KDLITH-SCH006";
pub(crate) const NOT_STREAMABLE: &str = "KDLITH-SCH007";
pub(crate) const META_SCHEMA_LITERAL: &str = "KDLITH-DLC009";
pub(crate) const SCHEMA_LITERAL: &str = "KDLITH-SCH008";
pub(crate) const EXPANSION_CYCLE: &str = "KDLITH-SCH009";
pub(crate) const INSTANTIATION_CYCLE: &str = "KDLITH-SCH009";
pub(crate) const DISPATCH_PREFIX: &str = "KDLITH-SCH010";
pub(crate) const INHERITANCE_CYCLE: &str = "KDLITH-SCH012";
pub(crate) const SECOND_DEFAULT: &str = "KDLITH-SCH013";
pub(crate) const ABSENT_UNDER_CASES: &str = "KDLITH-SCH025";
pub(crate) const FALLBACK_IDENTITY: &str = "KDLITH-SCH014";
pub(crate) const EMPTY_NODE_GROUP: &str = "KDLITH-SCH015";
pub(crate) const INVALID_CONDITION_PROPERTY: &str = "KDLITH-SCH016";
pub(crate) const OVERLAPPING_WHEN_BRANCHES: &str = "KDLITH-SCH017";
pub(crate) const EMPTY_WHEN_COMPOSITION: &str = "KDLITH-SCH018";
pub(crate) const FALLBACK_LESS_WHEN_RULE: &str = "KDLITH-SCH019";
pub(crate) const INVALID_FIELD_CHILD_BINDING: &str = "KDLITH-SCH020";
pub(crate) const INVALID_OPEN_WORLD_ARM: &str = "KDLITH-SCH021";
pub(crate) const INVALID_QUALIFY_FROM: &str = "KDLITH-SCH022";
pub(crate) const CASE_SHADOWS_COMMON: &str = "KDLITH-SCH023";
pub(crate) const RESERVED_NAME: &str = "KDLITH-SCH024";
pub(crate) const IMPORT_CYCLE: &str = "KDLITH-IMP002";
pub(crate) const IMPORT_REPEATED: &str = "KDLITH-IMP003";
pub(crate) const LOCATION_UNRESOLVED: &str = "KDLITH-LOC001";
pub(crate) const LOCATION_OUTSIDE_SOURCE: &str = "KDLITH-LOC002";
pub(crate) const SOURCE_UNKNOWN: &str = "KDLITH-LOC003";
pub(crate) const LOCATION_NOT_ADMITTED: &str = "KDLITH-LOC004";
pub(crate) const SOURCE_INVALID: &str = "KDLITH-LOC005";
pub(crate) const SOURCE_NOT_MATERIALISED: &str = "KDLITH-LOC006";
pub(crate) const SOURCE_INTEGRITY: &str = "KDLITH-LOC007";
pub(crate) const ASSET_MISMATCH: &str = "KDLITH-LOC008";
pub(crate) const SOURCE_OVERRIDDEN: &str = "KDLITH-LOC009";
pub(crate) const SOURCE_UNPINNED: &str = "KDLITH-LOC010";
pub(crate) const DOCUMENT_HOME_MISSING: &str = "KDLITH-LOC012";
pub(crate) const USE_UNRESOLVED: &str = "KDLITH-USE001";
pub(crate) const USE_VERSION_MISMATCH: &str = "KDLITH-USE002";
pub(crate) const USE_UNQUALIFIED: &str = "KDLITH-USE003";
pub(crate) const USE_CYCLE: &str = "KDLITH-USE004";
pub(crate) const USE_DIGEST_DRIFT: &str = "KDLITH-USE005";
pub(crate) const USE_NOT_REUSABLE: &str = "KDLITH-USE006";
pub(crate) const RAW_WITH_CHILDREN: &str = "KDLITH-RAW001";
pub(crate) const RAW_UNKNOWN_NAMESPACE: &str = "KDLITH-RAW002";
pub(crate) const RAW_UNAVAILABLE: &str = "KDLITH-RAW003";
pub(crate) const RAW_UNVALIDATED: &str = "KDLITH-RAW004";
pub(crate) const SOURCE_UNREADABLE: &str = "KDLITH-SRC001";
pub(crate) const SOURCE_NOT_UTF8: &str = "KDLITH-SRC002";
pub(crate) const SOURCE_LIMIT: &str = "KDLITH-SRC003";

// Binding codes. A definition is a data document of its meta-schema, so a
// construct the meta-schema rejects gets these codes on every reading path.
pub(crate) const UNKNOWN_NODE: &str = "KDLITH-BND001";
pub(crate) const CARDINALITY: &str = "KDLITH-BND002";
pub(crate) const VALUE_TYPE: &str = "KDLITH-BND003";
pub(crate) const MISSING_FIELD: &str = "KDLITH-BND004";
pub(crate) const UNBOUND_ENTRY: &str = "KDLITH-BND005";
pub(crate) const DUPLICATE_KEY: &str = "KDLITH-BND006";
pub(crate) const UNRESOLVED_PATH_VALUE: &str = "KDLITH-BND015";
pub(crate) const UNKNOWN_MEMBER: &str = "KDLITH-BND008";

/// Where a construct was written: the contributing document's position
/// in the compiler input and the byte span of the node.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Site {
    pub document: usize,
    pub span: ByteSpan,
}

impl Site {
    pub(crate) fn new(document: usize, span: ByteSpan) -> Self {
        Self { document, span }
    }
}

/// The diagnostics of one compilation, in detection order.
pub(crate) struct Diagnostics<'d> {
    documents: &'d [ParsedDocument],
    /// One for each document: a schema may have many errors.
    locators: Vec<Locator<'d>>,
    origin: &'static str,
    records: Vec<DiagnosticRecord>,
    /// Where the first record of each code and message stands, of the first
    /// `indexed` records.
    firsts: HashMap<(String, Option<String>), usize>,
    indexed: usize,
    /// The names [`Self::nearest`] may still compare.
    compare: Cell<usize>,
    notes: Vec<DiagnosticRecord>,
}

impl<'d> Diagnostics<'d> {
    pub(crate) fn new(documents: &'d [ParsedDocument], origin: &'static str) -> Self {
        Self {
            documents,
            locators: (documents.iter())
                .map(|document| Locator::new(document.text()))
                .collect(),
            origin,
            records: Vec::new(),
            firsts: HashMap::new(),
            indexed: 0,
            compare: Cell::new(COMPARED),
            notes: Vec::new(),
        }
    }

    /// The node written at `site`: the last to begin there or before, at
    /// each depth.
    fn written(&self, site: Site) -> Option<&'d SyntaxNode> {
        let mut nodes = self.documents.get(site.document)?.nodes();
        loop {
            let after = nodes.partition_point(|node| node.span.start <= site.span.start);
            let node = nodes.get(after.checked_sub(1)?)?;
            if node.span == site.span {
                return Some(node);
            }
            nodes = &node.children;
        }
    }

    /// The child `kind KEY` of the declaration at `site`, where an error
    /// about that part of it belongs; the declaration where it holds none.
    pub(crate) fn part(&self, site: Site, kind: &str, key: &str) -> Site {
        let node = self.written(site);
        let mut children = node.iter().flat_map(|node| &node.children);
        let part = children.find(|child| child.name == kind && child.names(key));
        part.map_or(site, |part| Site::new(site.document, part.span))
    }

    /// [`Self::part`] of the declaration of the type `name`. A type an
    /// instantiation or an `include` made has parts written elsewhere.
    pub(crate) fn type_part(&self, site: Site, name: &str, kind: &str, key: &str) -> Site {
        match self.written(site) {
            Some(node) if node.names(name) => self.part(site, kind, key),
            _ => site,
        }
    }

    /// The one child `kind` of the declaration of the type `name` at
    /// `site`; the declaration where it holds none, or several.
    pub(crate) fn type_rule(&self, site: Site, name: &str, kind: &str) -> Site {
        let node = self.written(site).filter(|node| node.names(name));
        let children = node.iter().flat_map(|node| &node.children);
        let mut held = children.filter(|child| child.name == kind);
        match (held.next(), held.next()) {
            (Some(rule), None) => Site::new(site.document, rule.span),
            _ => site,
        }
    }

    /// The value that names `parent` as a parent of the node declaration
    /// at `site`.
    pub(crate) fn placed(&self, site: Site, parent: &str) -> Site {
        let named =
            |scalar: &&Scalar| matches!(&scalar.value, Value::String(name) if name == parent);
        let node = self.written(site);
        let props = node.iter().flat_map(|node| &node.props);
        let own = props.filter(|(name, _)| name == "parent");
        let children = node.iter().flat_map(|node| &node.children);
        let listed = children.filter(|child| child.name == "parents");
        let mut values = own
            .map(|(_, scalar)| scalar)
            .chain(listed.flat_map(|child| &child.args));
        let value = values.find(named);
        value.map_or(site, |value| Site::new(site.document, value.span))
    }

    /// The child `at` of the `total`, of the node `kind` where one is
    /// given, that the blocks `block` of the declaration at `site` hold.
    pub(crate) fn nth(
        &self,
        site: Site,
        (block, kind): (&str, Option<&str>),
        (at, total): (usize, usize),
    ) -> Site {
        let node = self.written(site);
        let blocks = node.iter().flat_map(|node| &node.children);
        let held = blocks.filter(|child| child.name == block);
        let held = held.flat_map(|block| &block.children);
        let held: Vec<&SyntaxNode> = held
            .filter(|child| kind.is_none_or(|kind| child.name == kind))
            .collect();
        match held.get(at) {
            Some(part) if held.len() == total => Site::new(site.document, part.span),
            _ => site,
        }
    }

    /// The `otherwise` of the node declaration at `site`.
    pub(crate) fn otherwise(&self, site: Site) -> Site {
        self.nth(site, ("cases", Some("otherwise")), (0, 1))
    }

    pub(crate) fn error(&mut self, code: &'static str, site: Site, values: &[&str]) {
        let record = self.located(self.record(code, values), site);
        self.records.push(record);
    }

    /// As [`nearest_names`], among the `count` names of `admitted`, until
    /// the definition's errors have compared [`COMPARED`] names: each of
    /// thousands of undeclared names would otherwise be held against each
    /// declared one.
    pub(crate) fn nearest<'n>(
        &self,
        given: &str,
        count: usize,
        admitted: impl IntoIterator<Item = &'n str>,
    ) -> Vec<String> {
        let Some(left) = self.compare.get().checked_sub(count) else {
            return Vec::new();
        };
        self.compare.set(left);
        nearest_names(given, admitted)
    }

    /// Whether the error stands already, made elsewhere: `site` is then
    /// noted on it, up to a few.
    pub(crate) fn again(&mut self, code: &'static str, site: Site, values: &[&str]) -> bool {
        const NOTED: usize = 3;
        let wanted = self.record(code, values);
        let document = self.documents.get(site.document);
        for (at, held) in self.records.iter().enumerate().skip(self.indexed) {
            let key = (held.code.clone(), held.message.clone());
            self.firsts.entry(key).or_insert(at);
        }
        self.indexed = self.records.len();
        let Some(at) = self.firsts.get(&(wanted.code, wanted.message)) else {
            return false;
        };
        let held = &mut self.records[*at];
        let Some(document) = document else {
            return true;
        };
        if held.labels.len() <= NOTED {
            let message = if held.labels.len() == NOTED {
                "and in more places, from here on"
            } else {
                "used here too"
            };
            let at = self.locators[site.document].locate(site.span).start;
            let label = Label::new(Some(document.path().to_owned()), site.span, message)
                .with_position(at.line, at.column);
            held.labels.push(label);
        }
        true
    }

    /// A condition with no position in any document.
    pub(crate) fn unsited(&mut self, code: &'static str, values: &[&str]) {
        let record = self.record(code, values);
        self.records.push(record);
    }

    /// An error whose message the detecting layer filled in full
    /// because the registered template cannot phrase the condition
    /// honestly; the record's message wins over the template at
    /// presentation.
    pub(crate) fn error_with_message(&mut self, code: &'static str, site: Site, message: &str) {
        let record = DiagnosticRecord::from_code(code)
            .expect("engine diagnostic codes are registered and never retired")
            .with_message(message)
            .with_origin(self.origin);
        self.records.push(self.located(record, site));
    }

    /// A condition with a secondary label at an earlier site.
    pub(crate) fn labelled(
        &mut self,
        code: &'static str,
        site: Site,
        earlier: Site,
        values: &[&str],
        note: &str,
    ) {
        let mut record = self.located(self.record(code, values), site);
        if let Some(document) = self.documents.get(earlier.document) {
            let at = self.locators[earlier.document].locate(earlier.span).start;
            let label = Label::new(Some(document.path().to_owned()), earlier.span, note)
                .with_position(at.line, at.column);
            record = record.with_label(label);
        }
        self.records.push(record);
    }

    /// A condition with an optional positioned note at another span of
    /// the same document.
    pub(crate) fn noted(
        &mut self,
        code: &'static str,
        site: Site,
        values: &[&str],
        note: Option<(ByteSpan, String)>,
    ) {
        let mut record = self.located(self.record(code, values), site);
        if let (Some((span, message)), Some(document)) = (note, self.documents.get(site.document)) {
            let at = self.locators[site.document].locate(span).start;
            let label = Label::new(Some(document.path().to_owned()), span, message)
                .with_position(at.line, at.column);
            record = record.with_label(label);
        }
        self.records.push(record);
    }

    /// A record another compilation or reading made, sited at `site`
    /// when it carries no source of its own.
    pub(crate) fn adopt(&mut self, record: DiagnosticRecord, site: Site) {
        let record = if record.source_path.is_none() {
            self.located(record, site)
        } else {
            record
        };
        self.records.push(record);
    }

    /// An advisory record another compilation or reading made.
    /// A note already adopted (a used schema read twice) is kept once.
    pub(crate) fn adopt_note(&mut self, record: DiagnosticRecord) {
        if !self.notes.contains(&record) {
            self.notes.push(record);
        }
    }

    pub(crate) fn has_errors(&self) -> bool {
        !self.records.is_empty()
    }

    /// An advisory condition: kept apart from the records, so it never
    /// fails the compilation.
    pub(crate) fn note(&mut self, code: &'static str, site: Site, values: &[&str]) {
        let record = self.located(self.record(code, values), site);
        self.notes.push(record);
    }

    pub(crate) fn take_notes(&mut self) -> Vec<DiagnosticRecord> {
        std::mem::take(&mut self.notes)
    }

    /// The number of diagnostics so far, to tell whether a step added one.
    pub(crate) fn count(&self) -> usize {
        self.records.len()
    }

    pub(crate) fn into_records(self) -> Vec<DiagnosticRecord> {
        self.records
    }

    fn record(&self, code: &'static str, values: &[&str]) -> DiagnosticRecord {
        record(code, values, self.origin)
    }

    fn located(&self, record: DiagnosticRecord, site: Site) -> DiagnosticRecord {
        match self.documents.get(site.document) {
            Some(document) => placed(record, document, &self.locators[site.document], site.span),
            None => record,
        }
    }
}

/// A registered code with its message rendered and its origin set.
pub(crate) fn record(code: &'static str, values: &[&str], origin: &str) -> DiagnosticRecord {
    let record = DiagnosticRecord::from_code(code)
        .expect("engine diagnostic codes are registered and never retired");
    let record = match lookup(code) {
        Some(definition) => record.with_message(render(definition.message_template, values)),
        None => record,
    };
    record.with_origin(origin)
}

/// `record`, telling nothing of what may be the rest of a secret written
/// without quotes: each word of its message that does is withheld, and each
/// note and fact that has one is left out. Every record of a reading that
/// the binder does not make passes here.
///
/// One about a place of `source` that may not be told itself, such as the
/// path of an import, says only what its code says of any.
pub(crate) fn screened(
    mut record: DiagnosticRecord,
    untold: &Untold,
    names: &Names,
    source: Option<SourceId>,
) -> DiagnosticRecord {
    if untold.is_empty() {
        return record;
    }
    let place = source.zip(record.span);
    let strict = place.is_some_and(|(source, span)| untold.touches(source, span.start, span.end));
    let tells = |text: &str| {
        words(text).any(|word| match strict {
            true => untold.tells(word),
            false => tells(word, untold, names),
        })
    };
    record.labels.retain(|label| !tells(&label.message));
    record.facts.retain(|_, fact| !tells(&fact.to_string()));
    let definition = lookup(&record.code).filter(|_| strict);
    if let Some(definition) = definition.filter(|_| record.message.as_deref().is_some_and(tells)) {
        // What a word left out of it would be, the message's own words tell.
        let template = definition.message_template;
        let template = template.strip_suffix(": <reason>").unwrap_or(template);
        let mut message = String::new();
        for (at, part) in template.split('<').enumerate() {
            let said = part.split_once('>').filter(|_| at > 0);
            if said.is_some() {
                message.push_str(CONCEALED);
            }
            message.push_str(said.map_or(part, |(_, after)| after));
        }
        record.message = Some(message);
    } else if let Some(message) = record.message.as_deref().filter(|message| tells(message)) {
        let mut shown: Vec<&str> = Vec::new();
        for part in message.split_inclusive(char::is_whitespace) {
            let whole = part.trim_end();
            let word = whole.trim_matches(['(', ')', ',', ';', ':']);
            if !tells(word) {
                shown.push(part);
                continue;
            }
            // Its place in the text: what opens before it, and follows it.
            let at = whole.find(word).unwrap_or_default();
            let gap = shown.last().is_some_and(|last| *last == " ");
            let before = shown.len().checked_sub(2).and_then(|at| shown.get(at));
            if at == 0 && gap && before.is_some_and(|before| *before == CONCEALED) {
                shown.pop();
                shown.push(&part[word.len()..]);
                continue;
            }
            shown.push(&part[..at]);
            shown.push(CONCEALED);
            shown.push(&part[at + word.len()..]);
        }
        record.message = Some(shown.concat());
    }
    record
}

/// Whether a word of `text` is one a message may not tell.
pub(crate) fn telling(text: &str, untold: &Untold, names: &Names) -> bool {
    words(text).any(|word| tells(word, untold, names))
}

/// Whether `word` of a message tells of what may not be told. A name the
/// schema has does not, and neither does a word the messages are written
/// with.
fn tells(word: &str, untold: &Untold, names: &Names) -> bool {
    static PROSE: LazyLock<HashSet<&str>> = LazyLock::new(|| {
        let templates = CODES.iter().map(|code| code.message_template);
        let texts = templates.chain([CONCEALED, UNNAMED, PHRASES]);
        texts.flat_map(words).collect()
    });
    untold.tells(word) && names.get(word).is_none() && !PROSE.contains(word)
}

/// The words of what the values and notes of such a record say beside what
/// they quote. One left out here is withheld where a secret has it too.
const PHRASES: &str = "in held by as a key of declared only under the namespace not the \
    reference's target type one mean did you another error may have kept declaration out reading \
    mend that first here does not supply it declares no value for spells values kind is codec \
    binds member such choices source project root directory holds no such file neither nor local \
    located leaves document belongs to in memory name with has named sources are registered \
    pattern matches and locations rule allows empty match expands item list an asset admits its \
    end or names without path write uses backslash separate environment variable interpolation \
    malformed syntax kdl defines star doublestar braces which brace alternatives walks back up after \
    segment contribution resolution failed layer policy declare handler context slot";

/// The note on an unknown node whose sibling written above it admits it
/// as a child: without braces, an indented line is still a sibling.
pub(crate) fn sibling_note(sibling: &str, child: &str) -> String {
    format!("the sibling {sibling} above admits {child} as a child — did you mean to nest it there")
}

/// The admitted names nearest to `given`, for a note naming what was
/// probably meant: Unicode-scalar edit distance within 2, ties broken by
/// the sorted name, never the name itself. A name every letter of which
/// would change is no slip of the hand, so `to` is not near `op`.
pub(crate) fn nearest_names<'a>(
    given: &str,
    admitted: impl IntoIterator<Item = &'a str>,
) -> Vec<String> {
    let given: Vec<char> = given.chars().collect();
    let within = given.len().saturating_sub(1);
    let mut found: Vec<(usize, String)> = admitted
        .into_iter()
        .filter_map(|name| {
            let distance = distance(&given, name)?;
            (distance > 0 && distance <= within).then(|| (distance, name.to_owned()))
        })
        .collect();
    found.sort();
    found.dedup_by(|a, b| a.1 == b.1);
    found.into_iter().map(|(_, name)| name).collect()
}

/// The note text naming the nearest admitted names, when any are close.
pub(crate) fn near_miss_note(candidates: &[String]) -> Option<String> {
    match candidates {
        [] => None,
        [one] => Some(format!("did you mean {one}?")),
        many => Some(format!("did you mean one of {}?", many.join(", "))),
    }
}

/// The most declared names compared to those of one reading or definition
/// that name nothing.
pub(crate) const COMPARED: usize = 100_000;

/// The most changes a name may be away and still be near.
const NEAR: usize = 2;

/// The Levenshtein distance of two names over Unicode scalars, when it is
/// at most [`NEAR`]. Only the cells that can stay within it are computed,
/// so the time grows with a name's length, not with its square.
fn distance(a: &[char], b: &str) -> Option<usize> {
    if b.len() + NEAR < a.len() {
        return None;
    }
    let b: Vec<char> = b.chars().take(a.len() + NEAR + 1).collect();
    if a.len().abs_diff(b.len()) > NEAR {
        return None;
    }
    // `row[at]` is the distance of the first `i` letters of `a` to the
    // first `i + at - NEAR` letters of `b`.
    const WIDTH: usize = 2 * NEAR + 1;
    let far = NEAR + 1;
    let mut row = [far; WIDTH];
    for (at, cell) in row.iter_mut().enumerate().skip(NEAR) {
        *cell = at - NEAR;
    }
    for (i, letter) in a.iter().enumerate() {
        let mut next = [far; WIDTH];
        for at in 0..WIDTH {
            let Some(j) = (i + 1 + at).checked_sub(NEAR).filter(|j| *j <= b.len()) else {
                continue;
            };
            let removed = row.get(at + 1).map_or(far, |cell| cell + 1);
            let changed = match j.checked_sub(1) {
                Some(before) => row[at] + usize::from(b[before] != *letter),
                None => far,
            };
            let added = match at.checked_sub(1) {
                Some(before) => next[before] + 1,
                None => far,
            };
            next[at] = removed.min(changed).min(added).min(far);
        }
        if next.iter().all(|cell| *cell >= far) {
            return None;
        }
        row = next;
    }
    let last = row[b.len() + NEAR - a.len()];
    (last <= NEAR).then_some(last)
}

/// A record placed at a span of a parsed document.
pub(crate) fn located(
    record: DiagnosticRecord,
    document: &ParsedDocument,
    span: ByteSpan,
) -> DiagnosticRecord {
    placed(record, document, &Locator::new(document.text()), span)
}

fn placed(
    record: DiagnosticRecord,
    document: &ParsedDocument,
    locator: &Locator<'_>,
    span: ByteSpan,
) -> DiagnosticRecord {
    let start = locator.locate(span).start;
    record
        .with_source(document.path())
        .with_span(span, Some(start.line), Some(start.column))
}

/// Report a key repeated in a keyed collection of a construct, such as
/// two fields of one object: the meta-schema binds these collections with
/// `duplicate-keys reject`, so this is the binding code on every path.
pub(crate) fn duplicate_key(diags: &mut Diagnostics<'_>, sites: (Site, Site), key: &str, of: &str) {
    diags.labelled(
        DUPLICATE_KEY,
        sites.0,
        sites.1,
        &[key, of],
        "first given here",
    );
}

/// Report a declaration made twice: a meta-schema construct, a schema type,
/// or another schema declaration, labelled with the first declaration.
pub(crate) fn duplicate(
    diags: &mut Diagnostics<'_>,
    kind: DefinitionKind,
    sites: (Site, Site),
    what: &str,
    name: &str,
) {
    let subject = format!("{what} {name}");
    let (code, value) = match kind {
        DefinitionKind::MetaSchema => (DUPLICATE_CONSTRUCT, subject.as_str()),
        DefinitionKind::Schema if what == "type" => (DUPLICATE_TYPE, name),
        DefinitionKind::Schema => (DUPLICATE_DECLARATION, subject.as_str()),
    };
    diags.labelled(code, sites.0, sites.1, &[value], "first declared here");
}
