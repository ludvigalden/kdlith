#!/bin/sh
# Run the kdlith under test with a standard error that fails to write.
K="$KDLITH_FX_KDLITH"

fail() {
	echo "$1"
	exit 1
}

# Run "$@" with standard error on fd 4 and judge its exit and its output.
judge() {
	name=$1 expected=$2
	shift 2
	"$@" >said 2>/dev/null
	cp said want
	"$@" >said 2>&4
	status=$?
	test "$status" -eq "$expected" ||
		fail "$where, $name: exit $status, expected $expected"
	cmp -s want said || fail "$where, $name: standard output differs"
}

judge_all() {
	judge "vet data with errors" 1 "$K" vet data --schema schema.kdl wrong.kdl
	judge "a clean export" 0 "$K" export --schema schema.kdl \
		--emit roots --format ndjson right.kdl
	judge "a usage error" 2 "$K" vet data --no-such-option
	judge "a missing file" 1 "$K" vet data --schema schema.kdl absent.kdl
}

if [ -c /dev/full ]; then
	where="a full device"
	exec 4>/dev/full
	judge_all
	exec 4>&-
fi

# A pipe whose only reader has closed it before the run writes.
where="a closed pipe"
mkfifo closed
exec 3<>closed
exec 4>closed
exec 3<&-
judge_all
exec 4>&-

# A non-blocking pipe, more than it holds, and a reader that comes late.
i=0
while [ $i -lt 2000 ]; do
	echo "item $i count=\"no\""
	i=$((i + 1))
done >many.kdl
"$K" vet data --max-diagnostics all --schema schema.kdl many.kdl >/dev/null 2>all
test "$(wc -c <all)" -gt 131072 || fail "too little to fill a pipe"
{
	perl -MFcntl -e 'fcntl(STDERR, F_SETFL, O_WRONLY | O_NONBLOCK) or die; exec @ARGV' \
		"$K" vet data --max-diagnostics all --schema schema.kdl many.kdl 2>&1 >/dev/null
	echo $? >status
} | {
	sleep 1
	cat >late
}
test "$(cat status)" -eq 1 || fail "a late reader: exit $(cat status), expected 1"
cmp -s all late || fail "a late reader: $(wc -c <late) of $(wc -c <all) bytes arrived"

echo "standard error as declared"
