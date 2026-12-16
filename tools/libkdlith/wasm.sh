#!/bin/sh
# Build libkdlith as a WebAssembly reactor for the target $1
# (wasm32-wasip1) and copy the module beside cargo's as
# kdlith-core.wasm, the name a release publishes it under (with its
# version). Cargo's JSON messages pass through for the diagnostics
# parser, and one line of its own, {"reason":"made","name":"core",...},
# names the copy by its path, the value the action captures as `core`.
# The module's size, raw and gzipped, goes to stderr.
set -eu
target=$1
messages=$(mktemp)
trap 'rm -f "$messages"' EXIT
cargo build --locked --release --message-format=json --target "$target" -p libkdlith \
    | tee "$messages"
module=$(grep '"reason":"compiler-artifact"' "$messages" \
    | grep -o '"filenames":\["[^"]*/kdlith\.wasm"\]' \
    | sed 's/^"filenames":\["//; s/"\]$//' \
    | tail -n 1)
if [ -z "$module" ] || [ ! -f "$module" ]; then
    echo "wasm.sh: cargo reported no kdlith.wasm for $target" >&2
    exit 101
fi
core=$(dirname "$module")/kdlith-core.wasm
cp "$module" "$core"
raw=$(wc -c < "$core" | tr -d ' ')
gzipped=$(gzip -9 -c "$core" | wc -c | tr -d ' ')
echo "kdlith-core.wasm: $raw bytes, $gzipped gzipped" >&2
printf '{"reason":"made","name":"core","path":"%s"}\n' "$core"
