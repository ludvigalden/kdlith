//! The plain JSON of a bound value: what a document gives, as a JSON
//! Schema of its type describes it, without the kinds a reading tags
//! values with. Written as text, since JSON holds numbers of more digits
//! than a double or a 64-bit integer does.

use kdlith_model::{Item, Value};

use crate::bind::bound;

/// The plain JSON object of the fields an item holds, or of the value a
/// contribution gives; `None` for an item that holds none.
pub(crate) fn item(item: &Item) -> Option<String> {
    let mut out = String::new();
    let fields = match item {
        Item::Record(record) => &record.fields,
        Item::Declaration(declaration) => &declaration.fields,
        Item::Contribution(contribution) => {
            write(&mut out, &contribution.value);
            return Some(out);
        }
        _ => return None,
    };
    members(
        &mut out,
        fields
            .iter()
            .map(|field| (field.name.as_str(), &field.value)),
    );
    Some(out)
}

fn members<'v>(out: &mut String, held: impl Iterator<Item = (&'v str, &'v Value)>) {
    out.push('{');
    for (at, (name, value)) in held.enumerate() {
        if at > 0 {
            out.push(',');
        }
        text(out, name);
        out.push(':');
        write(out, value);
    }
    out.push('}');
}

fn write(out: &mut String, value: &Value) {
    match value {
        Value::Bool(true) => out.push_str("true"),
        Value::Bool(false) => out.push_str("false"),
        // `#inf`, `#-inf` and `#nan` are no JSON numbers.
        Value::Number(number) => match bound::json(number) {
            Some(json) => out.push_str(&json),
            None => text(out, number),
        },
        Value::String(held) => text(out, held),
        Value::List(items) => {
            out.push('[');
            for (at, item) in items.iter().enumerate() {
                if at > 0 {
                    out.push(',');
                }
                write(out, item);
            }
            out.push(']');
        }
        Value::Map(entries) => members(
            out,
            entries
                .iter()
                .map(|entry| (entry.key.as_str(), &entry.value)),
        ),
        Value::Reference(reference) => text(out, &reference.written),
        Value::Asset(asset) => text(out, &asset.location),
        Value::Raw(raw) => text(out, &raw.text),
        // `#null`, and whatever kind a later model adds.
        _ => out.push_str("null"),
    }
}

fn text(out: &mut String, held: &str) {
    out.push_str(&serde_json::Value::from(held).to_string());
}
