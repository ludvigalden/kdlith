#!/bin/sh
# Every verb that loads a schema prints the same bytes and exits the
# same whether the definitions it reads under come from compiling, from
# a cache directory filling up, or from that directory filled. The
# directory is named here, so a KDLITH_SCHEMA_CACHE the run inherits
# never reaches the uncached runs.
K="$KDLITH_FX_KDLITH"
META="$KDLITH_FX_REPO/pkg/kdl/schemas/schema/schema.kdl"
unset KDLITH_SCHEMA_CACHE KDLITH_SCHEMA_CACHE_TRACE

# run TAG CASE ARGS...: run kdlith, keeping its streams and exit status.
run() {
    tag=$1 case=$2
    shift 2
    "$K" "$@" > "$tag.$case.out" 2> "$tag.$case.err"
    echo $? > "$tag.$case.exit"
}

# all TAG: run every case once under TAG.
all() {
    run "$1" good vet data --schema main.kdl good.kdl
    run "$1" bad vet data --schema main.kdl bad.kdl
    run "$1" schema vet schema main.kdl
    run "$1" types list types --schema main.kdl
    run "$1" meta vet data --meta-schema "$META" --schema main.kdl bad.kdl
    run "$1" meta-schema vet schema --meta-schema "$META" main.kdl
}

all plain
KDLITH_SCHEMA_CACHE=cache all filling
KDLITH_SCHEMA_CACHE=cache all filled

for case in good bad schema types meta meta-schema; do
    for tag in filling filled; do
        for stream in out err exit; do
            cmp -s "plain.$case.$stream" "$tag.$case.$stream" || {
                echo "$case: $tag $stream differs from the uncached run:"
                diff "plain.$case.$stream" "$tag.$case.$stream"
                exit 1
            }
        done
    done
done
test "$(cat plain.good.exit)" -eq 0 || { echo "good: exit $(cat plain.good.exit)"; exit 1; }
test "$(cat plain.bad.exit)" -eq 1 || { echo "bad: exit $(cat plain.bad.exit)"; exit 1; }
grep -q '^error\[KDLITH-BND001\]' plain.bad.err || { echo "bad: no KDLITH-BND001"; exit 1; }

# The filled directory served every load: the seed, the --meta-schema
# and each schema come from disk, and nothing compiles.
KDLITH_SCHEMA_CACHE=cache KDLITH_SCHEMA_CACHE_TRACE=1 \
    "$K" vet data --meta-schema "$META" --schema main.kdl bad.kdl > traced.out 2> traced.err
printf 'kdlith: schema cache: meta-schema: disk\nkdlith: schema cache: schema: disk\n' > want
grep '^kdlith: schema cache: ' traced.err > got
cmp -s want got || { echo "the filled cache did not serve every load:"; cat got; exit 1; }
grep -v '^kdlith: schema cache: ' traced.err > untraced.err
cmp -s plain.meta.err untraced.err || { echo "the trace changed the diagnostics"; exit 1; }
cmp -s plain.meta.out traced.out || { echo "the trace changed stdout"; exit 1; }

# The entries sit in one directory named for this build.
builds=$(ls cache)
case "$builds" in
    *[!0-9a-f]* | "") echo "cache holds more than one build directory: $builds"; exit 1 ;;
esac
test ${#builds} -eq 32 || { echo "build directory $builds is not 32 hex digits"; exit 1; }
echo "cached and compiled loads agree"
