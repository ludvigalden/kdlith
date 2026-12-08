//! Exercise a generated processor's raw subtree fields through its own
//! re-exports alone: each record's raw field reads as a RawKdl holding
//! the block's verbatim text, its span in the host document, and the
//! use namespace its binding names; an absent block reads as None.

use std::path::PathBuf;

use raw_proc::{CheckScope, Extensions, Item, ReadOptions, TypedItem, load_with, reader};

fn main() {
    let args: Vec<PathBuf> = std::env::args().skip(1).map(PathBuf::from).collect();
    let [schema, entry] = args.as_slice() else {
        eprintln!("raw-exercise: usage: raw-exercise <schema> <entry>");
        std::process::exit(2);
    };
    let extensions = Extensions::standard();
    let definition = load_with(
        &[schema.as_path()],
        &extensions,
        CheckScope::Complete,
        ReadOptions::new(),
    )
    .unwrap_or_else(|_| std::process::exit(1));
    let reading = reader(&definition)
        .unwrap_or_else(|_| std::process::exit(1))
        .collect(&[entry.as_path()])
        .unwrap_or_else(|error| {
            eprintln!("raw-exercise: read failed: {error}");
            std::process::exit(1);
        });
    println!("failed={}", reading.failed());
    for item in reading.items() {
        if let TypedItem::Record { value, .. } = item {
            match value {
                Item::Flow(flow) => {
                    let raw = &flow.steps;
                    println!(
                        "flow {} text={:?} at {}:{}..{}:{} in {} schema={:?} validated={}",
                        flow.name,
                        raw.text,
                        raw.span.start.line,
                        raw.span.start.column,
                        raw.span.end.line,
                        raw.span.end.column,
                        raw.origin.path,
                        raw.origin.namespace,
                        raw.schema.is_some(),
                    );
                }
                Item::Note(note) => match &note.body {
                    Some(raw) => println!(
                        "note text={:?} offsets={}..{} schema={:?}",
                        raw.text, raw.span.start.offset, raw.span.end.offset, raw.origin.namespace,
                    ),
                    None => println!("note absent"),
                },
                _ => {}
            }
        }
    }
}
