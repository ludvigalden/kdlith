#!/bin/sh
# Pack @kdlith/core as npm publishes it: the TypeScript compiled to
# dist/ (JavaScript and declarations), the reading core beside it as
# kdlith-core.wasm, where loadCore() finds it, and the manifest with
# publishConfig's exports in place of the source's, which pnpm pack
# writes. The version is package.json's, which relmap keeps in step
# with the kdlith line.
#   pack.sh <kdlith-core.wasm> <out-dir>
set -eu
wasm=${1:?pack.sh: name the kdlith-core.wasm to pack}
out=${2:?pack.sh: name the directory to write the tarball into}
here=$(cd "$(dirname "$0")" && pwd)
mkdir -p "$out"
out=$(cd "$out" && pwd)
rm -rf "$here/dist"
cp "$wasm" "$here/kdlith-core.wasm"
pnpm --dir "$here" run build
(cd "$here" && pnpm pack --pack-destination "$out")
