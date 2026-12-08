# gen schema --check after the used schema changed. The extern crate is
# regenerated from the changed schema, so the extern crate and the used
# schema agree; the host crate, generated before, does not: its manifest
# records the digest of the schema as it was.
KDLITH="$KDLITH_FX_KDLITH"
"$KDLITH" gen schema inputs/foreign/probe.kdl --crate probe-kdl --out crates/probe-kdl --kdlith-workspace --record-digest >/dev/null
host() {
    "$KDLITH" gen schema inputs/host.kdl --source probe=inputs/foreign --crate host-kdl --out crates/host-kdl --kdlith-workspace --extern probe=probe-kdl "$@" 2>&1
    echo "exit=$?"
}
host
host --check
sed -i 's/member mobile/member mobile\n            member tablet/' inputs/foreign/probe.kdl
"$KDLITH" gen schema inputs/foreign/probe.kdl --crate probe-kdl --out crates/probe-kdl --kdlith-workspace --record-digest >/dev/null
host --check
host
host --check
