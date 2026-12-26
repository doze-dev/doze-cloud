#!/bin/sh
# render.sh VERSION CHECKSUMS OUT: the Homebrew formula of a release, OUT (doze-cloud.rb), from doze-cloud.rb.tmpl: the
# version, and each archive's sha256 from CHECKSUMS (the checksums.txt packaging/aws/archives.sh wrote). The release
# workflow runs it and puts OUT on the release. It does not go to doze-dev/homebrew-tap by itself: docs/releasing.md.
set -eu
[ $# -eq 3 ] || { echo "usage: $0 VERSION CHECKSUMS OUT" >&2; exit 64; }
version=$1 sums=$2 out=$3
here=$(cd "$(dirname "$0")" && pwd)
echo "$version" | grep -Eq '^[0-9]+\.[0-9]+\.[0-9]+$' || { echo "$0: VERSION is X.Y.Z, not $version" >&2; exit 64; }
sum() {
  s=$(awk -v f="doze-cloud_${version}_$1.tar.gz" '$2 == f { print $1 }' "$sums")
  echo "$s" | grep -Eq '^[0-9a-f]{64}$' || { echo "$0: $sums has no doze-cloud_${version}_$1.tar.gz" >&2; exit 1; }
  echo "$s"
}
mac=$(sum darwin_arm64)
amd=$(sum linux_amd64)
arm=$(sum linux_arm64)
sed -e "s/__VERSION__/$version/g" -e "s/__SHA_DARWIN_ARM64__/$mac/" -e "s/__SHA_LINUX_AMD64__/$amd/" \
  -e "s/__SHA_LINUX_ARM64__/$arm/" "$here/doze-cloud.rb.tmpl" > "$out"
if grep -n '__[A-Z0-9_]*__' "$out"; then echo "$0: a placeholder was left in $out" >&2; exit 1; fi
