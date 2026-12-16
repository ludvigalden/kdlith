#!/bin/sh
# An entry another build of kdlith wrote is never read. Each build
# keeps its entries under a directory named for its identity, so this
# build does not look in another's; and an entry whose header names
# another build is refused even where this build looks.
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

# digest FILE: FILE's SHA-256 in hex, by whichever tool the host has.
digest() {
    if command -v sha256sum > /dev/null 2>&1; then
        sha256sum "$1"
    else
        shasum -a 256 "$1"
    fi
}

# octal HEX: the bytes HEX spells, written with printf's octal escapes.
octal() {
    printf '%s' "$1" | awk '{
        for (i = 1; i <= length($0); i += 2) {
            n = (index("0123456789abcdef", substr($0, i, 1)) - 1) * 16
            n += index("0123456789abcdef", substr($0, i + 1, 1)) - 1
            printf "\\%03o", n
        }
    }'
}

"$K" vet data --schema main.kdl bad.kdl > plain.out 2> plain.err
echo $? > plain.exit
cached first
same first
build=$(ls cache)
other=00000000000000000000000000000000
test "$build" != "$other" || { echo "this build's identity is all zeros"; exit 1; }

# The entries move to a directory another build would own: this build
# misses, compiles and stores under its own, and leaves the other's.
mv "cache/$build" "cache/$other"
cached moved
trace moved "seed: compiled" "seed: stored" "schema: compiled" "schema: stored"
same moved
test -d "cache/$build" || { echo "no entries were stored under $build"; exit 1; }
test "$(ls "cache/$other" | wc -l)" -eq 2 || { echo "the other build's entries changed"; exit 1; }

# An entry is a header (magic, format, the build's identity, the key),
# the recorded reads and the image, then a checksum of all of it. An
# entry whose header names the other build, checksum intact, is refused
# for that alone.
for entry in "cache/$build"/*.kdlc; do
    size=$(wc -c < "$entry")
    test "$(head -c 48 "$entry" | tail -c 32)" = "$build" || {
        echo "$entry: the header does not name $build"; exit 1;
    }
    { head -c 16 "$entry"; printf '%s' "$other"; head -c $((size - 32)) "$entry" | tail -c +49; } > body
    sum=$(digest body | cut -c1-64)
    { cat body; printf "$(octal "$sum")"; } > "$entry"
done
cached foreign
trace foreign "seed: refused other-build" "seed: compiled" "seed: stored" \
    "schema: refused other-build" "schema: compiled" "schema: stored"
same foreign
cached rewritten
trace rewritten "seed: disk" "schema: disk"
same rewritten
echo "another build's entries are never read"
