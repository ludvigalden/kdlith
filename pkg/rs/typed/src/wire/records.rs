//! Typing the records and declarations of `kdlith-wire/1` batches
//! through a processor's handlers, by position: what the engine's
//! `TypedReader::decode_wire` and a shared-backend reader both run.

use kdlith_diagnostic::{ByteSpan, DiagnosticRecord};
use kdlith_model::{Identity, Location, NodeId};

use super::StreamError;
use super::decode::{Batch, RecordHead};
use super::format::kind;
use super::schema::WireSchema;
use crate::roles::Role;
use crate::shape::{Declarations, Handler};
use crate::value::Fields;

/// One record or declaration typed from `kdlith-wire/1` batches.
#[derive(Debug)]
#[non_exhaustive]
pub struct WireRecord<'r, T> {
    /// The node the item was bound from.
    pub node: NodeId,
    /// The declared node that bound it.
    pub node_name: &'r str,
    /// Its type: the node's name for a node-local type.
    pub type_name: &'r str,
    /// The identity a declaration registers; `None` for a record.
    pub identity: Option<Identity>,
    pub span: ByteSpan,
    pub site: Option<Location>,
    pub parent: Option<NodeId>,
    /// The typed value, or the `KDLITH-GEN003` mismatch that kept the
    /// item from one.
    pub value: Result<T, Box<DiagnosticRecord>>,
}

/// A node's handler as it was found, with the type it was found for.
type NodeHandler<T> = (u32, Option<&'static Handler<T>>);

/// Type the records and declarations of `bytes`, batches written under
/// `schema`'s definition, through `declarations`' handlers, each given
/// to `each` in order. Nodes and types are read by index and each
/// field block by position; every other item is given to `other` as its
/// kind and body. A batch written under another definition fails before
/// any of its items is given.
pub fn decode_records<T: 'static>(
    schema: &WireSchema,
    declarations: &'static Declarations<T>,
    bytes: &[u8],
    each: &mut dyn FnMut(WireRecord<'_, T>),
    other: &mut dyn FnMut(u64, &[u8]),
) -> Result<(), StreamError> {
    // Each node's handler, found once: a node binds one role, and
    // almost always one type.
    let mut handlers: Vec<Option<NodeHandler<T>>> = Vec::new();
    let mut rest = bytes;
    while !rest.is_empty() {
        let (batch, tail) = Batch::split(rest).map_err(StreamError::Malformed)?;
        if batch.digest != schema.digest() {
            return Err(StreamError::Digest {
                batch: batch.digest,
                schema: schema.digest(),
            });
        }
        for item in batch.items() {
            let (item, body) = item.map_err(StreamError::Malformed)?;
            if item != kind::RECORD && item != kind::DECLARATION {
                other(item, body);
                continue;
            }
            let head = RecordHead::read(item, body).map_err(StreamError::Malformed)?;
            let node_name = schema.node_name(head.node).unwrap_or_default();
            let type_name = match head.ty {
                0 => node_name,
                ty => schema.type_name(ty).unwrap_or_default(),
            };
            let role = if head.identity.is_some() {
                Role::Declaration
            } else {
                Role::Record
            };
            let at = head.node as usize;
            if handlers.len() <= at {
                handlers.resize(at + 1, None);
            }
            let handler = match handlers[at] {
                Some((ty, handler)) if ty == head.ty => handler,
                _ => {
                    let handler = declarations.handler(role, node_name, type_name);
                    handlers[at] = Some((head.ty, handler));
                    handler
                }
            };
            let layout = schema.block_layout(head.node, head.ty);
            let value = match handler {
                Some(handler) => Fields::of_block(head.block, layout, schema)
                    .and_then(handler.read)
                    .map_err(|m| declarations.failed(role, type_name, &m.to_string())),
                None => Err(declarations.failed(role, type_name, "no handler")),
            };
            each(WireRecord {
                node: head.id,
                node_name,
                type_name,
                identity: head.identity,
                span: head.span,
                site: head.site,
                parent: head.parent,
                value,
            });
        }
        rest = tail;
    }
    Ok(())
}
