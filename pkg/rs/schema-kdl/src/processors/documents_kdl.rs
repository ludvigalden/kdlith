//! Handlers for the items `documents.kdl` declares: document rule
//! records and the declarations the documents surface adds.

use kdlith_engine::Handler;

use super::Item;
use crate::types::{
    DocumentRule, LayoutRule, LocationsRule, ProfileDef, ReferenceDef, ResolutionPolicyDef,
    SchemaUse, SecretProvider,
};

pub(crate) const HANDLERS: &[Handler<Item>] = &[
    Handler::record::<DocumentRule>(),
    Handler::record::<SchemaUse>(),
    Handler::declaration::<ProfileDef>(),
    Handler::record::<LayoutRule>(),
    Handler::record::<LocationsRule>(),
    Handler::declaration::<ReferenceDef>(),
    Handler::declaration::<ResolutionPolicyDef>(),
    Handler::declaration::<SecretProvider>(),
];
