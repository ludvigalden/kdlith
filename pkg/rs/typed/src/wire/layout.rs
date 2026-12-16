//! A compiled definition's `kdlith-wire/1` index tables as bytes: what
//! the core library hands a host (`kdlith_schema_layout`) so a reader
//! that compiles nothing restores the names a field block, an enum
//! member or a union variant stands for. The encoding is part of
//! `kdlith-abi/1` (`context.internal/reference/48_core_abi.md`).

use super::format::{Cursor, WireError, put_opt_str, put_str, put_u};
use super::schema::{
    EntryKind, Layout, NodeEntry, Scalar, Shape, TypeEntry, VariantEntry, WireSchema,
};

/// The layout's magic: `KDLL`.
pub const LAYOUT_MAGIC: [u8; 4] = *b"KDLL";
/// The layout encoding's version.
pub const LAYOUT_VERSION: u16 = 1;

impl WireSchema {
    /// The tables as the layout bytes: the magic, the version (two bytes,
    /// little-endian), the digest (eight bytes, little-endian), then the
    /// types and the nodes, each a count and its entries.
    pub fn to_layout(&self) -> Vec<u8> {
        let mut buf = Vec::with_capacity(256);
        buf.extend_from_slice(&LAYOUT_MAGIC);
        buf.extend_from_slice(&LAYOUT_VERSION.to_le_bytes());
        buf.extend_from_slice(&self.digest.to_le_bytes());
        put_u(&mut buf, self.types.len() as u64);
        for entry in &self.types {
            put_str(&mut buf, &entry.name);
            kind(&mut buf, &entry.kind);
        }
        put_u(&mut buf, self.nodes.len() as u64);
        for node in &self.nodes {
            put_str(&mut buf, &node.name);
            put_u(&mut buf, u64::from(node.ty));
            put_str(&mut buf, &node.type_name);
            match &node.local {
                Some(local) => {
                    buf.push(1);
                    layout(&mut buf, local);
                }
                None => buf.push(0),
            }
        }
        buf
    }

    /// The tables read back from [`WireSchema::to_layout`]'s bytes.
    pub fn from_layout(bytes: &[u8]) -> Result<Self, WireError> {
        if bytes.len() < 14 || bytes[..4] != LAYOUT_MAGIC {
            return Err(WireError::new("not a kdlith schema layout"));
        }
        let version = u16::from_le_bytes([bytes[4], bytes[5]]);
        if version != LAYOUT_VERSION {
            return Err(WireError::new(format!(
                "schema layout version {version} is not {LAYOUT_VERSION}"
            )));
        }
        let mut c = Cursor::new(&bytes[6..]);
        let digest = c.u64_fixed()?;
        let mut types = Vec::new();
        for _ in 0..c.usize()? {
            let name = c.str()?.into();
            types.push(TypeEntry {
                name,
                kind: read_kind(&mut c)?,
            });
        }
        let mut nodes = Vec::new();
        for _ in 0..c.usize()? {
            let name = c.str()?.into();
            let ty = c.u32()?;
            let type_name = c.str()?.into();
            let local = match c.byte()? {
                0 => None,
                _ => Some(read_layout(&mut c)?),
            };
            nodes.push(NodeEntry {
                name,
                ty,
                type_name,
                local,
            });
        }
        if !c.is_empty() {
            return Err(WireError::new("bytes follow the schema layout"));
        }
        Ok(Self::from_parts(digest, types, nodes))
    }
}

fn scalar_code(scalar: Scalar) -> u8 {
    match scalar {
        Scalar::Text => 0,
        Scalar::Bool => 1,
        Scalar::U64 => 2,
        Scalar::Integer => 3,
        Scalar::Decimal => 4,
        Scalar::Any => 5,
        Scalar::Reference => 6,
        Scalar::Asset => 7,
        Scalar::Raw => 8,
    }
}

fn read_scalar(code: u8) -> Result<Scalar, WireError> {
    Ok(match code {
        0 => Scalar::Text,
        1 => Scalar::Bool,
        2 => Scalar::U64,
        3 => Scalar::Integer,
        4 => Scalar::Decimal,
        5 => Scalar::Any,
        6 => Scalar::Reference,
        7 => Scalar::Asset,
        8 => Scalar::Raw,
        other => return Err(WireError::new(format!("unknown scalar {other}"))),
    })
}

