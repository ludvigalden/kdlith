//! Which elements of a list are the same, for a `distinct` constraint.

use std::collections::HashMap;

use kdlith_model::{Asset, Reference, Value};

use crate::bind::bound;

/// The longest number of base 2, 8 or 16 that is worked out: the time that
/// takes grows with the square of its digits. A longer one is compared as it
/// is written.
const WORKED_OUT: usize = 2048;

/// Where a value is held a second time, each value once, with where it is
/// held first.
pub(crate) fn repeated(items: &[Value]) -> Vec<(usize, usize)> {
    // The first place, until a second one is reported.
    let mut seen: HashMap<String, Option<usize>> = HashMap::with_capacity(items.len());
    let mut found = Vec::new();
    for (at, item) in items.iter().enumerate() {
        let Some(key) = key(item) else {
            continue;
        };
        match seen.get_mut(&key) {
            None => {
                seen.insert(key, Some(at));
            }
            Some(first) => found.extend(first.take().map(|first| (first, at))),
        }
    }
    found
}

/// What two values that are the same have alike, and no others; `None` for
/// one that has no text of its own.
fn key(value: &Value) -> Option<String> {
    Some(match value {
        Value::Null => "null".to_owned(),
        Value::Bool(held) => held.to_string(),
        Value::Number(text) => match one_spelling(text) {
            Some(number) => format!("number {number}"),
            None => format!("number as written {text}"),
        },
        Value::String(text) => format!("text {text}"),
        Value::Reference(reference) => named(reference),
        Value::Asset(asset) => file(asset),
        _ => return None,
    })
}

/// One spelling for every number of a value, where it is worked out.
fn one_spelling(text: &str) -> Option<String> {
    let unsigned = text.trim_start_matches(['-', '+']);
    let based = ["0x", "0o", "0b"]
        .iter()
        .any(|base| unsigned.starts_with(base));
    if based && text.len() > WORKED_OUT {
        return None;
    }
    bound::one_spelling(text)
}

/// An asset as it is written, with its asset type and the document it stands
/// in, which say what the spelling is relative to: the reading resolves it
/// only after the binder judges.
fn file(asset: &Asset) -> String {
    let spelling = asset.spelling();
    let from = spelling.map(|held| (&held.ty, held.site.source.0));
    format!("asset {:?} {from:?}", (&asset.source, &asset.location))
}

/// All of a reference that linking resolves it by: as it is written and as
/// its codec reads that, which another reference type may read otherwise, the
/// domain it looks up, and the document and the context it stands in. Whether
/// two that differ in these name one declaration only linking can tell, so
/// they are taken to differ. Two that agree resolve alike, but where sibling
/// fields qualify from each other: linking then resolves the one it comes to
/// last without its sibling.
fn named(reference: &Reference) -> String {
    let Reference {
        domain,
        name,
        qualifiers,
        written,
        site,
        context,
        ..
    } = reference;
    let read = (domain, &name.0, qualifiers, written);
    format!("reference {read:?} {} {context:?}", site.source.0)
}
