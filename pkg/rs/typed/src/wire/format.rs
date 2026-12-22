//! The byte layer of `kdlith-wire/1`: the batch header, item and value
//! tags, unsigned LEB128 integers, length-prefixed strings, and a
//! cursor that reads them back. Nothing here knows a schema.

use std::fmt;

/// The contract this module writes and reads.
pub const CONTRACT: &str = "kdlith-wire/1";

/// The first four bytes of every batch.
pub const MAGIC: [u8; 4] = *b"KDLW";

/// The version a batch header carries for `kdlith-wire/1`.
pub const VERSION: u16 = 1;

/// The fixed size of a batch header, in bytes.
pub const HEADER_LEN: usize = 24;

/// Header flag: values carry their sites.
pub const FLAG_SITES: u16 = 1;
/// Header flag: record and declaration fields carry their origins.
pub const FLAG_ORIGINS: u16 = 1 << 1;
/// Header flag: record and declaration items carry captured context.
pub const FLAG_CONTEXT: u16 = 1 << 2;
/// Header flag: each document item ends with the document's text.
pub const FLAG_TEXTS: u16 = 1 << 3;
/// Header flag: the values within a value carry their sites too.
pub const FLAG_VALUE_SITES: u16 = 1 << 4;

/// Item kinds, the first integer of every item.
pub mod kind {
    pub const DOCUMENT: u64 = 1;
    pub const RECORD: u64 = 2;
    pub const DECLARATION: u64 = 3;
    pub const CONTRIBUTION: u64 = 4;
    pub const IMPORT: u64 = 5;
    pub const PENDING_BINDING: u64 = 6;
    pub const EXPANSION: u64 = 7;
    pub const DIAGNOSTIC: u64 = 8;
    pub const SCOPE_COMPLETE: u64 = 9;
    pub const RESOLUTION: u64 = 10;
    pub const SOURCES: u64 = 11;
    pub const LINK: u64 = 12;
}

/// Value tags, the first byte of every value.
pub mod tag {
    pub const ABSENT: u8 = 0;
    pub const NULL: u8 = 1;
    pub const BOOL: u8 = 2;
    pub const NUMBER: u8 = 3;
    pub const STRING: u8 = 4;
    pub const LIST: u8 = 5;
    pub const MAP: u8 = 6;
    pub const REFERENCE: u8 = 7;
    pub const ASSET: u8 = 8;
    pub const RAW: u8 = 9;
    pub const OBJECT: u8 = 10;
    pub const ENUM: u8 = 11;
    pub const VARIANT: u8 = 12;
    pub const SITE: u8 = 13;
}

/// Why bytes are not `kdlith-wire/1`.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct WireError {
    pub reason: String,
}

impl WireError {
    pub fn new(reason: impl Into<String>) -> Self {
        Self {
            reason: reason.into(),
        }
    }
}

impl fmt::Display for WireError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.reason)
    }
}

impl std::error::Error for WireError {}

/// Append `value` as unsigned LEB128.
#[inline]
pub fn put_u(buf: &mut Vec<u8>, mut value: u64) {
    while value >= 0x80 {
        buf.push((value as u8) | 0x80);
        value >>= 7;
    }
    buf.push(value as u8);
}

/// Append a length-prefixed byte string.
#[inline]
pub fn put_bytes(buf: &mut Vec<u8>, bytes: &[u8]) {
    put_u(buf, bytes.len() as u64);
    buf.extend_from_slice(bytes);
}

#[inline]
pub fn put_str(buf: &mut Vec<u8>, text: &str) {
    put_bytes(buf, text.as_bytes());
}

/// Append an optional string: a presence byte, then the string.
pub fn put_opt_str(buf: &mut Vec<u8>, text: Option<&str>) {
    match text {
        Some(text) => {
            buf.push(1);
            put_str(buf, text);
        }
        None => buf.push(0),
    }
}

/// A scalar value: its tag, its length, its bytes.
#[inline]
pub fn put_scalar(buf: &mut Vec<u8>, tag: u8, bytes: &[u8]) {
    buf.push(tag);
    put_bytes(buf, bytes);
}

/// Open a composite value: its tag and a one-byte length placeholder.
/// [`close`] fixes the length once the payload is written.
#[inline]
pub fn open(buf: &mut Vec<u8>, tag: u8) -> usize {
    buf.push(tag);
    buf.push(0);
    buf.len()
}

/// Close a composite value [`open`] began at `mark`: write its payload
/// length, widening the placeholder when the length needs more than one
/// byte.
#[inline]
pub fn close(buf: &mut Vec<u8>, mark: usize) {
    let len = buf.len() - mark;
    if len < 0x80 {
        buf[mark - 1] = len as u8;
        return;
    }
    let mut head = Vec::with_capacity(10);
    put_u(&mut head, len as u64);
    let extra = head.len() - 1;
    buf.resize(buf.len() + extra, 0);
    buf.copy_within(mark..mark + len, mark + extra);
    buf[mark - 1..mark - 1 + head.len()].copy_from_slice(&head);
}

