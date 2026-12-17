//! `kdlith-callbacks/1`: the requests the core makes of its host and the
//! answers it reads back, as bytes. Both callback forms carry the same
//! bytes: a synchronous callback receives a request's payload, a
//! pause/resume step hands out the request kind as a varint followed by
//! the payload. Integers are unsigned LEB128 varints, strings are their
//! byte length and their UTF-8 bytes, values are `kdlith-wire/1` values
//! written by their own kind (`49_core_callbacks.md`).

use std::collections::BTreeMap;

use kdlith_core::engine::wire::values::{put_location, put_reference, put_value};
use kdlith_core::engine::{ProviderDecl, ResolutionCall};
use kdlith_core::model::{Reference, ResolvedContribution, Value};
use kdlith_core::runtime::{
    ContextTarget, ContributionPolicy, ContributionRecord, HandlerCall, HandlerEffect, MergeShape,
};
use kdlith_typed::wire::WireSchema;
use kdlith_typed::wire::decode::{Decoder, reference};
use kdlith_typed::wire::format::{Cursor, WireError, put_opt_str, put_str, put_u};

pub(crate) const LOCATE: u32 = 1;
pub(crate) const READ: u32 = 2;
pub(crate) const STAT: u32 = 3;
pub(crate) const LIST: u32 = 4;
pub(crate) const HANDLER: u32 = 5;
pub(crate) const VALUE: u32 = 6;
pub(crate) const CONTRIBUTIONS: u32 = 7;

pub(crate) const ANSWER_OK: i32 = 0;
pub(crate) const ANSWER_NOT_FOUND: i32 = 1;
pub(crate) const ANSWER_ERROR: i32 = 2;
pub(crate) const ANSWER_OUTSIDE: i32 = 3;

/// The host's answer to one request: its status and its bytes.
#[derive(Debug, Default)]
pub(crate) struct Answer {
    pub(crate) status: i32,
    pub(crate) body: Vec<u8>,
}

impl Answer {
    pub(crate) fn error(reason: impl Into<String>) -> Self {
        Self {
            status: ANSWER_ERROR,
            body: reason.into().into_bytes(),
        }
    }

    /// The reason of an error answer, or a description of an
    /// unexpected status.
    pub(crate) fn reason(&self) -> String {
        match self.status {
            ANSWER_ERROR => String::from_utf8_lossy(&self.body).into_owned(),
            ANSWER_NOT_FOUND => "the host found nothing there".to_owned(),
            ANSWER_OUTSIDE => "a link leads out of the host's files".to_owned(),
            other => format!("the host answered status {other}"),
        }
    }
}

/// A payload holding one string: LOCATE, STAT and LIST.
pub(crate) fn path(path: &str) -> Vec<u8> {
    let mut buf = Vec::with_capacity(path.len() + 2);
    put_str(&mut buf, path);
    buf
}

/// READ: the path, then at most how many bytes (`0`: the whole file).
pub(crate) fn read(path: &str, max: u64) -> Vec<u8> {
    let mut buf = self::path(path);
    put_u(&mut buf, max);
    buf
}

/// A string answer (LOCATE).
pub(crate) fn text_answer(body: &[u8]) -> Result<String, WireError> {
    let mut c = Cursor::new(body);
    let text = c.str()?.to_owned();
    finished(&c)?;
    Ok(text)
}

/// STAT's answer: the kind (`1` file, `2` directory, `3` other) and the
/// size plus one (`0`: unknown).
pub(crate) fn stat_answer(body: &[u8]) -> Result<(u8, Option<u64>), WireError> {
    let mut c = Cursor::new(body);
    let kind = c.byte()?;
    let size = c.u()?.checked_sub(1);
    finished(&c)?;
    Ok((kind, size))
}

