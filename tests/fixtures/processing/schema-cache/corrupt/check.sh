#!/bin/sh
# A damaged entry is refused, never read: the load compiles, rewrites
# the entry, and prints what compiling prints. Damage is a changed
# byte, a cut-short file and an entry that cannot be read at all.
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

# same TAG: TAG printed and exited as the uncached run did.
same() {
    for stream in out err exit; do
        cmp -s "plain.$stream" "$1.$stream" || {
            echo "$1 $stream differs from the uncached run:"
            diff "plain.$stream" "$1.$stream"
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

"$K" vet data --schema main.kdl bad.kdl > plain.out 2> plain.err
echo $? > plain.exit
cached first
same first
set -- cache/*/*.kdlc
test $# -eq 2 || { echo "expected two entries, found $#: $*"; exit 1; }

# One byte of each entry's image changes: the checksum refuses both.
for entry in cache/*/*.kdlc; do
    size=$(wc -c < "$entry")
    { head -c $((size - 40)) "$entry"; printf 'X'; tail -c 39 "$entry"; } > damaged
    cmp -s damaged "$entry" && { echo "the damage changed nothing"; exit 1; }
    mv damaged "$entry"
done
cached flipped
trace flipped "seed: refused corrupt" "seed: compiled" "seed: stored" \
    "schema: refused corrupt" "schema: compiled" "schema: stored"
same flipped
cached restored
trace restored "seed: disk" "schema: disk"
same restored

# Cut short, an entry is refused the same way.
for entry in cache/*/*.kdlc; do
    head -c 20 "$entry" > short
    mv short "$entry"
done
cached truncated
trace truncated "seed: refused corrupt" "seed: compiled" "seed: stored" \
    "schema: refused corrupt" "schema: compiled" "schema: stored"
same truncated

# An entry that cannot be read (here a directory in its place) is
# refused as unreadable, and cannot be replaced: the load still
# compiles and prints what compiling prints.
for entry in cache/*/*.kdlc; do
    rm "$entry"
    mkdir "$entry"
done
cached unreadable
same unreadable
test "$(grep -c 'unwritable (' unreadable.trace)" -eq 2 || { echo "unreadable: expected two unwritable lines"; cat unreadable.trace; exit 1; }
grep -v 'unwritable (' unreadable.trace > kept
mv kept unreadable.trace
trace unreadable "seed: refused unreadable" "seed: compiled" \
    "schema: refused unreadable" "schema: compiled"
echo "damaged entries fall back to compiling"
