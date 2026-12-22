//! The oracle of the Go lane's typed scenarios: each schema's static
//! crate reads the scenario's documents in process, and every record
//! and declaration is printed as the Go lane prints it (its role, node,
//! type, and value as JSON), every diagnostic as its code. The lines
//! must equal the scenario's golden under `go/`, the file the Go lane
//! requires its generated packages to read to, so the Go reading and the
//! Rust one agree through it.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use kdlith_engine::{HandlerCall, HandlerEffect, Handlers};

/// One scenario's lines, read by a static crate's typed reader over the
/// entries, in the scenario's directory.
macro_rules! lines {
    ($krate:ident, $item:ident, $definition:expr, $reader:expr, $entries:expr) => {{
        let mut lines: Vec<String> = Vec::new();
        let mut sink = |item: $krate::TypedItem<$krate::$item>| match item {
            $krate::TypedItem::Record {
                node_name,
                type_name,
                value,
                ..
            } => lines.push(format!(
                "record {node_name} {type_name} {}",
                serde_json::to_string(&value).expect("a value serializes")
            )),
            $krate::TypedItem::Declaration {
                node_name,
                type_name,
                value,
                ..
            } => lines.push(format!(
                "declaration {node_name} {type_name} {}",
                serde_json::to_string(&value).expect("a value serializes")
            )),
            $krate::TypedItem::Diagnostic(record) => lines.push(format!("diagnostic {}", record.code)),
            _ => {}
        };
        let owned: Vec<&str> = $entries.into_iter().collect();
        let entries: Vec<&Path> = owned.iter().map(Path::new).collect();
        if let Err(error) = $reader.read(&entries, &mut sink) {
            eprintln!("go-oracle: read failed: {error}");
            std::process::exit(1);
        }
        drop(sink);
        let _ = &$definition;
        lines
    }};
}

/// Load a schema with a static crate, or fail naming its diagnostics.
macro_rules! load {
    ($krate:ident, $schemas:expr, $extensions:expr, $options:expr) => {{
        let owned: Vec<PathBuf> = $schemas.into_iter().collect();
        let schemas: Vec<&Path> = owned.iter().map(PathBuf::as_path).collect();
        $krate::load_with(&schemas, $extensions, $krate::CheckScope::Complete, $options).unwrap_or_else(
            |records| {
                for record in &records {
                    eprintln!("go-oracle: {} {}", record.code, record.message.as_deref().unwrap_or(""));
                }
                std::process::exit(1)
            },
        )
    }};
}

fn copy_fields(call: &HandlerCall<'_>) -> Vec<HandlerEffect> {
    call.fields
        .iter()
        .map(|(name, value)| HandlerEffect::Set {
            slot: (*name).clone(),
            value: value.clone(),
        })
        .collect()
}

