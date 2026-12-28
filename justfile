# doze-cloud tasks. `just` lists them. Each recipe is a name for a command this repo already runs (cargo xtask, the CI
# scripts in .github/ci, the console's bun workspace); the commands stay the source of truth, so CI and `just` cannot
# drift.

set shell := ["bash", "-euo", "pipefail", "-c"]

# List the recipes.
default:
    @just --list --unsorted

# ── Everyday ────────────────────────────────────────────────────────────────────────────────────────────────────────

# A full pass stamps the tree it checked, which the pre-push hook looks for (`just hooks`).
# The pre-push checks (fmt, clippy, codegen, lint-size, fuzz-check, tests). Push only when this exits 0.
gates *args:
    cargo xtask gates {{ args }}

# CI has no macOS job. What passes is stamped beside the tree, which the pre-push hook looks for.
# What this branch needs checked on a Mac: lint and tests, and the module against the real aws CLI. `--all`: every part.
mac-check *args:
    cargo xtask mac-check {{ args }}

# The gates without the slow steps.
quick:
    cargo xtask gates --quick

# Format everything.
fmt:
    cargo fmt

# pre-commit checks the format; pre-push refuses a tree the gates have not passed (`DOZE_SKIP_GATES=1 git push`
# bypasses it), and one that could reach macOS and `just mac-check` has not passed (`DOZE_SKIP_MAC=1`). `git config --unset core.hooksPath` opts out.
# Opt in to the committed git hooks (.githooks).
hooks:
    git config core.hooksPath .githooks

# Clippy as CI runs it.
lint:
    cargo clippy --workspace --all-targets -- -D warnings

# Tests: the whole workspace, or one crate (`just test aws-sqs`), extra args passed to cargo.
test crate="" *args:
    if [ -z "{{ crate }}" ]; then cargo test --workspace {{ args }}; else cargo test -p {{ crate }} {{ args }}; fi

# Type-check a crate (or the workspace) without building it.
check crate="":
    if [ -z "{{ crate }}" ]; then cargo check --workspace --all-targets; else cargo check -p {{ crate }} --all-targets; fi

# ── CI, locally ─────────────────────────────────────────────────────────────────────────────────────────────────────

# CI's `check` job: fmt, clippy, tests, codegen, sizes, fuzz markers, docs.
ci-check:
    .github/ci/check.sh

# CI's `modules` job: the aws module boots and answers the aws CLI on this machine's target.
ci-modules target=`rustc -vV | sed -n 's/^host: //p'`:
    .github/ci/modules.sh {{ target }}

# The release size, package count and idle memory of doze-cloud and the standalone download, against xtask/weight-limits.txt.
weight:
    cargo xtask weight doze-cloud doze-cloud-alone

# Regenerate the aws-model crates from the models.
generate:
    cargo xtask codegen

# Fail if the aws-model crates are stale (CI's check).
generate-check:
    cargo xtask codegen --check

# Score a server against the AWS recordings (`just conformance --cmd 'target/debug/doze-cloud aws --listen {addr} --data-dir {data} --account 111122223333'`).
conformance *args:
    cargo xtask conformance {{ args }}

# ── Fuzzing (nightly, cargo-fuzz) ───────────────────────────────────────────────────────────────────────────────────

