#!/bin/sh
# Test tool: runs kdlith's fixture suite against its WASI build.
#   fixtures.sh <kdlith-wasi.wasm> <kdlith-fixtures> <suite> [harness flags...]
# Two runs, one verdict (the exit is nonzero when either fails):
#  1. the native harness over the whole suite with `--fx-fs wasi`: each
#     scenario it can run on the WASI build (outcome::wasi_excluded
#     states the rule) runs through the launcher, so the scenario's own
#     goldens and checks, made by the native build, judge the WASI run
#     byte for byte;
#  2. scenarios.mjs over <suite>/wasi: the scenarios only this lane runs
#     (stdin of any size, no preopen, links planted at run time).
# The harness gives each step its own PATH and environment, so the
# `kdlith` it runs is a wrapper naming node, the launcher and the module
# by absolute path, written beside the module.
set -eu
module=$1 harness=$2 suite=$3
shift 3
node=$(node -p process.execPath)
here=$(cd "$(dirname "$0")" && pwd)
module=$(cd "$(dirname "$module")" && pwd)/$(basename "$module")
launcher="$(dirname "$module")/kdlith-wasi-run"
printf '#!/bin/sh\nexec "%s" --no-warnings "%s" "%s" "$@"\n' \
	"$node" "$here/kdlith-wasi.mjs" "$module" >"$launcher"
chmod +x "$launcher"
# The module's size is the number to track: it lands in the task's log.
printf 'kdlith-wasi.wasm: %s bytes\n' "$(wc -c <"$module")" >&2
# The exit is the first failing run's own, so a usage error (2) of the
# harness is not read as a failed scenario (1).
status=0
"$harness" --fx-suite "$suite" --fx-fs wasi --fx-kdlith "$launcher" "$@" || status=$?
second=0
"$node" --no-warnings "$here/scenarios.mjs" "$module" "$suite/wasi" || second=$?
if [ "$status" -eq 0 ]; then
	status=$second
fi
exit $status
