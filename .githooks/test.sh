#!/bin/sh
# The pre-push hook, tried in a temporary repository: pass, refuse, bypass, a deleted branch, a tag, two branches, an
# edit in the second the index was written, a linked worktree. xtask's tests run it (`cargo test -p xtask`), so the
# gates and CI do; or by hand: sh .githooks/test.sh
# To look for a failure that depends on timing, run it many times, in several terminals at once:
#   i=0; while [ $i -lt 2000 ] && sh .githooks/test.sh > /dev/null; do i=$((i+1)); done; echo "$i runs passed"
set -eu
hooks=$(cd "$(dirname "$0")" && pwd)
# Not this repository's git, nor the caller's settings (a signing key, another hooksPath).
unset GIT_DIR GIT_INDEX_FILE GIT_WORK_TREE DOZE_SKIP_GATES || true
export GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_SYSTEM=/dev/null GIT_TERMINAL_PROMPT=0
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
out="$tmp/out"

g() { git -c user.name=test -c user.email=test@example.invalid "$@"; }
# A commit without the pre-commit hook: this repository has no Rust for it to format.
commit() { g commit -q --no-verify "$@"; }
fail() { echo "hooks test: FAIL: $1" >&2; [ ! -f "$out" ] || sed 's/^/    /' "$out" >&2; exit 1; }
# What `cargo xtask gates` does when it passes (xtask/src/stamp.rs): the tree of everything in the working tree, from a
# copy of the index, added to this checkout's stamps. The copy keeps the index's time (cp -p): git reads again any file
# as new as its index, and a copy with a new time would have it trust what the index says of a file edited since.
stamp() {
  gd=$(git rev-parse --absolute-git-dir)
  cp -p "$gd/index" "$gd/stamp-index.$$" 2>/dev/null || rm -f "$gd/stamp-index.$$"
  GIT_INDEX_FILE="$gd/stamp-index.$$" git add -A
  GIT_INDEX_FILE="$gd/stamp-index.$$" git write-tree >> "$gd/doze-gates-ok"
  rm -f "$gd/stamp-index.$$"
}
pushes() { git push -q "$@" > "$out" 2>&1 || fail "$name: the push was refused"; }
refused() {
  if git push -q "$@" > "$out" 2>&1; then fail "$name: the push went through"; fi
  grep -q 'cargo xtask gates' "$out" || fail "$name: the refusal does not say to run cargo xtask gates"
  [ "$(grep -c "^pre-push:" "$out")" -eq 1 ] || fail "$name: the hook did not print one line"
}
on_remote() { git --git-dir="$tmp/remote.git" rev-parse -q --verify "$1" > /dev/null 2>&1; }

git init -q --bare "$tmp/remote.git"
git init -q "$tmp/work"
cd "$tmp/work"
git checkout -q -b main
git config core.hooksPath "$hooks"
git remote add origin "$tmp/remote.git"
echo one > a.txt
g add a.txt
commit -m one

name="a tree the gates never saw"
refused origin main
on_remote refs/heads/main && fail "$name: main reached the remote"

name="gates on the working tree, then a commit of it"
echo two > a.txt
echo new > b.txt
stamp
[ "$(git status --short | wc -l)" -eq 2 ] || fail "$name: stamping changed the index"
g add -A
commit -m two
pushes origin main
on_remote refs/heads/main || fail "$name: main is not on the remote"

name="a change after the gates"
echo three > a.txt
commit -am three
refused origin main

name="the bypass"
DOZE_SKIP_GATES=1 git push -q origin main > "$out" 2>&1 || fail "$name: the push was refused"
grep -q 'bypassed' "$out" || fail "$name: the hook does not say it was bypassed"

name="a deleted branch"
DOZE_SKIP_GATES=1 git push -q origin main:refs/heads/gone > "$out" 2>&1
pushes origin :gone
on_remote refs/heads/gone && fail "$name: the branch is still on the remote"

name="a tag"
g tag v1
pushes origin v1

name="two branches, each stamped"
git checkout -q -b left
echo left > a.txt
stamp
commit -am left
git checkout -q -b right main
echo right > a.txt
stamp
commit -am right
pushes origin left right
[ "$(wc -l < .git/doze-gates-ok)" -eq 3 ] || fail "$name: the stamps are not one line each"

# "three" to "seven" keeps a.txt's size. The file, the index that records it and the edit are given one time, as when
# all three happen within a second; the stamp is taken later. Git's own index sees the edit (the file is as new as the
# index, so it is read); a copy of the index with a new time did not, the tree stamped was the one before the edit, and
# the push of the commit was refused: on CI once, in "two branches", when a second ended between the edit and the copy.
# The change time cannot be set, so this repository does not compare it.
name="an edit that keeps the size, in the second the index was written"
git config core.trustctime false
git checkout -q -b same-second main
touch -t 200101010000 a.txt
git update-index -q --refresh
touch -t 200101010000 .git/index
echo seven > a.txt
touch -t 200101010000 a.txt
stamp
commit -am seven
[ "$(tail -n 1 .git/doze-gates-ok)" = "$(git rev-parse 'HEAD^{tree}')" ] || fail "$name: the tree stamped is not the edited one"
pushes origin same-second

name="a linked worktree"
g worktree add -q -b side "$tmp/linked" main > /dev/null 2>&1
cd "$tmp/linked"
echo side > a.txt
commit -am side
refused origin side
git reset -q --soft HEAD^
stamp
commit -am side
pushes origin side
[ -f "$(git rev-parse --absolute-git-dir)/doze-gates-ok" ] || fail "$name: the stamp is not in the worktree's own git dir"
[ "$(git rev-parse --absolute-git-dir)" != "$tmp/work/.git" ] || fail "$name: the worktree shares the main git dir"

echo "hooks test: pass, refuse, bypass, deleted branch, tag, two branches, same-second edit, linked worktree: ok"
