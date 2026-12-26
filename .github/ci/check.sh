#!/usr/bin/env bash
# The workspace check (ci.yml `check` on Linux, `cargo xtask mac-check` on a Mac): format, lint, test, the generated model crates,
# file sizes, fuzz markers and the docs. On Linux it needs bun on PATH (the planner's own tests).
#
# With no settings it checks everything (a person's run, the merge queue, the nightly run). CI's plan narrows a pull
# request's run (tools/ci-plan):
#   CI_SCOPE          all (default) | crates | none (no Rust step: only the steps that read no crate)
#   CI_CRATES         with CI_SCOPE=crates, `-p a -p b …`: lint, test and document only these crates (every crate the
#                     change reaches); a step of one crate's own runs when that crate is among them
#   CI_PLATFORM_ONLY  true on macOS: only what can differ by platform (lint and tests); the platform-free checks
#                     (the planner, fmt, generated files, size, fuzz markers, docs) are Linux's
set -euo pipefail
step() { echo "::endgroup::"; echo "::group::$*"; "$@"; }
scope=${CI_SCOPE:-all}
read -r -a crates <<< "${CI_CRATES:-}"
platform_only=${CI_PLATFORM_ONLY:-false}
# Whether a crate whose name starts with this is among those this run checks.
has() { [ "$scope" = all ] || { [ "$scope" = crates ] && [[ " ${CI_CRATES:-}" == *" -p $1"* ]]; }; }
echo "::group::start"
echo "scope: $scope ${CI_CRATES:-}"

if [ "$platform_only" != true ]; then
  # The planner's rules do what their tests say, and what it assumes of the code holds (its crate graph is cargo's; every
  # path a crate reads outside its folder is tied to it; every model has its generated crate).
  step bun test tools/ci-plan
  step bun tools/ci-plan/guard.ts
  # What the Mac refuses to build or upload, and what the release workflow refuses to publish.
  # (`./`: without it bun looks for tests in the whole checkout, a full target/ included, and runs out of files.)
  step bun test ./tools/release-mac
  step cargo fmt --all --check
fi

if [ "$scope" = all ]; then
  step cargo clippy --workspace --all-targets -- -D warnings
  step cargo test --workspace
elif [ "$scope" = crates ]; then
  step cargo clippy "${crates[@]}" --all-targets -- -D warnings
  step cargo test "${crates[@]}"
fi

# The runs above build doze-cloud with the doze module face. The standalone download is the same without it.
if has doze-cloud; then
  step cargo clippy -p doze-cloud --no-default-features --all-targets -- -D warnings
  step cargo test -p doze-cloud --no-default-features --bins --test first_run
fi

if [ "$platform_only" != true ]; then
  # The generated aws-model crates are what the models and overlays produce (docs/port/aws/PLAN.md, rule 11). A change to
  # a model or to the generator puts every aws-model crate among the checked ones (tools/ci-plan/rules.ts GENERATORS),
  # and so does a generated file edited by hand.
  if has aws-model- || has codegen; then step cargo xtask codegen --check; fi
  # No source file grows past the size limit (xtask lint-size), and every parser has a fuzz target.
  step cargo xtask lint-size
  step cargo xtask fuzz-check
  # Public docs build without broken links.
  if [ "$scope" = all ]; then
    RUSTDOCFLAGS="-D warnings" step cargo doc --workspace --no-deps
  elif [ "$scope" = crates ]; then
    RUSTDOCFLAGS="-D warnings" step cargo doc "${crates[@]}" --no-deps
  fi
fi
echo "::endgroup::"