/// Reads `kdlith-wire/1` primitives from a byte slice, failing closed at
/// the end of the slice or on a malformed integer or string.
#[derive(Clone, Copy, Debug)]
pub struct Cursor<'a> {
    bytes: &'a [u8],
    at: usize,
}

/// One value as written: its tag and its payload bytes.
#[derive(Clone, Copy, Debug)]
pub struct RawValue<'a> {
    pub tag: u8,
    pub body: &'a [u8],
}

impl<'a> Cursor<'a> {
    pub fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, at: 0 }
    }

    /// Whether every byte was read.
    pub fn is_empty(&self) -> bool {
        self.at >= self.bytes.len()
    }

    /// The bytes not yet read.
    pub fn rest(&self) -> &'a [u8] {
        &self.bytes[self.at.min(self.bytes.len())..]
    }

    fn short() -> WireError {
        WireError::new("the bytes end inside a value")
    }

    #[inline]
    pub fn byte(&mut self) -> Result<u8, WireError> {
        let byte = *self.bytes.get(self.at).ok_or_else(Self::short)?;
        self.at += 1;
        Ok(byte)
    }

    /// An unsigned LEB128 integer of at most 64 bits.
    #[inline]
    pub fn u(&mut self) -> Result<u64, WireError> {
        let first = self.byte()?;
        if first < 0x80 {
            return Ok(u64::from(first));
        }
        let mut value = u64::from(first & 0x7f);
        let mut shift = 7;
        loop {
            let byte = self.byte()?;
            if shift > 63 || (shift == 63 && byte > 1) {
                return Err(WireError::new("an integer exceeds 64 bits"));
            }
            value |= u64::from(byte & 0x7f) << shift;
            if byte < 0x80 {
                return Ok(value);
            }
            shift += 7;
        }
    }

    /// An integer that must fit 32 bits.
    #[inline]
    pub fn u32(&mut self) -> Result<u32, WireError> {
        u32::try_from(self.u()?).map_err(|_| WireError::new("an integer exceeds 32 bits"))
    }

    #[inline]
    pub fn usize(&mut self) -> Result<usize, WireError> {
        usize::try_from(self.u()?).map_err(|_| WireError::new("a length exceeds the platform"))
    }

    #[inline]
    pub fn take(&mut self, len: usize) -> Result<&'a [u8], WireError> {
        let end = self.at.checked_add(len).ok_or_else(Self::short)?;
        let bytes = self.bytes.get(self.at..end).ok_or_else(Self::short)?;
        self.at = end;
        Ok(bytes)
    }

    #[inline]
    pub fn bytes(&mut self) -> Result<&'a [u8], WireError> {
        let len = self.usize()?;
        self.take(len)
    }

    #[inline]
    pub fn str(&mut self) -> Result<&'a str, WireError> {
        let bytes = self.bytes()?;
        std::str::from_utf8(bytes).map_err(|_| WireError::new("a string is not UTF-8"))
    }

    pub fn opt_str(&mut self) -> Result<Option<&'a str>, WireError> {
        match self.byte()? {
            0 => Ok(None),
            1 => self.str().map(Some),
            other => Err(WireError::new(format!(
                "presence byte {other} is not 0 or 1"
            ))),
        }
    }

    pub fn flag(&mut self) -> Result<bool, WireError> {
        match self.byte()? {
            0 => Ok(false),
            1 => Ok(true),
            other => Err(WireError::new(format!(
                "presence byte {other} is not 0 or 1"
            ))),
        }
    }

    /// A fixed eight-byte little-endian integer.
    pub fn u64_fixed(&mut self) -> Result<u64, WireError> {
        let bytes = self.take(8)?;
        let mut held = [0; 8];
        held.copy_from_slice(bytes);
        Ok(u64::from_le_bytes(held))
    }

    /// One value as written, its site wrappers included.
    #[inline]
    pub fn raw(&mut self) -> Result<RawValue<'a>, WireError> {
        let tag = self.byte()?;
        let body = self.bytes()?;
        Ok(RawValue { tag, body })
    }

    /// One value with every site wrapper around it removed.
    #[inline]
    pub fn value(&mut self) -> Result<RawValue<'a>, WireError> {
        let mut value = self.raw()?;
        while value.tag == tag::SITE {
            let mut inner = Cursor::new(value.body);
            skip_site(&mut inner)?;
            value = inner.raw()?;
        }
        Ok(value)
    }
}

/// Skip the location a site wrapper begins with.
pub fn skip_site(cursor: &mut Cursor<'_>) -> Result<(), WireError> {
    for _ in 0..7 {
        cursor.u()?;
    }
    Ok(())
}
