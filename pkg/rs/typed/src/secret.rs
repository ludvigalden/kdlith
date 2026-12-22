//! The value of a field its schema declares `sensitivity=secret`.

use std::fmt;

use kdlith_model::Value;
/// What a reading gives in place of a secret it withholds, and what a
/// [`Secret`] writes itself as.
pub use kdlith_model::WITHHELD;

use crate::value::{FromValue, LogicalType, Mismatch};
#[cfg(feature = "typed-wire")]
use crate::wire::typed::WireValue;

/// A `sensitivity=secret` field: its value where the reading hands
/// secrets over, else withheld. A reading withholds them unless asked
/// (`with_output_policy(OutputPolicy::Emit)` on the engine's
/// `ReadOptions`, `ReadOptions::SECRETS` on the core library's). It
/// prints and serializes as [`WITHHELD`] either way, so a record written
/// to a log shows no secret; a document's value spelled just so reads as
/// withheld.
#[derive(Clone, PartialEq, Eq)]
pub struct Secret<T>(Option<T>);

impl<T> Secret<T> {
    /// A secret holding `value`.
    pub const fn new(value: T) -> Self {
        Self(Some(value))
    }

    /// A secret the reading withheld.
    pub const fn withheld() -> Self {
        Self(None)
    }

    pub const fn is_withheld(&self) -> bool {
        self.0.is_none()
    }

    /// The value; `None` where it was withheld.
    pub const fn value(&self) -> Option<&T> {
        self.0.as_ref()
    }

    pub fn into_value(self) -> Option<T> {
        self.0
    }
}

impl<T> fmt::Debug for Secret<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Secret({WITHHELD})")
    }
}

impl<T> fmt::Display for Secret<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(WITHHELD)
    }
}

/// A secret's mismatch, which quotes neither the value nor a key of it.
fn unfit(_: Mismatch) -> Mismatch {
    Mismatch::new("a withheld sensitive value does not fit its type")
}

impl<T: FromValue> FromValue for Secret<T> {
    fn from_value(value: &Value) -> Result<Self, Mismatch> {
        match value {
            Value::String(text) if text == WITHHELD => Ok(Self::withheld()),
            other => T::from_value(other).map(Self::new).map_err(unfit),
        }
    }

    #[cfg(feature = "typed-wire")]
    fn from_wire(value: WireValue<'_>) -> Result<Self, Mismatch> {
        if value.text() == Some(WITHHELD) {
            return Ok(Self::withheld());
        }
        T::from_wire(value).map(Self::new).map_err(unfit)
    }

    /// A required secret is absent only where the reading left it out
    /// (`OutputPolicy::Omit`).
    fn absent() -> Option<Self> {
        Some(Self::withheld())
    }
}

impl<T: LogicalType> LogicalType for Secret<T> {
    fn expression() -> String {
        T::expression()
    }
}

impl<T> serde::Serialize for Secret<T> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(WITHHELD)
    }
}
