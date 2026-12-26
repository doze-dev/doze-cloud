#!/usr/bin/env bash
# archives.sh VERSION BIN OUT TARGET...: the standalone download of doze-cloud. For each Rust target it packs
# BIN/doze-cloud-TARGET as OUT/doze-cloud_VERSION_<system>.tar.gz (one folder: the program `doze-cloud`, README.md, LICENSE,
# NOTICE), then writes OUT/checksums.txt over all of them. modules-release.yml's `standalone` job runs it.
set -euo pipefail
[ $# -ge 4 ] || { echo "usage: $0 VERSION BIN OUT TARGET..." >&2; exit 64; }
version=$1 bin=$2 out=$3
shift 3
echo "$version" | grep -Eq '^[0-9]+\.[0-9]+\.[0-9]+$' || { echo "$0: VERSION is X.Y.Z, not $version" >&2; exit 64; }
root=$(cd "$(dirname "$0")/../.." && pwd)
# macOS's tar would put each file's extended attributes beside it.
export COPYFILE_DISABLE=1
stage=$(mktemp -d)
trap 'rm -rf "$stage"' EXIT
mkdir -p "$out"
for target in "$@"; do
  case "$target" in
    aarch64-apple-darwin) system=darwin_arm64 ;;
    x86_64-unknown-linux-gnu) system=linux_amd64 ;;
    aarch64-unknown-linux-gnu) system=linux_arm64 ;;
    *) echo "$0: no download is made for $target" >&2; exit 64 ;;
  esac
  name="doze-cloud_${version}_$system"
  mkdir "$stage/$name"
  install -m 0755 "$bin/doze-cloud-$target" "$stage/$name/doze-cloud"
  install -m 0644 "$root/LICENSE" "$root/NOTICE" "$root/packaging/aws/README.md" "$stage/$name/"
  tar -C "$stage" -czf "$out/$name.tar.gz" "$name"
done
cd "$out"
if command -v sha256sum >/dev/null; then sha256sum -- *.tar.gz; else shasum -a 256 -- *.tar.gz; fi > checksums.txt
cat checksums.txt