/// LIST's answer: the count, then each entry's name and kind (`1` file,
/// `2` directory, `3` link, `4` other).
pub(crate) fn list_answer(body: &[u8]) -> Result<Vec<(String, u8)>, WireError> {
    let mut c = Cursor::new(body);
    let count = c.usize()?;
    let mut entries = Vec::with_capacity(count.min(1 << 16));
    for _ in 0..count {
        let name = c.str()?.to_owned();
        entries.push((name, c.byte()?));
    }
    finished(&c)?;
    Ok(entries)
}

fn put_map(buf: &mut Vec<u8>, map: &BTreeMap<String, Value>) {
    put_u(buf, map.len() as u64);
    for (name, value) in map {
        put_str(buf, name);
        put_value(buf, value);
    }
}

/// HANDLER: the handler's name, the node's, the target (`0` following
/// siblings, `1` children), the node's fields and its incoming context,
/// each a count and its (name, value) pairs.
pub(crate) fn handler(call: &HandlerCall<'_>) -> Vec<u8> {
    let mut buf = Vec::with_capacity(64);
    put_str(&mut buf, call.handler);
    put_str(&mut buf, call.node);
    buf.push(match call.target {
        ContextTarget::FollowingSiblings => 0,
        ContextTarget::Children => 1,
        // A target this contract does not name yet reads as children.
        _ => 1,
    });
    put_map(&mut buf, call.fields);
    put_map(&mut buf, call.context);
    buf
}

/// HANDLER's answer: the count of effects, then each: `0` set (slot,
/// value), `1` remove (slot), `2` clear (namespace).
pub(crate) fn handler_answer(body: &[u8]) -> Result<Vec<HandlerEffect>, WireError> {
    let mut c = Cursor::new(body);
    let count = c.usize()?;
    let mut effects = Vec::with_capacity(count.min(1 << 10));
    for _ in 0..count {
        effects.push(match c.byte()? {
            0 => {
                let slot = c.str()?.to_owned();
                HandlerEffect::Set {
                    slot,
                    value: value(&mut c)?,
                }
            }
            1 => HandlerEffect::Remove {
                slot: c.str()?.to_owned(),
            },
            2 => HandlerEffect::Clear {
                namespace: c.str()?.to_owned(),
            },
            other => return Err(WireError::new(format!("unknown handler effect {other}"))),
        });
    }
    finished(&c)?;
    Ok(effects)
}

fn provider(buf: &mut Vec<u8>, provider: &ProviderDecl) {
    put_str(buf, &provider.id);
    match provider.ttl {
        Some(ttl) => {
            buf.push(1);
            put_u(buf, ttl);
        }
        None => buf.push(0),
    }
    put_u(buf, provider.command.len() as u64);
    for argument in &provider.command {
        put_str(buf, argument);
    }
}

/// VALUE: the document, the node's location, the node, the field, the
/// field's type, its sensitivity (`0` none, `1` secret, `2` reference),
/// the dependencies, the providers they name (id, optional ttl,
/// command), and the node's incoming context.
pub(crate) fn value_request(call: &ResolutionCall<'_>) -> Vec<u8> {
    let mut buf = Vec::with_capacity(96);
    put_str(&mut buf, call.source);
    put_location(&mut buf, &call.site);
    put_str(&mut buf, call.node);
    put_str(&mut buf, call.field);
    put_str(&mut buf, call.ty);
    buf.push(match call.sensitivity.map(|s| s.name()) {
        None => 0,
        Some("secret") => 1,
        Some(_) => 2,
    });
    put_u(&mut buf, call.dependencies.len() as u64);
    for dependency in call.dependencies {
        put_str(&mut buf, dependency);
    }
    put_u(&mut buf, call.providers.len() as u64);
    for decl in call.providers {
        provider(&mut buf, decl);
    }
    put_map(&mut buf, call.context);
    buf
}

/// VALUE's answer: one value.
pub(crate) fn value_answer(body: &[u8]) -> Result<Value, WireError> {
    let mut c = Cursor::new(body);
    let value = value(&mut c)?;
    finished(&c)?;
    Ok(value)
}