fn shape(buf: &mut Vec<u8>, shape: &Shape) {
    match shape {
        Shape::Unknown => buf.push(0),
        Shape::Scalar(scalar) => buf.extend_from_slice(&[1, scalar_code(*scalar)]),
        Shape::Named(ty) => {
            buf.push(2);
            put_u(buf, u64::from(*ty));
        }
        Shape::List(inner) => {
            buf.push(3);
            self::shape(buf, inner);
        }
        Shape::Map(key, value) => {
            buf.push(4);
            self::shape(buf, key);
            self::shape(buf, value);
        }
        Shape::Optional(inner) => {
            buf.push(5);
            self::shape(buf, inner);
        }
        Shape::Nullable(inner) => {
            buf.push(6);
            self::shape(buf, inner);
        }
    }
}

fn read_shape(c: &mut Cursor<'_>) -> Result<Shape, WireError> {
    Ok(match c.byte()? {
        0 => Shape::Unknown,
        1 => Shape::Scalar(read_scalar(c.byte()?)?),
        2 => Shape::Named(c.u32()?),
        3 => Shape::List(Box::new(read_shape(c)?)),
        4 => Shape::Map(Box::new(read_shape(c)?), Box::new(read_shape(c)?)),
        5 => Shape::Optional(Box::new(read_shape(c)?)),
        6 => Shape::Nullable(Box::new(read_shape(c)?)),
        other => return Err(WireError::new(format!("unknown shape {other}"))),
    })
}

fn layout(buf: &mut Vec<u8>, layout: &Layout) {
    put_u(buf, layout.names.len() as u64);
    for (name, field) in layout.names.iter().zip(&layout.shapes) {
        put_str(buf, name);
        shape(buf, field);
    }
}

fn read_layout(c: &mut Cursor<'_>) -> Result<Layout, WireError> {
    let count = c.usize()?;
    let mut names = Vec::with_capacity(count);
    let mut shapes = Vec::with_capacity(count);
    for _ in 0..count {
        names.push(c.str()?.into());
        shapes.push(read_shape(c)?);
    }
    Ok(Layout { names, shapes })
}

fn kind(buf: &mut Vec<u8>, kind: &EntryKind) {
    match kind {
        EntryKind::Scalar(scalar) => buf.extend_from_slice(&[0, scalar_code(*scalar)]),
        EntryKind::Enum(members) => {
            buf.push(1);
            put_u(buf, members.len() as u64);
            for member in members {
                put_str(buf, member);
            }
        }
        EntryKind::Object(fields) => {
            buf.push(2);
            layout(buf, fields);
        }
        EntryKind::Union(variants) => {
            buf.push(3);
            put_u(buf, variants.len() as u64);
            for variant in variants {
                put_str(buf, &variant.discriminator);
                put_opt_str(buf, variant.prefix.as_deref());
                shape(buf, &variant.shape);
            }
        }
        EntryKind::Map(key, value) => {
            buf.push(4);
            shape(buf, key);
            shape(buf, value);
        }
        EntryKind::Codec(output) => {
            buf.push(5);
            shape(buf, output);
        }
        EntryKind::Template => buf.push(6),
    }
}

fn read_kind(c: &mut Cursor<'_>) -> Result<EntryKind, WireError> {
    Ok(match c.byte()? {
        0 => EntryKind::Scalar(read_scalar(c.byte()?)?),
        1 => {
            let count = c.usize()?;
            let mut members = Vec::with_capacity(count);
            for _ in 0..count {
                members.push(c.str()?.into());
            }
            EntryKind::Enum(members)
        }
        2 => EntryKind::Object(read_layout(c)?),
        3 => {
            let count = c.usize()?;
            let mut variants = Vec::with_capacity(count);
            for _ in 0..count {
                variants.push(VariantEntry {
                    discriminator: c.str()?.into(),
                    prefix: c.opt_str()?.map(Into::into),
                    shape: read_shape(c)?,
                });
            }
            EntryKind::Union(variants)
        }
        4 => EntryKind::Map(read_shape(c)?, read_shape(c)?),
        5 => EntryKind::Codec(read_shape(c)?),
        6 => EntryKind::Template,
        other => return Err(WireError::new(format!("unknown type kind {other}"))),
    })
}
