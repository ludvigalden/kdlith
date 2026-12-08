#!/bin/sh
# The release-build of relmap's reusable workflow: writes into
# RELEASE_DIR the kdlith archives this runner's platform builds, from
# the checked-out release commit. A Linux runner builds the archive of
# its own architecture; the arm64 macOS runner builds both macOS
# archives, its Apple toolchain compiling for either architecture. Each
# archive holds `kdlith` at its top level and nothing else, and is kept
# only when the binary unpacked from it answers `kdlith --version` with
# the release's version (the x86_64 macOS one under Rosetta 2).
#
# Inputs (environment, set by the workflow's build job): RELEASE_DIR,
# RELEASE_VERSION and RELEASE_FILES (the release's file names, one a
# line). cargo, tar and relmap on PATH, or RELMAP_BIN naming relmap;
# relmap gives the binary the version it presents
# (pkg/rs/cli/build.rs).
set -eu

dir="${RELEASE_DIR:?RELEASE_DIR names no directory}"
version="${RELEASE_VERSION:?RELEASE_VERSION names no version}"
files="${RELEASE_FILES:?RELEASE_FILES names no file}"

fail() {
  echo "dist: $*" >&2
  exit 1
}

case "$(uname -s)-$(uname -m)" in
  Linux-x86_64) targets=x86_64-unknown-linux-gnu ;;
  Linux-aarch64 | Linux-arm64) targets=aarch64-unknown-linux-gnu ;;
  Darwin-arm64) targets="aarch64-apple-darwin x86_64-apple-darwin" ;;
  *) fail "kdlith declares no platform built on $(uname -s) $(uname -m)" ;;
esac
for target in $targets; do
  printf '%s\n' "$files" | grep -qxF "kdlith-$version-$target.tar.gz" ||
    fail "the release names no kdlith-$version-$target.tar.gz for this runner's platform"
done

work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
for target in $targets; do
  archive="kdlith-$version-$target.tar.gz"
  if [ "$target" = x86_64-apple-darwin ]; then
    rustup target add "$target"
    # The x86_64 build answers only under Rosetta 2, which a hosted
    # arm64 macOS runner may not have yet; elsewhere it must be there.
    if ! arch -x86_64 /usr/bin/true 2>/dev/null; then
      [ "${GITHUB_ACTIONS:-}" = true ] ||
        fail "Rosetta 2 is not installed; $archive cannot be run to check it"
      softwareupdate --install-rosetta --agree-to-license
    fi
  fi
  cargo build --release --locked -p kdlith-bin --target "$target"
  tar -C "${CARGO_TARGET_DIR:-target}/$target/release" -czf "$work/$archive" kdlith
  rm -rf "$work/smoke"
  mkdir "$work/smoke"
  tar -C "$work/smoke" -xzf "$work/$archive"
  said="$("$work/smoke/kdlith" --version)"
  [ "$said" = "kdlith $version" ] ||
    fail "$archive holds a kdlith that says: $said"
done

mkdir -p "$dir"
for target in $targets; do
  mv "$work/kdlith-$version-$target.tar.gz" "$dir/"
  echo "dist: wrote kdlith-$version-$target.tar.gz"
done
