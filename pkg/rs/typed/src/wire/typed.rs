//! Typed decoding from `kdlith-wire/1`, under the engine's `typed-wire`
//! feature: a record's field block read by position, nodes, types,
//! enum members and union variants by index. A generated type's
//! `from_wire` reads its own wire form; a type without one reads the
//! generic value.

use std::borrow::Cow;

use kdlith_model::Value;

use crate::value::{
    Fields, FromFields, FromValue, Mismatch, member_value, object_value, read_fields, text_value,
};
use crate::wire::WireError;
use crate::wire::decode::Decoder;
use crate::wire::format::{Cursor, RawValue, tag};
use crate::wire::schema::WireSchema;

/// A field block: the declared fields by index, absent ones marked,
/// then the fields no declaration names, by name.
#[derive(Debug)]
pub(crate) struct WireFields<'a> {
    pub(crate) schema: &'a WireSchema,
    pub(crate) names: &'a [Box<str>],
    /// The block just after its count: the first field.
    pub(crate) start: Cursor<'a>,
    /// Where the next field in declaration order begins.
    pub(crate) cursor: Cursor<'a>,
    pub(crate) count: usize,
    pub(crate) next: usize,
    pub(crate) taken: Vec<bool>,
    pub(crate) in_order: bool,
}

impl<'a> WireFields<'a> {
    fn is_taken(&self, at: usize) -> bool {
        self.taken.get(at).copied().unwrap_or(false)
    }

    fn mark(&mut self, at: usize) {
        if self.taken.len() < self.count {
            self.taken.resize(self.count, false);
        }
        self.taken[at] = true;
    }

    /// The value of field `name`, `None` when absent. The field in
    /// declaration order is read where it is; one taken out of order,
    /// or one no declaration names, is found by its name.
    pub(crate) fn take(&mut self, name: &str) -> Result<Option<WireValue<'a>>, Mismatch> {
        let next = self.next;
        if next < self.count
            && !self.is_taken(next)
            && *self.names.get(next).map_or("", |n| &**n) == *name
        {
            let raw = self.cursor.value().map_err(malformed)?;
            self.next += 1;
            if !self.in_order {
                self.mark(next);
            }
            return Ok(self.present(raw));
        }
        self.in_order = false;
        // Every field read in order so far is taken.
        for at in 0..self.next {
            if !self.is_taken(at) {
                self.mark(at);
            }
        }
        if let Some(at) = (0..self.count)
            .find(|at| !self.is_taken(*at) && self.names.get(*at).is_some_and(|n| **n == *name))
        {
            let mut seek = self.start;
            for _ in 0..at {
                seek.raw().map_err(malformed)?;
            }
            self.mark(at);
            return Ok(self.present(seek.value().map_err(malformed)?));
        }
        let mut extras = self.extras()?;
        for _ in 0..extras.usize().map_err(malformed)? {
            let key = extras.str().map_err(malformed)?;
            let raw = extras.value().map_err(malformed)?;
            if key == name {
                return Ok(self.present(raw));
            }
        }
        Ok(None)
    }

    fn present(&self, raw: RawValue<'a>) -> Option<WireValue<'a>> {
        (raw.tag != tag::ABSENT).then_some(WireValue {
            raw,
            schema: self.schema,
        })
    }

    /// The block just after its declared fields: the extras' count.
    fn extras(&self) -> Result<Cursor<'a>, Mismatch> {
        if self.in_order && self.next == self.count {
            return Ok(self.cursor);
        }
        let mut seek = self.start;
        for _ in 0..self.count {
            seek.raw().map_err(malformed)?;
        }
        Ok(seek)
    }

    pub(crate) fn finish(self) -> Result<(), Mismatch> {
        // Read in order, every field before the next one is taken and
        // the cursor is where the rest begin.
        let (mut seek, from) = if self.in_order {
            (self.cursor, self.next)
        } else {
            (self.start, 0)
        };
        for at in from..self.count {
            let raw = seek.raw().map_err(malformed)?;
            let taken = !self.in_order && self.is_taken(at);
            if !taken && raw.tag != tag::ABSENT {
                let name = self.names.get(at).map_or("", |n| &**n);
                return Err(Mismatch::new("field is not declared by the processor").within(name));
            }
        }
        // A field no declaration names is never taken by position.
        if seek.usize().map_err(malformed)? > 0 {
            let name = seek.str().map_err(malformed)?;
            return Err(Mismatch::new("field is not declared by the processor").within(name));
        }
        Ok(())
    }
}

pub(crate) fn malformed(error: WireError) -> Mismatch {
    Mismatch::new(format!("the wire form is malformed: {error}"))
}

/// One value of a record's `kdlith-wire/1` form, as a decoder reads it:
/// its tag and payload, and the schema whose indices it uses.
#[derive(Clone, Copy, Debug)]
pub struct WireValue<'a> {
    raw: RawValue<'a>,
    schema: &'a WireSchema,
}

impl<'a> WireValue<'a> {
    fn of(&self, raw: RawValue<'a>) -> Self {
        Self {
            raw,
            schema: self.schema,
        }
    }

    /// The value's tag (see the contract's value tags).
    pub fn tag(&self) -> u8 {
        self.raw.tag
    }

