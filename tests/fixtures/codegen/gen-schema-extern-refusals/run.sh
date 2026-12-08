# gen schema with extern crates: what shares a dependency line, what is
# refused, and what only warns. The used schemas' crates are generated
# first, each with --record-digest, as members beside the host's output.
KD="$KDLITH_FX_KDLITH"
$KD gen schema inputs/foreign/probe.kdl --crate probe-kdl --out crates/probe-kdl --kdlith-workspace --record-digest >/dev/null
$KD gen schema inputs/foreign/other.kdl --crate other-kdl --out crates/other-kdl --kdlith-workspace --record-digest >/dev/null
mkdir -p 'crates/we"ird\dir'
$KD gen schema inputs/foreign/probe.kdl --crate probe-kdl --out 'crates/we"ird\dir' --kdlith-workspace --record-digest >/dev/null
gen() {
    schema="$1"
    shift
    "$KDLITH_FX_KDLITH" gen schema "inputs/$schema.kdl" --source probe=inputs/foreign --crate host-kdl --out crates/host-kdl --dry-run "$@" 2>&1
    echo "exit=$?"
}
echo "--- two namespaces, one crate"
$KD gen schema inputs/twice.kdl --source probe=inputs/foreign --crate twice-kdl --out crates/twice-kdl --kdlith-workspace --extern one=probe-kdl --extern two=probe-kdl >/dev/null
echo "dependency lines: $(grep -c '^probe-kdl' crates/twice-kdl/Cargo.toml)"
grep '^probe-kdl' crates/twice-kdl/Cargo.toml
echo "--- one crate, two spellings"
gen twice --kdlith-workspace --extern one=probe-kdl --extern two=probe-kdl --extern-path two=../probe-kdl
echo "--- one type of one crate through two namespaces"
gen same --kdlith-workspace --extern one=probe-kdl --extern two=probe-kdl | grep -v '^  '
echo "--- a reused type named like a declared one"
gen shadow --kdlith-workspace --extern probe=probe-kdl
echo "--- two reused types of one name"
gen clash --kdlith-workspace --extern probe=probe-kdl --extern other=other-kdl
echo "--- a reused type in an inline union"
gen union --kdlith-workspace --extern probe=probe-kdl
echo "--- an extern no use declares"
gen none --kdlith-workspace --extern probe=probe-kdl
echo "--- an extern of a raw-only use"
gen raw --kdlith-workspace --extern probe=probe-kdl
echo "--- a crate name that is no package name"
gen twice --kdlith-workspace --extern one=Bad.Name --extern two=probe-kdl
echo "--- an extern path to escape"
$KD gen schema inputs/twice.kdl --source probe=inputs/foreign --crate esc-kdl --out crates/esc-kdl --kdlith-path .. --extern one=probe-kdl --extern two=probe-kdl --extern-path 'one=../we"ird\dir' --extern-path 'two=../we"ird\dir' >/dev/null
grep '^probe-kdl' crates/esc-kdl/Cargo.toml
echo "--- raw-only generates the same with --extern"
$KD gen schema inputs/raw.kdl --source probe=inputs/foreign --crate raw-kdl --out crates/raw-a --kdlith-workspace >/dev/null
$KD gen schema inputs/raw.kdl --source probe=inputs/foreign --crate raw-kdl --out crates/raw-b --kdlith-workspace --extern probe=probe-kdl >/dev/null
diff -r crates/raw-a crates/raw-b && echo identical
echo "--- crate version workspace without the workspace"
gen twice --crate-version workspace --extern one=probe-kdl --extern two=probe-kdl
