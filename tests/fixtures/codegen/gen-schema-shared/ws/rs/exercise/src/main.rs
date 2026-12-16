//! Exercise the shared backend against the static one over the same
//! schema: the shared crate opens its embedded schema in libkdlith,
//! loaded at run time, and types the core's batches by position; the
//! static crate compiles the schema and reads in process. Both read the
//! same documents, and every record, declaration and diagnostic code
//! must be the same, in the same order.

use std::path::{Path, PathBuf};

fn main() {
    let args: Vec<PathBuf> = std::env::args().skip(1).map(PathBuf::from).collect();
    let [schema, stream, more] = args.as_slice() else {
        eprintln!("shared-exercise: usage: shared-exercise <suite-schema> <stream> <more>");
        std::process::exit(2);
    };
    let Some(suite) = std::env::var_os("KDLITH_FX_SUITE") else {
        eprintln!("shared-exercise: KDLITH_FX_SUITE is not set; run under the harness");
        std::process::exit(2);
    };
    let schema = PathBuf::from(suite).join(schema);
    let entries = [stream.as_path(), more.as_path()];

    // The static crate: the schema compiled in process.
    let definition = wire_proc::load(
        &[schema.as_path()],
        &wire_proc::Extensions::standard(),
        wire_proc::CheckScope::Complete,
    )
    .unwrap_or_else(|records| fail("static load", records.len()));
    let digest = u64::from_str_radix(&definition.digest(), 16).unwrap_or(0);
    if digest != wire_shared::DIGEST {
        println!(
            "digest differs static={} shared={:016x}",
            definition.digest(),
            wire_shared::DIGEST
        );
        std::process::exit(1);
    }
    println!("digest equal {:016x}", wire_shared::DIGEST);
    let reader = wire_proc::reader(&definition).unwrap_or_else(|records| fail("static reader", records.len()));
    let expected = static_items(&reader, &entries);
    let count = |role: &str| expected.iter().filter(|(one, _)| one == role).count();
    println!(
        "static records={} declarations={} diagnostics={}",
        count("record"),
        count("declaration"),
        count("diagnostic")
    );

    // The shared crate: the embedded schema opened in the core.
    let opened = wire_shared::open().unwrap_or_else(|error| {
        eprintln!("shared-exercise: open: {error}");
        std::process::exit(1);
    });
    println!("shared opened digest={:016x}", opened.digest());
    // The default form reads through pause/resume, the other through
    // the core's synchronous call; both must give what the static one does.
    for (form, name) in [
        (wire_shared::Form::Stepping, "shared"),
        (wire_shared::Form::Synchronous, "shared synchronous"),
    ] {
        let found = shared_items(&wire_shared::reader(&opened).with_form(form), &entries);
        if found == expected {
            println!("{name} equal items={}", found.len());
        } else {
            println!("{name} differs items={} static={}", found.len(), expected.len());
            for (at, (one, other)) in found.iter().zip(&expected).enumerate() {
                if one != other {
                    println!("first difference at {at}:\n  shared {one:?}\n  static {other:?}");
                    break;
                }
            }
            std::process::exit(1);
        }
    }

    // Another digest is refused before anything is read.
    let mut source = wire_shared::source();
    source.digest = Some(wire_shared::DIGEST ^ 1);
    match opened.core().schema(&source) {
        Ok(_) => {
            println!("other digest opened");
            std::process::exit(1);
        }
        Err(error) => println!("other digest refused status={}", error.status),
    }
}

/// Every record and declaration, by its value's debug text, and every
/// diagnostic, by its code: what the static crate reads.
fn static_items(
    reader: &wire_proc::TypedReader<'_, wire_proc::ItemKind>,
    entries: &[&Path],
) -> Vec<(String, String)> {
    let mut items = Vec::new();
    let mut sink = |item: wire_proc::TypedItem<wire_proc::ItemKind>| match item {
        wire_proc::TypedItem::Record { value, .. } => items.push(("record".to_owned(), format!("{value:?}"))),
        wire_proc::TypedItem::Declaration { value, .. } => {
            items.push(("declaration".to_owned(), format!("{value:?}")));
        }
        wire_proc::TypedItem::Diagnostic(record) => items.push(("diagnostic".to_owned(), record.code.to_string())),
        _ => {}
    };
    if let Err(error) = reader.read(entries, &mut sink) {
        eprintln!("shared-exercise: static read failed: {error}");
        std::process::exit(1);
    }
    items
}

/// The same, as the shared crate reads it.
fn shared_items(
    reader: &wire_shared::TypedReader<'_, wire_shared::ItemKind>,
    entries: &[&Path],
) -> Vec<(String, String)> {
    let mut items = Vec::new();
    let mut each = |item: wire_shared::TypedItem<'_, wire_shared::ItemKind>| match item {
        wire_shared::TypedItem::Record(record) => items.push(("record".to_owned(), typed(record))),
        wire_shared::TypedItem::Declaration(record) => items.push(("declaration".to_owned(), typed(record))),
        wire_shared::TypedItem::Diagnostic(record) => items.push((
            "diagnostic".to_owned(),
            record["code"].as_str().unwrap_or("").to_owned(),
        )),
        _ => {}
    };
    if let Err(error) = reader.read(entries, &mut each) {
        eprintln!("shared-exercise: shared read failed: {error}");
        std::process::exit(1);
    }
    items
}

fn typed(record: wire_shared::WireRecord<'_, wire_shared::ItemKind>) -> String {
    match record.value {
        Ok(value) => format!("{value:?}"),
        Err(mismatch) => {
            eprintln!(
                "shared-exercise: {} {}",
                mismatch.code,
                mismatch.message.as_deref().unwrap_or("")
            );
            std::process::exit(1);
        }
    }
}

/// Report a rejected stage and fail; the pinned run never reaches here.
fn fail(stage: &str, diagnostics: usize) -> ! {
    eprintln!("shared-exercise: {stage} rejected the input ({diagnostics} diagnostics)");
    std::process::exit(1);
}
