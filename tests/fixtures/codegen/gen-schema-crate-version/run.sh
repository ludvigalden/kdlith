# gen schema --crate-version, run from the scenario copy: the extern
# crate the host reuses is generated first, then the host under each
# spelling of the version.
"$KDLITH_FX_KDLITH" gen schema inputs/foreign/probe.kdl --crate probe-kdl --out crates/probe-kdl --kdlith-workspace --record-digest >/dev/null
gen() {
    out=$1
    shift
    "$KDLITH_FX_KDLITH" gen schema inputs/host.kdl --source probe=inputs/foreign --crate host-kdl --out "crates/$out" --extern probe=probe-kdl --extern-path probe=../probe-kdl "$@" 2>&1
    echo "exit=$?"
}
gen literal --crate-version 2.3.4 --kdlith-path ..
grep -x 'version = "2.3.4"' crates/literal/Cargo.toml
gen inherited --crate-version workspace --kdlith-workspace
grep -x 'version.workspace = true' crates/inherited/Cargo.toml
gen plain --kdlith-path ..
grep -x 'version = "[0-9][0-9.]*"' crates/plain/Cargo.toml | grep -vx 'version = "2.3.4"'
gen refused --crate-version workspace --kdlith-path ..
ls crates
gen literal --crate-version 2.3.4 --kdlith-path .. --check
gen literal --kdlith-path .. --check
