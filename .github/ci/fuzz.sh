#!/usr/bin/env bash
# Fuzz every target of the given crates (ci.yml `fuzz`): each crates/<crate>/fuzz workspace's targets, found on disk, so a
# new target is fuzzed without anyone listing it. All of them build into one target folder, so a dependency they share is
# compiled once (and cached by the nightly run).
#
#   .github/ci/fuzz.sh <seconds per target> <crate>...     or "all" for every crate with a fuzz workspace
#
# Needs a nightly toolchain and cargo-fuzz. A target's input size, extra corpora and libFuzzer flags are below; the rest take
# 64 KiB inputs and their seeds/<target> folder when there is one.
set -euo pipefail
secs=${1:?usage: fuzz.sh <seconds> <crate>... | all}
shift
root=$(cd "$(dirname "$0")/../.." && pwd)
target_dir="$root/target/fuzz"
# The host's own triple: a prebuilt cargo-fuzz (a static musl binary) would otherwise build for its own, which the
# toolchain has no standard library for.
host=$(rustc -vV | sed -n 's/^host: //p')

crates=("$@")
if [ "${crates[*]:-}" = "all" ] || [ "${#crates[@]}" -eq 0 ]; then
  crates=()
  for d in "$root"/crates/*/fuzz; do [ -f "$d/Cargo.toml" ] && crates+=("$(basename "$(dirname "$d")")"); done
fi

# A target's libFuzzer flags, by <crate>/<target>: every aws target takes 64 KiB inputs today.
flags() {
  case "$1" in
    *) echo "-max_len=65536" ;;
  esac
}
# Corpora beyond corpus/<target> and seeds/<target>, relative to the fuzz folder (none today).
extra() {
  case "$1" in
    *) ;;
  esac
}

failed=()
for c in "${crates[@]}"; do
  dir="$root/crates/$c/fuzz"
  [ -f "$dir/Cargo.toml" ] || { echo "crates/$c has no fuzz workspace"; exit 1; }
  echo "::group::$c"
  # A fuzz workspace has no lock of its own, so cargo would resolve the newest of everything (a rustls release that
  # deprecated an API the crate uses failed every target under -D warnings). Start from the workspace's lock instead:
  # the fuzzers then build the versions doze ships, and cargo adds only what the fuzz crate alone needs.
  [ -f "$dir/Cargo.lock" ] || cp "$root/Cargo.lock" "$dir/Cargo.lock"
  targets=$(cd "$dir" && cargo fuzz list)
  for t in $targets; do
    corpora=("corpus/$t")
    mkdir -p "$dir/corpus/$t"
    [ -d "$dir/seeds/$t" ] && corpora+=("seeds/$t")
    for e in $(extra "$c/$t"); do corpora+=("$e"); done
    # shellcheck disable=SC2046
    if ! (cd "$dir" && cargo fuzz run --target "$host" --target-dir "$target_dir" "$t" "${corpora[@]}" -- -max_total_time="$secs" $(flags "$c/$t")); then
      failed+=("$c/$t")
      echo "::error::fuzz target $c/$t failed (a crash leaves its input in crates/$c/fuzz/artifacts/$t, uploaded with this run)"
    fi
  done
  echo "::endgroup::"
done
if [ "${#failed[@]}" -gt 0 ]; then
  echo "failed: ${failed[*]}"
  exit 1
fi
