//! A raw subtree read into a typed field: the verbatim text of a
//! raw-bound node's children block, where it sits in its host document,
//! and the used schema that validated it when a reading did.

use std::sync::Arc;

use kdlith_diagnostic::{ByteSpan, DiagnosticRecord, Label};
use kdlith_model::{Span, Value};
use serde::Serialize;

use super::origin::Origin;
use super::value::{FromValue, LogicalType, Mismatch};
use crate::data::{Source, SourceHome};
use crate::types::RAW_KDL;

/// The verbatim KDL of a raw-bound node's children block, between its
/// braces; the host's own definition does not bind it.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct RawKdl {
    /// The block's text, byte for byte, without its braces.
    pub text: Arc<str>,
    /// Where the text sits in the host document.
    pub span: Span,
    /// The host document as the reading showed it, and the namespace of
    /// the use the binding names (`None` when it names none).
    pub origin: Origin,
    /// The used schema that validated the text, when a reading did.
    pub schema: Option<RawSchema>,
}

/// The used schema a validating reading read a raw subtree with.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[non_exhaustive]
pub struct RawSchema {
    /// The use namespace the binding names.
    pub namespace: String,
    /// The used definition's schema name and version.
    pub schema: String,
    pub version: String,
    /// The profile the subtree was read under.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub profile: Option<String>,
    /// The used definition's digest, as `vet schema` prints it.
    pub digest: String,
}

impl RawKdl {
    /// The text as an in-memory document for a foreign reader: shown as
    /// the host document, anchored at `home` when the host has a place,
    /// so its imports resolve from the host's directory.
    pub fn source(&self, home: Option<SourceHome>) -> Source {
        let source = Source::new(self.origin.path.clone(), &*self.text);
        match home {
            Some(home) => source.at(home),
            None => source,
        }
    }

    /// A record a reader of [`RawKdl::source`] produced, moved to host
    /// coordinates: the record and each of its labels that name the host
    /// document shift by the text's start. Records of other documents
    /// stay as they are.
    pub fn rebase(&self, mut record: DiagnosticRecord) -> DiagnosticRecord {
        let path = self.origin.path.as_str();
        if record.source_path.as_deref() == Some(path) {
            record.span = record.span.map(|span| self.shift(span));
            if let Some(line) = record.line {
                let (line, col) = self.position(line, record.col.unwrap_or(1));
                record.line = Some(line);
                record.col = record.col.map(|_| col);
            }
        }
        for label in &mut record.labels {
            if label.source_path.as_deref() == Some(path) {
                self.rebase_label(label);
            }
        }
        record
    }

    fn rebase_label(&self, label: &mut Label) {
        label.span = self.shift(label.span);
        if let Some(line) = label.line {
            let (line, col) = self.position(line, label.col.unwrap_or(1));
            label.line = Some(line);
            label.col = label.col.map(|_| col);
        }
    }

    fn shift(&self, span: ByteSpan) -> ByteSpan {
        let base = self.span.start.offset;
        ByteSpan::new(
            span.start.saturating_add(base),
            span.end.saturating_add(base),
        )
    }

    /// A 1-based line and column of the text, in the host: the first
    /// line continues the host's line after the `{`; later lines start
    /// at host line starts.
    fn position(&self, line: u32, col: u32) -> (u32, u32) {
        let base = self.span.start;
        if line <= 1 {
            (base.line, base.column.saturating_add(col).saturating_sub(1))
        } else {
            (base.line.saturating_add(line - 1), col)
        }
    }
}

impl FromValue for RawKdl {
    fn from_value(value: &Value) -> Result<Self, Mismatch> {
        match value {
            Value::Raw(raw) => Ok(Self {
                text: Arc::clone(&raw.text),
                span: raw.span,
                origin: Origin {
                    path: raw.document().to_owned(),
                    namespace: raw.schema.clone(),
                },
                schema: raw.schema.as_ref().zip(raw.validated.as_ref()).map(
                    |(namespace, validated)| RawSchema {
                        namespace: namespace.clone(),
                        schema: validated.schema.clone(),
                        version: validated.version.clone(),
                        profile: raw.profile.clone(),
                        digest: validated.digest.clone(),
                    },
                ),
            }),
            other => Err(Mismatch::expected("raw KDL", other)),
        }
    }
}

impl LogicalType for RawKdl {
    fn expression() -> String {
        RAW_KDL.to_owned()
    }
}

impl Serialize for RawKdl {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeMap;
        let mut map = serializer.serialize_map(None)?;
        map.serialize_entry("text", &*self.text)?;
        map.serialize_entry("span", &self.span)?;
        if let Some(schema) = &self.schema {
            map.serialize_entry("schema", schema)?;
        }
        map.end()
    }
}