fn main() {
    let Some(suite) = std::env::var_os("KDLITH_FX_SUITE") else {
        eprintln!("go-oracle: KDLITH_FX_SUITE is not set; run under the harness");
        std::process::exit(2);
    };
    let suite = PathBuf::from(suite);
    let at = |path: &str| suite.join(path);
    let mut differ = 0;
    let mut judge = |name: &str, dir: &str, read: &dyn Fn() -> Vec<String>| {
        if let Err(error) = std::env::set_current_dir(at(dir)) {
            eprintln!("go-oracle: {dir}: {error}");
            std::process::exit(1);
        }
        let text = read().join("\n") + "\n";
        let golden = at(&format!("go/{name}/typed.golden"));
        let want = std::fs::read_to_string(&golden).unwrap_or_default();
        if text == want {
            println!("golden equal go/{name}");
        } else {
            differ += 1;
            println!("golden differs go/{name}");
            for (line, (one, other)) in want.lines().zip(text.lines()).enumerate() {
                if one != other {
                    println!("  line {}:\n    golden {one}\n    static {other}", line + 1);
                    break;
                }
            }
            println!("--- static ---\n{text}");
        }
    };

    let plain = kdlith_engine::Extensions::standard();
    let options = kdlith_engine::ReadOptions::new;

    let bind = load!(bind_proc, [at("processing/bind/schema.kdl")], &plain, options());
    let bind_reader = || bind_proc::reader(&bind).unwrap_or_else(|_| std::process::exit(1));
    judge("bind-stream", "processing/bind/stream", &|| {
        lines!(bind_proc, ItemKind, bind, bind_reader(), ["input.kdl"])
    });
    judge("bind-context", "processing/bind/context", &|| {
        lines!(bind_proc, ItemKind, bind, bind_reader(), ["input.kdl"])
    });

    let expressions = load!(
        expressions_proc,
        [at("codegen/gen-schema-type-expressions/inputs/schema.kdl")],
        &plain,
        options()
    );
    judge("expressions", "codegen/gen-schema-type-expressions/inputs", &|| {
        let reader = expressions_proc::reader(&expressions).unwrap_or_else(|_| std::process::exit(1));
        lines!(expressions_proc, Item, expressions, reader, ["data.kdl"])
    });

    let constructs = load!(constructs_proc, [at("schemas/inspect/constructs/schema.kdl")], &plain, options());
    judge("constructs", "codegen/gen-schema-constructs/inputs", &|| {
        let reader = constructs_proc::reader(&constructs).unwrap_or_else(|_| std::process::exit(1));
        lines!(constructs_proc, Item, constructs, reader, ["data.kdl"])
    });

    let notes = load!(notes_proc, [at("processing/linking/notes.kdl")], &plain, options());
    judge("notes", "processing/linking/nested-identities", &|| {
        let reader = notes_proc::reader(&notes).unwrap_or_else(|_| std::process::exit(1));
        lines!(notes_proc, Item, notes, reader, ["one.kdl", "two.kdl"])
    });

    let probes = load!(
        probes_proc,
        [at("codegen/gen-schema-union-scalar/inputs/probes.kdl")],
        &plain,
        options()
    );
    for (name, entry) in [("probes", "data.kdl"), ("probes-rejected", "bad-data.kdl")] {
        judge(name, "codegen/gen-schema-union-scalar/inputs", &|| {
            let reader = probes_proc::reader(&probes).unwrap_or_else(|_| std::process::exit(1));
            lines!(probes_proc, Item, probes, reader, [entry])
        });
    }

    let asset = load!(asset_proc, [at("codegen/gen-schema-asset/inputs/shelf.kdl")], &plain, options());
    judge("asset", "codegen/gen-schema-asset/inputs", &|| {
        let reader = asset_proc::reader(&asset)
            .unwrap_or_else(|_| std::process::exit(1))
            .with_source("lib", asset_proc::SourceTree::dir(at("codegen/gen-schema-asset/inputs/lib")));
        lines!(asset_proc, Item, asset, reader, ["docs/entry.kdl"])
    });

    let entries = load!(
        entries_proc,
        [at("abi/schema-entries/schema/a.kdl"), at("abi/schema-entries/schema/sub/b.kdl")],
        &plain,
        options().with_source(
            "parts",
            entries_proc::SourceTree::dir(at("abi/schema-entries/schema/parts"))
        )
    );
    judge("entries", "abi/schema-entries", &|| {
        let reader = entries_proc::reader(&entries).unwrap_or_else(|_| std::process::exit(1));
        lines!(entries_proc, ItemKind, entries, reader, ["data.kdl"])
    });

    let handlers = Handlers::new().with_handler("copy-fields", Arc::new(copy_fields));
    let with_handlers = kdlith_engine::Extensions::standard().with_installed_handlers(&handlers);
    let stamp = load!(
        stamp_proc,
        [at("processing/bind/handler-effect/schema.kdl")],
        &with_handlers,
        options()
    );
    judge("handler", "processing/wire/handler", &|| {
        let reader = stamp_proc::reader(&stamp)
            .unwrap_or_else(|_| std::process::exit(1))
            .with_handlers(handlers.clone());
        lines!(stamp_proc, Item, stamp, reader, ["data.kdl"])
    });

    let checks = load!(
        checks_proc,
        [at("processing/bind/extern/schema.kdl")],
        &plain,
        options().with_source(
            "probe",
            checks_proc::SourceTree::dir(at("codegen/gen-schema-extern/inputs/foreign"))
        )
    );
    judge("extern", "processing/bind/extern", &|| {
        let reader = checks_proc::reader(&checks).unwrap_or_else(|_| std::process::exit(1));
        lines!(checks_proc, Item, checks, reader, ["data.kdl"])
    });

    if differ > 0 {
        std::process::exit(1);
    }
}
