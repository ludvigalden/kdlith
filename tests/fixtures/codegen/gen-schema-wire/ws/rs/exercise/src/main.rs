//! Exercise the processor generated from the shared binding schema
//! through kdlith-wire/1: read the committed documents through the
//! typed reader, write the same reading as wire batches, and type them
//! back by position with `decode_wire`; then type the batches the CLI
//! wrote for the stream document (processing/wire/stream's golden).
//! Every record and declaration must decode to the value the typed
//! reader gives, in the same order.

use std::path::{Path, PathBuf};

use kdlith_engine::wire::{WireOptions, WireSchema, read_batches};
use kdlith_engine::{DataReader, ReadOptions};
use wire_proc::{CheckScope, DiagnosticRecord, Extensions, ItemKind, TypedItem, load, reader};

fn main() {
    let args: Vec<PathBuf> = std::env::args().skip(1).map(PathBuf::from).collect();
    let [schema, golden, stream, more] = args.as_slice() else {
        eprintln!("wire-exercise: usage: wire-exercise <suite-schema> <suite-golden> <stream> <more>");
        std::process::exit(2);
    };
    let Some(suite) = std::env::var_os("KDLITH_FX_SUITE") else {
        eprintln!("wire-exercise: KDLITH_FX_SUITE is not set; run under the harness");
        std::process::exit(2);
    };
    let suite = PathBuf::from(suite);
    let schema = suite.join(schema);
    let definition = load(&[schema.as_path()], &Extensions::standard(), CheckScope::Complete)
        .unwrap_or_else(|records| reject("schema", &records));
    println!("schema ok digest={}", definition.digest());
    let reading = reader(&definition).unwrap_or_else(|records| reject("reader", &records));

    // Both documents, read through the typed reader, then written as
    // batches with sites and typed back by position.
    let entries = [stream.as_path(), more.as_path()];
    let typed = typed(&reading, &entries);
    let records = typed.iter().filter(|(role, _)| *role == "record").count();
    println!(
        "typed records={records} declarations={}",
        typed.len() - records
    );
    let plan = WireSchema::new(&definition);
    let mut bytes = Vec::new();
    read_batches(
        &DataReader::new(&definition),
        &entries,
        &ReadOptions::new(),
        (&plan, WireOptions::new().with_sites()),
        &mut |batch| bytes.extend_from_slice(batch),
    )
    .unwrap_or_else(|error| {
        eprintln!("wire-exercise: wire read failed: {error}");
        std::process::exit(1);
    });
    println!("wire digest={:016x}", plan.digest());
    compare("written", &decode(&reading, &bytes), &typed);

    // The batches vet data --format wire wrote for the stream document.
    let golden = std::fs::read(suite.join(golden)).unwrap_or_else(|error| {
        eprintln!("wire-exercise: cannot read the golden batches: {error}");
        std::process::exit(1);
    });
    compare(
        "golden",
        &decode(&reading, &golden),
        &self::typed(&reading, &[stream.as_path()]),
    );
}

/// Every record and declaration the typed reader gives for `entries`.
fn typed(
    reading: &kdlith_engine::TypedReader<'_, ItemKind>,
    entries: &[&Path],
) -> Vec<(&'static str, ItemKind)> {
    let mut typed = Vec::new();
    let mut sink = |item: TypedItem<ItemKind>| match item {
        TypedItem::Record { value, .. } => typed.push(("record", value)),
        TypedItem::Declaration { value, .. } => typed.push(("declaration", value)),
        _ => {}
    };
    if let Err(error) = reading.read(entries, &mut sink) {
        eprintln!("wire-exercise: typed read failed: {error}");
        std::process::exit(1);
    }
    typed
}

/// Every record and declaration of `bytes`, typed by position.
fn decode(
    reading: &kdlith_engine::TypedReader<'_, ItemKind>,
    bytes: &[u8],
) -> Vec<(&'static str, ItemKind)> {
    let mut decoded = Vec::new();
    reading
        .decode_wire(bytes, &mut |record| {
            let role = if record.identity.is_some() {
                "declaration"
            } else {
                "record"
            };
            match record.value {
                Ok(value) => decoded.push((role, value)),
                Err(mismatch) => {
                    eprintln!("wire-exercise: {} {}", mismatch.code, mismatch.message.as_deref().unwrap_or(""));
                    std::process::exit(1);
                }
            }
        })
        .unwrap_or_else(|error| {
            eprintln!("wire-exercise: decode failed: {error}");
            std::process::exit(1);
        });
    decoded
}

fn compare(label: &str, decoded: &[(&'static str, ItemKind)], typed: &[(&'static str, ItemKind)]) {
    if decoded == typed {
        println!("{label} equal items={}", decoded.len());
        return;
    }
    println!("{label} differ decoded={} typed={}", decoded.len(), typed.len());
    for (at, (left, right)) in decoded.iter().zip(typed).enumerate() {
        if left != right {
            println!("first difference at {at}: {left:?} != {right:?}");
            break;
        }
    }
    std::process::exit(1);
}

/// Report a rejected stage and fail; the pinned run never reaches here.
fn reject(stage: &str, records: &[DiagnosticRecord]) -> ! {
    eprintln!("wire-exercise: {stage} rejected the input ({} diagnostics)", records.len());
    for record in records {
        eprintln!("  {} {}", record.code, record.message.as_deref().unwrap_or(""));
    }
    std::process::exit(1);
}

