#!/bin/sh
# Test tool: the Go lane, the scenarios under <suite>/go read through the
# Go packages kdlith generated (gen/) and the Go runtime package
# (pkg/go), built with CGO_ENABLED=0 against the libkdlith beside the
# kdlith under test.
#   go.sh <kdlith> <suite> [libtest flags...]
# The library is the one `kdlith core path` reports; the core-abi
# scenario loads a library of another kdlith-abi version, which zig
# builds from fake/abi2.c.
set -eu
kdlith=$1 suite=$2
shift 2
here=$(cd "$(dirname "$0")" && pwd)
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
lib=$("$kdlith" core path)
printf 'libkdlith: %s (%s bytes)\n' "$lib" "$(wc -c <"$lib")" >&2
zig cc -shared -o "$work/libabi2.so" "$here/fake/abi2.c"
(cd "$here" && CGO_ENABLED=0 go build -o "$work/kdlith-go" .)
status=0
"$work/kdlith-go" --go-suite "$suite" --go-kdlith "$kdlith" --go-fake-abi "$work/libabi2.so" "$@" || status=$?
exit "$status"
