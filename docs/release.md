# Releasing doze-cloud

A release is cut by the owner or the coordinator, never by a pull request. GitHub builds and tests the Linux targets; the
owner's Mac builds the macOS files (owner 2026-12-24: GitHub rarely has a Mac runner free).

## The steps

```sh
# 1. Main checked whole on this Mac: CI has no macOS job, and the release build runs only the tests a release always ran.
cargo xtask mac-check --all

# 2. If you like, a dry run of each half. Neither publishes anything.
gh workflow run modules-release --ref main -f version=X.Y.Z -f dry_run=true    # on GitHub, everything but macOS
just release-mac --dry-run                                                     # macOS, here

# 3. The tag, on that green commit of main. This starts the workflow. The version is the tag's alone; it must be a new one.
git fetch origin
git tag module/aws/vX.Y.Z <commit> && git push origin module/aws/vX.Y.Z

# 4. The macOS files, on the Mac, in a clean checkout of the tag.
git switch --detach module/aws/vX.Y.Z
just release-mac module/aws/vX.Y.Z --upload

# 5. If the workflow got to `mac-files` before the upload was there, it is red there and has published nothing. Go on
#    from there (step 4 prints this line with the run's number):
gh run rerun <run> --failed -R doze-dev/doze-cloud

# 6. doze-registry signs the new version within the hour. To have it at once:
gh workflow run publish.yml -R doze-dev/doze-registry -f modules="aws"
```

Two things become public: the standalone download, on the tag's own release, once `standalone` is green, and then the
module, once `publish` is. Each is refused if that version is already out.

```sh
# 7. The Homebrew formula: the release has it as doze-cloud.rb. Nothing sends it to the tap; a pull request there does.
gh release download module/aws/vX.Y.Z -R doze-dev/doze-cloud -p doze-cloud.rb
#    then, in a clone of doze-dev/homebrew-tap: Formula/doze-cloud.rb. `brew install doze-dev/tap/doze-cloud`.
```

The tag's release holds `doze-cloud_X.Y.Z_darwin_arm64.tar.gz`, `doze-cloud_X.Y.Z_linux_amd64.tar.gz`,
`doze-cloud_X.Y.Z_linux_arm64.tar.gz`, `checksums.txt`, `doze-cloud.rb`, `mac-build.json` and `mac-build.json.sig`.

`just release-mac` without `--upload` builds and checks and sends nothing; `--upload` afterwards sends those same files
without building again. A rerun keeps what the first run built. GitHub allows one for 30 days, and keeps the files as
long; after that, start the workflow by hand: `gh workflow run modules-release --ref module/aws/vX.Y.Z -f
version=X.Y.Z -f dry_run=false`.

A Mac needs, once: Xcode's command line tools, `brew install awscli`, `gh auth login`, and the release key.

## Once: the release key

```sh
ssh-keygen -t ed25519 -f ~/.ssh/doze-release -C "doze release, owner's Mac"     # give it a passphrase
echo "owner-mac namespaces=\"doze-release-mac\" $(cut -d' ' -f1,2 ~/.ssh/doze-release.pub)" >> tools/release-mac/allowed-signers
```

One key serves this repository and doze, doze-containers and doze-broker: make it once, then merge that line in each by a pull request.
The passphrase is the point: a program running as you, an agent included, cannot sign a release without it. To take a
key back, delete its line from main; the check reads main, so it stops working at once, for old tags too. **Until a key
is on main, no real release can be published.**

## What the Mac does

`tools/release-mac/release-mac.ts` refuses unless the tree is clean, HEAD is the commit the tag names here and on
GitHub, and that commit is on origin/main. With `--upload` it also refuses a version that is already published, and a key
that is not on main. Then, in a fresh clone in a temporary folder, with a cargo home, a home and a target folder of its
own and none of the shell's variables, it runs what the workflow's macOS job ran (`tools/release-mac/recipe.ts`):
the boot tests with `DOZE_ACCEPTANCE=1` and the real `aws` CLI, the two `release-aws` builds, that both say their version, and
that the standalone program starts, answers the `aws` CLI, serves its console and keeps its data
(`packaging/aws/smoke.sh`, which the workflow runs on Linux too). Two checks are new: no program asks for a newer macOS than before (11.0), and none
holds a path under the owner's home.

It leaves `doze-module-aws-aarch64-apple-darwin`, `doze-cloud-aarch64-apple-darwin` (the standalone program) and `mac-build.json` in
`target/release-mac/<tag>/`: the tag, the commit, the versions of the tools, the checks that passed, and each file's
size and sha256. `--upload` signs that manifest and puts everything on a draft release of the tag. It never publishes.

## What GitHub does

- `mac-files` downloads the draft once and checks it (`tools/release-mac/check.ts`): the signature, by a key on main;
  the repository, tag, version and commit; that every check is there and passed; each size and sha256; the oldest macOS
  each program runs on. The jobs after it use the files it checked, not the draft.
- `package` runs `doze-module-release --accepted` per target. For macOS, "accepted" now rests on the owner's signed word
  that the acceptance tests passed on the Mac.
- `standalone` packs the download (`packaging/aws/archives.sh`) and its formula (`packaging/homebrew/render.sh`), puts them on
  the draft, takes out the bare programs, reads the draft back, and publishes it only if each file is the one built
  (`tools/release-mac/publish.ts`).
- `publish` adds the version to the rolling `aws` release: the archives first and `index.yaml` last, so doze-registry never
  finds a version whose files are not there.

## Who vouches for what

| | Before (GitHub's Mac runner) | Now |
|---|---|---|
| Built from the tag's commit | the workflow's log | `mac-build.json`, under the owner's signature. GitHub did not see the build, and says so in the run's summary |
| The acceptance tests passed on macOS | the job that built the file had run them | the same signed manifest lists them |
| Not changed on the way | GitHub's own artifact store | the sha256 in that manifest, checked before publishing |
| doze-registry | signs the sha256 `index.yaml` states; it does not check who built the file | the same. `aws-plugin-X.Y.Z-aarch64-apple-darwin.mac-build.json` and its `.sig` lie beside the archive, for a person to read |
| doze, installing | the registry's signature and the sha256 | the same |
| Attestations, cosign | none | none |

Who can push a tag or edit a draft cannot, by that alone, get a macOS file of their own published by the workflow: they
do not have the key, and the list of keys is on main, which changes only through the merge queue. What this does not
stop, before or now: someone with write access to the repository can put files on the `aws` release by hand, and
doze-registry signs what its index states; or push a tag on a commit whose workflow they rewrote. Only GitHub's own
settings can: a rule on who may create `module/*` tags, and protected release environments. Neither is on (2026-12-24).