    /// A string's text.
    pub fn text(&self) -> Option<&'a str> {
        (self.raw.tag == tag::STRING)
            .then(|| std::str::from_utf8(self.raw.body).ok())
            .flatten()
    }

    /// A number's spelling.
    pub fn number(&self) -> Option<&'a str> {
        (self.raw.tag == tag::NUMBER)
            .then(|| std::str::from_utf8(self.raw.body).ok())
            .flatten()
    }

    pub fn flag(&self) -> Option<bool> {
        match (self.raw.tag, self.raw.body) {
            (tag::BOOL, [byte]) => Some(*byte != 0),
            _ => None,
        }
    }

    pub fn is_null(&self) -> bool {
        self.raw.tag == tag::NULL
    }

    /// An enum value's member, by its index in declaration order.
    pub fn member(&self) -> Option<usize> {
        if self.raw.tag != tag::ENUM {
            return None;
        }
        let mut c = Cursor::new(self.raw.body);
        c.u().ok()?;
        c.usize().ok()
    }

    /// A union value's variant, by its index in declaration order, and
    /// the variant's own value.
    pub fn variant(&self) -> Option<(usize, WireValue<'a>)> {
        if self.raw.tag != tag::VARIANT {
            return None;
        }
        let mut c = Cursor::new(self.raw.body);
        c.u().ok()?;
        let at = c.usize().ok()?;
        c.byte().ok()?;
        Some((at, self.of(c.value().ok()?)))
    }

    /// An object value's fields, by index.
    pub fn fields(&self) -> Option<Fields<'a>> {
        if self.raw.tag != tag::OBJECT {
            return None;
        }
        let mut c = Cursor::new(self.raw.body);
        let ty = c.u32().ok()?;
        let layout = self.schema.object(ty)?;
        Fields::of_block(c.rest(), layout, self.schema).ok()
    }

    /// A list's elements, in order.
    pub fn items(&self) -> Option<WireSeq<'a>> {
        self.seq(tag::LIST)
    }

    /// A map's entries as key, value, key, value, in order.
    pub fn entries(&self) -> Option<WireSeq<'a>> {
        self.seq(tag::MAP).map(|mut seq| {
            seq.left *= 2;
            seq
        })
    }

    fn seq(&self, expected: u8) -> Option<WireSeq<'a>> {
        if self.raw.tag != expected {
            return None;
        }
        let mut cursor = Cursor::new(self.raw.body);
        let left = cursor.usize().ok()?;
        Some(WireSeq {
            cursor,
            left,
            schema: self.schema,
        })
    }

    /// The value read back into a [`Value`], declared names restored.
    pub fn to_value(&self) -> Result<Value, Mismatch> {
        Decoder::new(self.schema, 0)
            .value(self.raw)
            .map_err(malformed)
    }
}

/// The elements of a list, or the keys and values of a map, in order.
#[derive(Clone, Copy, Debug)]
pub struct WireSeq<'a> {
    cursor: Cursor<'a>,
    left: usize,
    schema: &'a WireSchema,
}

impl<'a> WireSeq<'a> {
    /// How many values are left.
    pub fn remaining(&self) -> usize {
        self.left
    }
}

impl<'a> Iterator for WireSeq<'a> {
    type Item = Result<WireValue<'a>, Mismatch>;

    fn next(&mut self) -> Option<Self::Item> {
        if self.left == 0 {
            return None;
        }
        self.left -= 1;
        Some(
            self.cursor
                .value()
                .map(|raw| WireValue {
                    raw,
                    schema: self.schema,
                })
                .map_err(malformed),
        )
    }
}

/// A string value's text, borrowed from the wire when it is a string
/// there, else read back through its [`Value`].
pub fn text_wire<'a>(value: WireValue<'a>) -> Result<Cow<'a, str>, Mismatch> {
    match value.text() {
        Some(text) => Ok(Cow::Borrowed(text)),
        None => text_value(&value.to_value()?).map(|text| Cow::Owned(text.to_owned())),
    }
}

/// An enum value: the member at its index, else the member its text
/// names.
pub fn member_wire<T: Copy>(value: WireValue<'_>, members: &[(&str, T)]) -> Result<T, Mismatch> {
    match value.member() {
        Some(at) => members
            .get(at)
            .map(|(_, member)| *member)
            .ok_or_else(|| Mismatch::new(format!("member {at} is out of range"))),
        None => member_value(&value.to_value()?, members),
    }
}

/// How a union's variant reads from the wire: its discriminator and
/// the decoder of its type.
pub type VariantRead<T> = (
    &'static str,
    for<'a> fn(WireValue<'a>) -> Result<T, Mismatch>,
);

/// A union value: the variant at its index, read by that variant's
/// decoder, else the variant [`variant_value`] selects from its
/// [`Value`]. `reads` lists the variants in declaration order.
pub fn variant_wire<T: FromValue>(
    value: WireValue<'_>,
    reads: &[VariantRead<T>],
) -> Result<T, Mismatch> {
    let Some((at, inner)) = value.variant() else {
        return T::from_value(&value.to_value()?);
    };
    match reads.get(at) {
        Some((node, read)) => read(inner).map_err(|m| m.within(*node)),
        None => Err(Mismatch::new(format!("variant {at} is out of range"))),
    }
}

/// An object value read by its fields' indices, else by their names.
pub fn object_wire<T: FromFields>(value: WireValue<'_>) -> Result<T, Mismatch> {
    match value.fields() {
        Some(fields) => read_fields(fields),
        None => object_value(&value.to_value()?),
    }
}

/// A map entry read from the wire, a mismatch placed under its key.
pub(crate) fn keyed_wire<K: FromValue, V: FromValue>(
    key: WireValue<'_>,
    value: WireValue<'_>,
) -> Result<(K, V), Mismatch> {
    let read = || Ok((K::from_wire(key)?, V::from_wire(value)?));
    read().map_err(|m: Mismatch| m.within(key_label(key)))
}

/// A map key as a mismatch path names it: its text as written.
pub(crate) fn key_label(key: WireValue<'_>) -> String {
    match key.text() {
        Some(text) => text.to_owned(),
        None => match key.to_value() {
            Ok(Value::Reference(reference)) => reference.written,
            Ok(Value::String(text)) => text,
            _ => String::new(),
        },
    }
}
