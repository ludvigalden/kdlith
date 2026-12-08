# gen schema --dry-run against an extern crate whose manifest records
# another definition than the used schema resolves to: the manifest of
# the crate generated from the schema as it stands is rewritten one line
# at a time, and the pristine copy of it is restored between refusals.
"$KDLITH_FX_KDLITH" gen schema inputs/foreign/probe.kdl --crate probe-kdl --out crates/probe-kdl --kdlith-workspace --record-digest >/dev/null
cp crates/probe-kdl/kdlith-manifest pristine-manifest
M=crates/probe-kdl/kdlith-manifest
gen() {
    "$KDLITH_FX_KDLITH" gen schema inputs/host.kdl --source probe=inputs/foreign --crate host-kdl --out crates/host-kdl --kdlith-workspace --extern probe=probe-kdl --dry-run 2>&1
    echo "exit=$?"
}
sed 's/^#@ definition "probe"/#@ definition "other"/' pristine-manifest > $M
gen
sed 's/^#@ definition "probe" version="0"/#@ definition "probe" version="1"/' pristine-manifest > $M
gen
sed 's/^#@ digest ".*"/#@ digest "0000000000000000"/' pristine-manifest > $M
gen
grep -v '^#@ digest' pristine-manifest > $M
gen
cp pristine-manifest $M
gen
