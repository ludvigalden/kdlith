# gen schema --dry-run with an extern crate nothing finds. The crate
# exists once, outside the workspace members, under stash/.
"$KDLITH_FX_KDLITH" gen schema inputs/foreign/probe.kdl --crate probe-kdl --out stash/probe-kdl --kdlith-workspace --record-digest >/dev/null
mkdir -p crates/other-kdl
printf '[package]\nname = "other-kdl"\n' > crates/other-kdl/Cargo.toml
gen() {
    "$KDLITH_FX_KDLITH" gen schema inputs/host.kdl --source probe=inputs/foreign --crate host-kdl --out crates/host-kdl --dry-run "$@" 2>&1
    echo "exit=$?"
}
gen --kdlith-workspace --extern probe=probe-kdl
gen --kdlith-path .. --extern probe=probe-kdl
gen --kdlith-workspace --extern probe=probe-kdl --extern-path probe=../absent
gen --kdlith-workspace --extern probe=probe-kdl --extern-path probe=../other-kdl
gen --kdlith-workspace --extern probe=probe-kdl --extern-path probe=../../stash/probe-kdl