# Every fuzz target, by crate.
fuzz-list:
    for d in crates/*/fuzz; do c=${d#crates/}; echo "${c%/fuzz}: $(ls $d/fuzz_targets | sed 's/\.rs$//' | tr '\n' ' ')"; done

# Fuzz one target for a while, from its seeds (`just fuzz aws-yaml fuzz_yaml 60`).
fuzz crate target seconds="30":
    cd crates/{{ crate }}/fuzz && mkdir -p corpus/{{ target }} && \
      seeds=$([ -d seeds/{{ target }} ] && echo seeds/{{ target }} || true) && \
      cargo +nightly fuzz run {{ target }} corpus/{{ target }} $seeds -- -max_total_time={{ seconds }}

# Every marked parser has a fuzz target.
fuzz-check:
    cargo xtask fuzz-check

# ── Release build ───────────────────────────────────────────────────────────────────────────────────────────────────

# doze-cloud as the registry ships it (its own size profile; the version it prints comes from DOZE_CLOUD_VERSION).
build-aws version="":
    DOZE_CLOUD_VERSION="{{ version }}" cargo build --locked --profile release-aws -p doze-cloud

# The standalone download's program: the same without the doze module face.
build-alone version="":
    DOZE_CLOUD_VERSION="{{ version }}" cargo build --locked --profile release-aws -p doze-cloud --no-default-features

# ── The console (bun) ───────────────────────────────────────────────────────────────────────────────────────────────

# Install the console's packages as CI does.
web-install:
    cd console && bun install --frozen-lockfile

# The aws console and the shared UI (console/): build the embedded bundle, then lint and test.
aws-web:
    cd console && bun run build && bun run lint && bun run test

# The aws console's browser tests (Firefox, WebKit, Chromium) against a debug doze-cloud.
aws-e2e:
    cargo build -p doze-cloud
    cd console && bun run e2e

# The aws console's dev server with hot reload.
web-dev:
    cd console/apps/aws && bun run dev

# ── GitHub ──────────────────────────────────────────────────────────────────────────────────────────────────────────

# Start CI on a branch, every job (CI is manual: main is protected and `all-green` must pass).
ci-run branch=`git branch --show-current`:
    gh workflow run ci --ref {{ branch }}

# What CI would run for this branch against origin/main (tools/ci-plan).
ci-plan *args:
    bun tools/ci-plan/plan.ts {{ args }}

# The newest CI runs of a branch.
ci-status branch=`git branch --show-current`:
    gh run list --workflow ci --branch {{ branch }} --limit 5

# What is in the merge queue.
queue:
    gh api graphql -f query='{repository(owner:"doze-dev",name:"doze-cloud"){mergeQueue(branch:"main"){entries(first:20){nodes{position state pullRequest{number title}}}}}}' \
      --jq '.data.repository.mergeQueue.entries.nodes[] | "\(.position)  #\(.pullRequest.number)  \(.state)  \(.pullRequest.title)"'

# The aws module's newest published tag.
module-tags:
    git fetch -q --tags origin
    git tag -l 'module/aws/v*' --sort=-v:refname | head -1

# ── Cleanup ─────────────────────────────────────────────────────────────────────────────────────────────────────────
# These delete only what git ignores: a path is deleted when `git check-ignore` says it is ignored and no tracked file
# is inside it. Each lists what it would delete, with sizes, then asks; a last argument `yes` skips the question.

# What the cleanup recipes would free, biggest first (deletes nothing).
clean-sizes:
    @for p in target target-* crates/*/fuzz/target crates/*/fuzz/corpus crates/*/fuzz/artifacts console/node_modules console/*/*/node_modules; do \
      if [ -e "$p" ]; then du -sh "$p" 2>/dev/null; fi; done | sort -rh | head -25

# The workspace's build output (target/).
clean yes="": (_clean yes "target")

# Test leftovers: Playwright results and reports, the console's .tmp, TypeScript build info.
clean-tests yes="": (_clean yes "console/*test-results" "console/*playwright-report" "console/*.tmp" "console/*.tsbuildinfo")

# The fuzz targets' builds, grown corpora and crash artifacts (the committed seeds stay).
clean-fuzz yes="": (_clean yes "crates/*/fuzz/target" "crates/*/fuzz/corpus" "crates/*/fuzz/artifacts")

# Other build folders: any target-<name> beside target/.
clean-extra yes="": (_clean yes "target-*")

# The console's installed packages (`just web-install` brings them back).
clean-node yes="": (_clean yes "console/*node_modules")

