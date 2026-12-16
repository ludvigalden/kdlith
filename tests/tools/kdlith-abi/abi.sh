#!/bin/sh
# Test tool: drives libkdlith through its C ABI over the ABI scenarios.
#   abi.sh <kdlith-abi> <kdlith> <suite> [libtest flags...]
# The library is the one beside the kdlith under test, as `kdlith core
# path` reports it (it fails closed when there is none, or it does not
# load); kdlith-abi then runs <suite>/abi with it.
set -eu
tool=$1 kdlith=$2 suite=$3
shift 3
lib=$("$kdlith" core path)
printf 'libkdlith: %s (%s bytes)\n' "$lib" "$(wc -c <"$lib")" >&2
exec "$tool" --abi-lib "$lib" --abi-suite "$suite" "$@"
