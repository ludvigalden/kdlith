#!/bin/sh
# An entry whose schema changed after it was written is stale: the
# cache refuses it, compiles, and prints what compiling prints. The
# change is to the imported document, which the entry's key does not
# name, so only the recorded reads can tell.
K="$KDLITH_FX_KDLITH"
unset KDLITH_SCHEMA_CACHE KDLITH_SCHEMA_CACHE_TRACE
LINE='^kdlith: schema cache: '

# cached TAG: vet bad.kdl through the cache, with the trace.
cached() {
    KDLITH_SCHEMA_CACHE=cache KDLITH_SCHEMA_CACHE_TRACE=1 \
        "$K" vet data --schema main.kdl bad.kdl > "$1.out" 2> "$1.traced"
    echo $? > "$1.exit"
    grep "$LINE" "$1.traced" > "$1.trace"
    grep -v "$LINE" "$1.traced" > "$1.err"
}

# plain TAG: vet bad.kdl compiling.
plain() {
    "$K" vet data --schema main.kdl bad.kdl > "$1.out" 2> "$1.err"
    echo $? > "$1.exit"
}

# same A B: A and B printed and exited alike.
same() {
    for stream in out err exit; do
        cmp -s "$1.$stream" "$2.$stream" || {
            echo "$2 $stream differs from $1:"
            diff "$1.$stream" "$2.$stream"
            exit 1
        }
    done
}

# trace TAG LINES...: TAG's trace is exactly LINES.
trace() {
    tag=$1
    shift
    printf 'kdlith: schema cache: %s\n' "$@" > want
    cmp -s want "$tag.trace" || {
        echo "$tag: trace differs:"
        diff want "$tag.trace"
        exit 1
    }
}

cached first
trace first "seed: compiled" "seed: stored" "schema: compiled" "schema: stored"
cached again
trace again "seed: disk" "schema: disk"

# The imported document now takes the title as a property: the entry
# is refused and replaced, and the binding diagnostics follow the edit.
sed 's/field title arg=0/field title property=title/' part.kdl > part.new
mv part.new part.kdl
plain edited
cached stale
trace stale "seed: disk" "schema: refused stale" "schema: compiled" "schema: stored"
same edited stale
cmp -s first.err edited.err && { echo "the edit did not change the diagnostics"; exit 1; }
cached refreshed
trace refreshed "seed: disk" "schema: disk"
same edited refreshed

# Broken, the schema fails to load: nothing is stored, and the failure
# is the one compiling prints.
printf 'schema shelf version="1" {\n    node book role=record type=Missing parent=shelf\n}\n' > part.kdl
plain broken
cached broken-cached
trace broken-cached "seed: disk" "schema: refused stale"
same broken broken-cached
test "$(cat broken.exit)" -ne 0 || { echo "the broken schema loaded"; exit 1; }
echo "stale entries fall back to compiling"
