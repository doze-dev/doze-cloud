# Releasing

A release is a tag, `module/aws/vX.Y.Z`. The tag is the only place the version is written. It gives two things to the
public: the download, on the tag's own GitHub release, and the module that doze installs, on this repository's rolling
`aws` release. A version that is out is never changed; a mistake is fixed by a higher one.

GitHub builds the Linux files. The macOS files are built on a maintainer's Mac and signed there, because GitHub rarely
has a Mac free.

## Steps

```sh
# 1. Check main on a Mac. CI has no macOS job.
cargo xtask mac-check --all

# 2. Tag a commit of main that is green. This starts the workflow.
git fetch origin
git tag module/aws/vX.Y.Z <commit>
git push origin module/aws/vX.Y.Z

# 3. On the Mac, build the macOS files from the tag, sign them and send them to the tag's draft release.
git switch --detach module/aws/vX.Y.Z
just release-mac module/aws/vX.Y.Z --upload
```

The workflow stops at its job `mac-files` if it gets there before the upload, and nothing has been published then. Step
3 prints the command that continues it:

```sh
gh run rerun <run> --failed -R doze-dev/doze-cloud
```

That works for 30 days. Later, start the workflow by hand:

```sh
gh workflow run modules-release --ref module/aws/vX.Y.Z -f version=X.Y.Z -f dry_run=false
```

[doze-registry](https://github.com/doze-dev/doze-registry) signs the new version by itself within some hours, and then
doze can install it. To have it at once: `gh workflow run publish.yml -R doze-dev/doze-registry -f modules="aws"`.

The Homebrew formula does not update itself. The release has it as `doze-cloud.rb`:

```sh
gh release download module/aws/vX.Y.Z -R doze-dev/doze-cloud -p doze-cloud.rb
```

Put it in `Formula/` of [homebrew-tap](https://github.com/doze-dev/homebrew-tap) with a pull request.

## Trying it without publishing

```sh
gh workflow run modules-release --ref <branch> -f version=X.Y.Z -f dry_run=true   # Linux
just release-mac --dry-run                                                        # macOS, signed ad hoc
```

The label `modules-release-dry-run` on a pull request does the first for that pull request. `just release-mac` with a
tag and no `--upload` builds and checks the real files and keeps them in `target/release-mac/`; running it again with
`--upload` sends those.

## The signing key

A Mac that builds releases needs Xcode's command line tools, the `aws` command, `gh auth login`, and a key made once:

```sh
ssh-keygen -t ed25519 -f ~/.ssh/doze-release -C "doze release"
echo "owner-mac namespaces=\"doze-release-mac\" $(cut -d' ' -f1,2 ~/.ssh/doze-release.pub)" >> tools/release-mac/allowed-signers
```

Give it a passphrase: without one, any program running as you could sign a release. Then merge the new line in
`allowed-signers`. The workflow reads that file from `main`, so a key counts only once it is there, and taking the line
out ends it at once. The same key serves doze, doze-broker and doze-containers.

## Signing with Apple

macOS stops a program that a browser downloaded, unless a Developer ID signed it and Apple has looked it over
("notarised" it). Ours are signed ad hoc and not notarised until `tools/release-mac/recipe.ts` names a team. The set-up,
once per Mac, is in [doze-containers](https://github.com/doze-dev/doze-containers/blob/main/docs/releasing.md#signing-with-apple).
This tries it on any clean commit, and uploads nothing:

```sh
just release-mac --dry-run --sign
```

Then a pull request adds `team: "<team id>"` to the recipe. From the next tag on, `--upload` signs and notarises, and the
workflow refuses files that are not. `bun test ./tools/release-mac` names the pages that still tell users the program is
not notarised; change them in the same pull request.

In a release after that, macOS asks before `codesign` may use the key, once for each of the two programs. Choose **Allow**:
**Always Allow** would let any program running as you sign as you. Then Apple is asked, which takes minutes as a rule. If
you stop it there, the same command goes on from there. If Apple refuses, its log is printed and nothing is uploaded.
Files built without `--sign` are built again: an ad hoc file never stands in for a signed one.

## What is checked

**On the Mac**, `tools/release-mac` refuses to start unless the tree is clean and the commit is the tag's and on `main`.
It builds in a fresh clone in a temporary folder with none of your shell's variables, and runs the module's tests with
the `aws` command. Then it checks that both programs say the right version, that the download starts, answers, serves
its console and keeps its data, that neither needs a macOS newer than 11, that no path from your home folder ended up
inside, and what each signature says: the team, a secure timestamp, the hardened runtime, a fixed identifier and no
entitlement. It writes down the commit, the tools, the checks and each file's SHA-256 in `mac-build.json`, and signs that.

**On GitHub**, `mac-files` checks the signature, the tag, the commit, the list of checks and every SHA-256, and the
later jobs use the very files it checked. Once `recipe.ts` names a team, it also refuses programs that this team did not
sign or Apple did not accept. The archives are uploaded before the index that names them, so the registry
never sees a version whose files are missing.

GitHub did not see the macOS build. The signature is a maintainer's word that the files came from the tag, and the run's
summary says so. Nobody can get another macOS file through the workflow without the key. But whoever has write access
can put files on the `aws` release by hand, and the registry would sign them, so give that access with care.
