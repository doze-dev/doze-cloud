#!/usr/bin/env bash
# The workspace check (ci.yml `check` on Linux, `macos-check` on macOS): format, lint, test, the generated model crates,
# file sizes, fuzz markers and the docs, over every crate. doze-cloud runs all of it on every change (no planner: the
# repository is one product).
#
#   CI_PLATFORM_ONLY  true on macOS: only what can differ by platform (lint and tests); the platform-free checks
#                     (fmt, generated files, size, fuzz markers, docs) are Linux's
set -euo pipefail
step() { echo "::endgroup::"; echo "::group::$*"; "$@"; }
platform_only=${CI_PLATFORM_ONLY:-false}
echo "::group::start"

if [ "$platform_only" != true ]; then step cargo fmt --all --check; fi

step cargo clippy --workspace --all-targets -- -D warnings
step cargo test --workspace

if [ "$platform_only" != true ]; then
  # The generated aws-model crates are what the models and overlays produce (docs/port/aws/PLAN.md, rule 11).
  step cargo xtask codegen --check
  # No source file grows past the hard size limit (xtask lint-size), and every parser has a fuzz target.
  step cargo xtask lint-size
  step cargo xtask fuzz-check
  # Public docs build without broken links.
  RUSTDOCFLAGS="-D warnings" step cargo doc --workspace --no-deps
fi
echo "::endgroup::"
