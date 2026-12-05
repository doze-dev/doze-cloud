#!/usr/bin/env bash
# The aws module's face against the real aws CLI (ci.yml `modules` on Linux, `macos-modules` on macOS): doze-aws booted
# as doze boots a module, answering the CLI through the address doze grants. DOZE_ACCEPTANCE turns a missing CLI into a
# failure, so a skip cannot pass for a pass; a release's `--accepted` may only come from here.
# Usage: modules.sh <target triple>.
set -euo pipefail
TARGET=${1:?usage: modules.sh <target triple>}
step() { echo "::endgroup::"; echo "::group::$*"; "$@"; }
echo "::group::start"
export DOZE_ACCEPTANCE=1
echo "target: $TARGET"
tmp=${RUNNER_TEMP:-${TMPDIR:-/tmp}}

echo "::endgroup::"; echo "::group::the aws CLI"
if ! command -v aws >/dev/null; then
  if [ "$(uname -s)" = Linux ]; then
    curl -fsSL "https://awscli.amazonaws.com/awscli-exe-linux-$(uname -m).zip" -o "$tmp/awscli.zip"
    unzip -q -o "$tmp/awscli.zip" -d "$tmp" && sudo "$tmp/aws/install" >/dev/null
  else
    brew install awscli >/dev/null
  fi
fi
aws --version

step cargo test -p doze-aws --test module_boot --test module_godata --no-fail-fast -- --nocapture
echo "::endgroup::"
