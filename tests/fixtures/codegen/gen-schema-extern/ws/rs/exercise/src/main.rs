//! Exercise a generated processor that reuses a used schema's types
//! from the used schema's own generated crate: the host's fields are the
//! extern crate's `Viewport` and `Size`, not copies, so a function typed
//! by the extern crate takes them, and the host's reader still reads and
//! conforms to its definition, which names those types as `probe.…`; a
//! reader over a changed used schema is refused.

use std::path::PathBuf;

use host_proc::{CheckScope, Extensions, Item, ReadOptions, SourceTree, TypedItem, load_with, reader};
use probe_proc::types::{Size, Viewport};

/// Only the extern crate's type is accepted here: this compiles exactly
/// when the host's field is that type.
fn spelled(viewport: &Viewport) -> &'static str {
    match viewport {
        Viewport::Desktop => "desktop",
        Viewport::Mobile => "mobile",
    }
}

/// The host's optional field holds the extern crate's `Size`.
fn width(size: &Option<Size>) -> Option<u64> {
    size.as_ref().map(|size| size.width)
}

fn main() {
    let args: Vec<PathBuf> = std::env::args().skip(1).map(PathBuf::from).collect();
    let [schema, probe, entry, changed] = args.as_slice() else {
        eprintln!(
            "extern-exercise: usage: extern-exercise <schema> <probe-dir> <entry> <changed-probe-dir>"
        );
        std::process::exit(2);
    };
    let extensions = Extensions::standard();
    // The reused types are the extern crate's own, so a reader built
    // over a used schema other than the one the host was generated from
    // is refused up front, naming the use and both digests.
    let options = ReadOptions::new().with_source("probe", SourceTree::dir(changed.as_path()));
    let other = load_with(&[schema.as_path()], &extensions, CheckScope::Complete, options)
        .unwrap_or_else(|_| std::process::exit(1));
    match reader(&other) {
        Ok(_) => println!("changed probe: accepted"),
        Err(records) => println!("changed probe: refused {records:?}"),
    }
    let options = ReadOptions::new().with_source("probe", SourceTree::dir(probe.as_path()));
    let definition = load_with(&[schema.as_path()], &extensions, CheckScope::Complete, options)
        .unwrap_or_else(|_| std::process::exit(1));
    let reading = reader(&definition)
        .unwrap_or_else(|records| {
            eprintln!("extern-exercise: the processor does not conform: {records:?}");
            std::process::exit(1);
        })
        .collect(&[entry.as_path()])
        .unwrap_or_else(|error| {
            eprintln!("extern-exercise: read failed: {error}");
            std::process::exit(1);
        });
    println!("failed={}", reading.failed());
    for item in reading.items() {
        if let TypedItem::Record {
            value: Item::Check(check),
            ..
        } = item
        {
            println!(
                "check {} viewport={} size={:?}",
                check.name,
                spelled(&check.viewport),
                width(&check.size)
            );
        }
    }
}
