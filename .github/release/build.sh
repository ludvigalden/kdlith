#!/bin/sh
# The release build once @kdlith/core is published (map/delivery.kdl):
# relmap's own release build writes this runner's archives, and on the
# first runner (RELEASE_SLOT 0) the WebAssembly core, into RELEASE_DIR;
# then, where the release names kdlith-core-<version>.tgz, that runner
# packs @kdlith/core around the core it just built.
#
# Inputs (environment, set by the workflow's build job): RELEASE_DIR,
# RELEASE_VERSION, RELEASE_FILES, RELEASE_DECISION and RELEASE_SLOT;
# relmap, node and pnpm on PATH.
set -eu

dir="${RELEASE_DIR:?RELEASE_DIR names no directory}"
version="${RELEASE_VERSION:?RELEASE_VERSION names no version}"
files="${RELEASE_FILES:?RELEASE_FILES names no file}"

# relmap release build refuses a decision that ships a kind of file it
# does not make, the npm tarball among them, so it is given the
# decision without that artifact; this script packs it below.
decision="${RELEASE_DECISION:-}"
if [ -n "$decision" ]; then
  decision="$(node -e '
    const decision = JSON.parse(process.env.RELEASE_DECISION);
    for (const component of decision.components ?? []) {
      component.publish = (component.publish ?? []).filter((p) => p.kind !== "npm-tarball");
    }
    process.stdout.write(JSON.stringify(decision));
  ')"
fi
RELEASE_DECISION="$decision" relmap release build --root .

tarball="kdlith-core-$version.tgz"
if [ "${RELEASE_SLOT:-0}" = 0 ] && printf '%s\n' "$files" | grep -qxF "$tarball"; then
  wasm="$dir/kdlith-core-$version.wasm"
  [ -f "$wasm" ] || {
    echo "build: $wasm was not built, so $tarball has no core to carry" >&2
    exit 1
  }
  pnpm install --frozen-lockfile
  work="$(mktemp -d)"
  trap 'rm -rf "$work"' EXIT
  sh pkg/es/core/pack.sh "$wasm" "$work"
  [ -f "$work/$tarball" ] || {
    echo "build: pnpm pack wrote no $tarball" >&2
    exit 1
  }
  mv "$work/$tarball" "$dir/$tarball"
fi