fn merge_shape(buf: &mut Vec<u8>, shape: &MergeShape) {
    match shape {
        MergeShape::Append => buf.push(1),
        MergeShape::Fields(at) => {
            buf.push(2);
            put_u(buf, *at as u64);
        }
        MergeShape::Keys(inner) => {
            buf.push(3);
            merge_shape(buf, inner);
        }
        // Replace, and any shape this version does not spell.
        _ => buf.push(0),
    }
}

/// CONTRIBUTIONS: the resolver's name; the policy (its layers, its
/// selection, duplicate and missing-target treatments by name, the
/// per-field merges by name, the object shapes); then the records
/// (target reference, value, optional layer, optional scope, origin).
pub(crate) fn contributions(
    name: &str,
    policy: &ContributionPolicy,
    records: &[ContributionRecord],
) -> Vec<u8> {
    let mut buf = Vec::with_capacity(256);
    put_str(&mut buf, name);
    put_u(&mut buf, policy.layers.len() as u64);
    for layer in &policy.layers {
        put_str(&mut buf, layer);
    }
    put_str(&mut buf, policy.selection.name());
    put_str(&mut buf, policy.duplicates.name());
    put_str(&mut buf, policy.missing.name());
    put_u(&mut buf, policy.merges.len() as u64);
    for (field, merge) in &policy.merges {
        put_str(&mut buf, field);
        put_str(&mut buf, merge.name());
    }
    put_u(&mut buf, policy.shapes.len() as u64);
    for shape in &policy.shapes {
        put_u(&mut buf, shape.fields.len() as u64);
        for (field, merge) in &shape.fields {
            put_str(&mut buf, field);
            merge_shape(&mut buf, merge);
        }
    }
    put_u(&mut buf, records.len() as u64);
    for record in records {
        put_reference(&mut buf, &record.target);
        put_value(&mut buf, &record.value);
        put_opt_str(&mut buf, record.layer.as_deref());
        put_opt_str(&mut buf, record.scope.as_deref());
        put_u(&mut buf, u64::from(record.origin.0));
    }
    buf
}

/// CONTRIBUTIONS' answer: the count, then each settled target as a
/// resolution item's payload is written (target reference, value,
/// layers, optional scope).
pub(crate) fn contributions_answer(body: &[u8]) -> Result<Vec<ResolvedContribution>, WireError> {
    let mut c = Cursor::new(body);
    let count = c.usize()?;
    let mut resolved = Vec::with_capacity(count.min(1 << 12));
    for _ in 0..count {
        let target: Reference = reference(&mut c)?;
        let value = value(&mut c)?;
        let mut layers = Vec::new();
        for _ in 0..c.usize()? {
            layers.push(c.str()?.to_owned());
        }
        let scope = c.opt_str()?.map(str::to_owned);
        resolved.push(ResolvedContribution::new(target, value, layers, scope));
    }
    finished(&c)?;
    Ok(resolved)
}

/// One value written by its own kind.
fn value(c: &mut Cursor<'_>) -> Result<Value, WireError> {
    let schema = WireSchema::from_parts(0, Vec::new(), Vec::new());
    Decoder::new(&schema, 0).value(c.value()?)
}

fn finished(c: &Cursor<'_>) -> Result<(), WireError> {
    if c.is_empty() {
        Ok(())
    } else {
        Err(WireError::new("bytes follow the answer"))
    }
}

/// A NEED step's bytes: the request's kind, then its payload.
#[cfg_attr(target_family = "wasm", allow(dead_code))]
pub(crate) fn need(kind: u32, payload: &[u8]) -> Vec<u8> {
    let mut buf = Vec::with_capacity(payload.len() + 1);
    put_u(&mut buf, u64::from(kind));
    buf.extend_from_slice(payload);
    buf
}