# Everything git ignores in this checkout, all of the above at once (`git clean -X`).
clean-all yes="":
    #!/usr/bin/env bash
    set -euo pipefail
    list=$(git clean -ndX | sed 's/^Would remove //')
    if [ -z "$list" ]; then echo "nothing to clean"; exit 0; fi
    echo "$list" | sed 's/^/  /'
    if [ "{{ yes }}" != "yes" ]; then
      read -r -p "Delete these $(echo "$list" | wc -l | tr -d ' ')? [y/N] " a
      if [ "$a" != "y" ] && [ "$a" != "Y" ]; then echo "kept"; exit 0; fi
    fi
    git clean -fdX

# Worktrees of this repository, each with its branch, marked when that branch is already in origin/main.
worktrees:
    #!/usr/bin/env bash
    set -euo pipefail
    git fetch -q origin
    git worktree list --porcelain | awk '/^worktree /{w=$2} /^branch /{b=$2; sub("refs/heads/","",b); print w" "b} /^detached/{print w" (detached)"}' |
      while read -r w b; do
        m=""
        if [ "$b" != "(detached)" ] && git merge-base --is-ancestor "$b" origin/main 2>/dev/null; then m="  (in main)"; fi
        echo "$w  $b$m"
      done

# Forget worktrees whose folder is already gone (removes nothing on disk).
worktrees-prune:
    git worktree prune -v

# Finds what matches the patterns (find's -path: `*` also spans folders), keeps what git ignores and holds no tracked
# file, lists it with sizes, asks (unless `yes`), then deletes it. A search starts at the pattern's first folder, so
# `crates/*/fuzz/target` never walks target/.
[positional-arguments]
[private]
_clean yes +patterns:
    #!/usr/bin/env bash
    set -euo pipefail
    shift # $1 is `yes`; the rest are the patterns, one argument each
    found=()
    for pat in "$@"; do
      top=${pat%%/*}
      case "$top" in
        *'*'*) start=. depth=(-maxdepth 1) ;;
        *) start=$top depth=() ;;
      esac
      [ -e "$start" ] || continue
      # A search never walks into node_modules or target unless the pattern names them.
      skip=()
      case "$pat" in *node_modules*) ;; *) skip+=(-name node_modules -o) ;; esac
      case "$pat" in *target*) ;; *) skip+=(-name target -o) ;; esac
      skip+=(-false)
      while IFS= read -r m; do
        m=${m#./}
        git check-ignore -q -- "$m" || continue
        [ -z "$(git ls-files -- "$m" | head -1)" ] || continue
        found+=("$m")
      done < <(find "$start" ${depth[@]+"${depth[@]}"} \( -path "./$pat" -o -path "$pat" \) -prune -print -o \( "${skip[@]}" \) -prune 2>/dev/null)
    done
    if [ ${#found[@]} -eq 0 ]; then echo "nothing to clean"; exit 0; fi
    # What sits inside something already found goes with it.
    kept=()
    for m in "${found[@]}"; do
      inside=0
      for o in "${found[@]}"; do case "$m" in "$o"/*) inside=1 ;; esac; done
      if [ $inside -eq 0 ]; then kept+=("$m"); fi
    done
    found=("${kept[@]}")
    du -sh "${found[@]}" 2>/dev/null | sed 's/^/  /'
    if [ "{{ yes }}" != "yes" ]; then
      read -r -p "Delete these ${#found[@]}? [y/N] " a
      if [ "$a" != "y" ] && [ "$a" != "Y" ]; then echo "kept"; exit 0; fi
    fi
    rm -rf -- "${found[@]}"
    echo "deleted ${#found[@]}"

# A release's macOS files, built and checked on this Mac: `just release-mac module/aws/vX.Y.Z [--upload]`, or `--dry-run`.
release-mac *args:
    bun tools/release-mac/release-mac.ts {{ args }}
