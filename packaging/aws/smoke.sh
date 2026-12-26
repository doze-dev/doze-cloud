#!/usr/bin/env bash
# smoke.sh PROGRAM VERSION: the standalone doze-cloud as somebody who just downloaded it uses it: it says its version, starts
# in an empty folder, answers the real aws CLI with the test keys, serves its console, stops when asked, and has the data
# at the next start. modules-release.yml runs it on each Linux target, tools/release-mac/recipe.ts on the owner's Mac.
# Needs aws and curl. Free ports and a folder of its own; nothing it calls can reach a real AWS account.
set -euo pipefail
[ $# -eq 2 ] || { echo "usage: $0 PROGRAM VERSION" >&2; exit 64; }
program=$(cd "$(dirname "$1")" && pwd)/$(basename "$1")
version=$2
home=$(mktemp -d)
pid=
cleanup() {
  if [ -n "$pid" ]; then kill "$pid" 2>/dev/null || true; fi
  rm -rf "$home"
}
trap cleanup EXIT
fail() { echo "smoke: $1" >&2; cat "$home"/*.log >&2 2>/dev/null || true; exit 1; }

# No profile, no session and no setting of this machine's reaches the CLI or the program.
for v in $(env | cut -d= -f1 | grep -E '^(DOZE_|DOZE_CLOUD_)?AWS_' || true); do unset "$v"; done
: > "$home/none"
export AWS_CONFIG_FILE="$home/none" AWS_SHARED_CREDENTIALS_FILE="$home/none" AWS_EC2_METADATA_DISABLED=true AWS_PAGER=
export NO_COLOR=1 SHELL=/bin/sh

# A name of its own, as in the archive.
mkdir "$home/doze-cloud"
cp "$program" "$home/doze-cloud/doze-cloud"
cd "$home/doze-cloud"

./doze-cloud > "$home/clouds" || fail "without a cloud it does not exit 0"
grep -q 'doze-cloud aws ' "$home/clouds" || fail "without a cloud it does not say how to start one"
[ ! -e doze-cloud-aws-data ] || fail "without a cloud it started one"
./doze-cloud --version > "$home/version"
said=$(head -1 "$home/version")
[ "$said" = "doze-cloud $version" ] || fail "--version says '$said', not 'doze-cloud $version'"
./doze-cloud aws --help > "$home/help"
grep -q 'http://localhost:4566' "$home/help" || fail "--help does not say the address"
if ./doze-cloud aws module >/dev/null 2>&1 </dev/null; then fail "the standalone build has the doze module face"; fi

start() {
  ./doze-cloud aws --listen 127.0.0.1:0 > "$home/out.log" 2> "$home/err.log" &
  pid=$!
  for _ in $(seq 1 100); do
    if grep -q '^ *check it ' "$home/out.log"; then break; fi
    kill -0 "$pid" 2>/dev/null || fail "it did not start"
    sleep 0.1
  done
  endpoint=$(sed -n 's/^ *endpoint  *//p' "$home/out.log")
  console=$(sed -n 's/^ *console  *//p' "$home/out.log")
  [ -n "$endpoint" ] && [ -n "$console" ] || fail "it did not say its address and its console's"
}
stop() {
  kill "$pid"
  wait "$pid" || fail "it did not stop cleanly"
  pid=
}
# The line it prints for another terminal, typed in another folder. Before any call: it names this server, and nothing else.
use() {
  line=$(sed -n 's/^ *use it  *//; s/  in another terminal$//p' "$home/out.log")
  cd /
  eval "$line"
  cd "$home/doze-cloud"
  [ "${AWS_ENDPOINT_URL:-}" = "$endpoint" ] || fail "\`$line\` points at '${AWS_ENDPOINT_URL:-}', not $endpoint"
}

start
use
cat "$home/out.log"
aws sqs create-queue --queue-name smoke >/dev/null || fail "create-queue"
aws s3 mb s3://smoke >/dev/null || fail "s3 mb"
echo "kept" | aws s3 cp - s3://smoke/note.txt || fail "s3 cp"
curl -fsS -o "$home/page" "$console/" || fail "the console does not answer"
grep -qi '<title>' "$home/page" || fail "the console serves no page"
stop

start
use
aws sqs list-queues --output text > "$home/queues" || fail "list-queues"
grep -q '/smoke$' "$home/queues" || fail "the queue is gone after a restart"
[ "$(aws s3 cp s3://smoke/note.txt -)" = kept ] || fail "the object is gone after a restart"
stop
echo "smoke: $said starts, answers the aws CLI, serves its console, and keeps its data"
