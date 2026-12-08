# Changing the meta-schema

Change the canonical files first, then the record. A mechanism moves
between files, or between defined and deferred, only as a deliberate
change to both: the declarations move, fixture coverage follows, and
the mechanism tables of this tree move with them. Retiring the
`deferred` marker followed the same rule in reverse — the marker's
removal from `documents.kdl` and the deferral disposition landed
together, and a future deferral re-introduces the marker the same
way.

A change to the canonical files changes the meta-schema's
canonical digest, so every digest-pinned fixture (the entrypoint equivalence,
the oracle byte-comparison, the exercise digests) moves with it. The
fixture coverage rule is part of the contract: at least one positive
bind scenario per mechanism and one negative control per new code,
landing with the canonical declarations that define them, recorded in
the committed census `tests/fixtures/COVERAGE.md`.

## Regenerating the reference processor

`kdlith-schema-kdl` is generator output kept by hand, so a change to
the canonical files regenerates it and the generator moves with it:

1. Build the binaries (`relmap run kdlith.bins`), then generate the
   meta-schema into a scratch directory:
   `kdlith gen schema pkg/kdl/schemas/schema/schema.kdl --crate kdlith-schema-kdl --out DIR --kdlith-path ..`,
   run from `pkg/rs`.
2. Each generated source file opens with the generated-marker header;
   strip its first two lines and compare the rest with the committed
   file under `pkg/rs/schema-kdl/src/`.
3. A new construct the compiler reads needs its glue in the generator
   first: a new record type joins `RECORD_ORDER` in
   `pkg/rs/codegen/src/catalog.rs` with its `glue` arm (the
   `Construct` it becomes), and a new loader or engine name the
   emitted `compile.rs` uses joins `SKELETON_INPUTS` and the loader
   text in `pkg/rs/codegen/src/emit_compile.rs`. Edit the committed
   `schema-kdl` to match, rebuild, and generate again.
4. Done when generation reaches a fixed point: the stripped generated
   files equal the committed ones byte for byte, which the oracle
   scenario `codegen/gen-meta-schema-oracle` then pins.
