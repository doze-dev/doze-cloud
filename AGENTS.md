# doze-cloud: notes for agents and contributors

## What this repository is

doze-cloud is local cloud APIs for development, written in Rust: AWS-compatible services (SQS, S3, DynamoDB, Lambda,
IAM and more) in one binary, `doze-cloud`, that start when a client connects and sleep when nothing uses them. It ships
as the doze `aws` module (module key `aws`; the same binary, started as `aws-plugin`, is the module doze talks to) and as a
standalone download (the same without the module face), with a web console whose header says doze-cloud. It is not AWS and not for production.

It is one of several repositories:

| Repository | What |
|---|---|
| doze-dev/doze | the platform, and the module SDK this repository uses by git tag (`sdk-vX.Y.Z`) |
| doze-dev/doze-cloud | this one: the aws module, binary `doze-cloud`, module key `aws` |
| doze-dev/doze-broker | the kafka module, binary `doze-kafka`, module key `kafka` |
| doze-dev/doze-containers | the container engine |
| doze-dev/doze-examples | the example stacks (Market, shop) |
| doze-dev/doze-registry | signs module releases |

In prose the products are doze, doze-cloud and doze-broker. AWS, Kafka and Docker are named only as what a product is
compatible with: AWS never stands in the name of a product or of its command. A person types `doze-cloud aws`: the cloud is the
word after the program, and what is named for that command has both (`doze-cloud-aws.toml`, `./doze-cloud-aws-data`,
`DOZE_CLOUD_AWS_*`). Through 0.3.16 the program was `doze-aws`; `crates/doze-cloud/src/former.rs` reads what is left under that name.

## Layout

| Path | What |
|---|---|
| `crates/doze-cloud` | the binary: flags and subcommands, the doze module face (`src/module`) |
| `crates/aws-gateway`, `aws-wire`, `aws-auth`, `aws-peers` | the HTTP front; wire protocols; SigV4; the services' bus |
| `crates/aws-core`, `aws-schema`, `aws-seal`, `aws-testkit` | helpers; decoding by model; sealed secrets; test support |
| `crates/aws-sqs`, `aws-s3`, `aws-lambda`, … | one crate a service, with its store |
| `crates/aws-yaml`, `aws-expr`, `aws-asl`, `aws-cron`, `aws-iam-policy`, … | parsers and engines the services share |
| `crates/aws-model-*` | **generated**, one a service, from `models/` by `codegen/`; `aws-modelcheck` tests them |
| `crates/aws-console` | the console's listener and JSON API, and the embedded bundle (`web-dist/`) |
| `crates/*/fuzz` | fuzz workspaces (nightly toolchain), one per fuzzed crate, with committed seeds |
| `console/` | the console's bun workspace: `apps/aws` (the app), `apps/gallery`, `packages/ui` (the components) |
| `models/`, `codegen/` | the vendored service models (`PROVENANCE.md`); the generator |
| `conformance/` | boto3 scenarios compared with recordings of real AWS (`cargo xtask conformance`, by hand) |
| `xtask/` | `gates`, `codegen`, `lint-size`, `fuzz-check`, `weight`, `conformance`, and `weight-limits.txt` |
| `tools/ci-plan` | what CI runs for a change, and what a Mac must check (bun); the rest of `tools/` is recorders and reports run by hand |
| `.github/ci`, `.github/workflows` | CI's scripts; `ci.yml` and `modules-release.yml` |
| `docs/aws`, `docs/port` | installing it, the compatibility listing; design notes, plans and the weight log |
| `packaging/` | the standalone download: its read-me, `archives.sh`, `smoke.sh`; the Homebrew formula's template |
| `tools/release-mac` | a release's macOS files: built on the owner's Mac, checked and published by the workflow (bun). The same in doze, doze-containers and doze-broker, apart from `recipe.ts` and its test |

## Build and check

The toolchain is pinned: Rust in `rust-toolchain.toml`, `just` in `.prototools`, bun 1.4.0 in `ci.yml`. Fuzzing needs
a nightly toolchain and `cargo-fuzz`. `just` lists every task; each is a name for a command below.

```sh
cargo xtask gates              # fmt --check, clippy -D warnings, codegen --check, lint-size, fuzz-check, the tests
cargo xtask gates --quick      # the same without the tests (stamps nothing)
cargo xtask mac-check          # on a Mac: what this branch needs of what CI cannot check there (below); stamps the tree
cargo xtask mac-check --all    # the same, every part whole: for `main` before a release
.github/ci/check.sh            # CI's check job: the planner's tests and guard, the gates' steps, the docs
cargo xtask codegen            # rewrite crates/aws-model-* from models/ and codegen/overlays (--check only compares)
cargo xtask weight             # release-aws size, package count, idle memory against xtask/weight-limits.txt: both builds
just fuzz aws-yaml fuzz_yaml 60                             # one fuzz target, 60 seconds (`just fuzz-list`)
cd console && bun install --frozen-lockfile && bun run build && bun run lint && bun run test
cargo build -p doze-cloud && (cd console && bun run e2e)      # the browser tests: Firefox, WebKit, Chromium; slow
bun test tools/ci-plan && bun tools/ci-plan/guard.ts        # the CI planner's tests and its guard
just hooks                     # opt in to .githooks (git config core.hooksPath .githooks)
```

The hooks: `pre-commit` runs `cargo fmt --all --check` and rewrites nothing. `pre-push` refuses a push whose tree has
not passed the gates: a full `cargo xtask gates` that passes writes the tree's hash to `<git-dir>/doze-gates-ok`, and
the hook compares the pushed commit's tree with it. `DOZE_SKIP_GATES=1 git push` bypasses it (a docs-only push).

The macOS checks are local. CI has no macOS job for any event, the nightly run included (owner 2026-12-24: GitHub
rarely has a Mac runner free); nor has the module release, whose macOS files
are built on the owner's Mac ("Releases"). `cargo xtask mac-check`
runs the parts the planner names for the branch against `origin/main` (`bun tools/ci-plan/plan.ts --mac-checks`), the
lint and tests only for the crates the change reaches, says which it runs and which it leaves out, and writes what
passed beside the tree's hash in `<git-dir>/doze-mac-ok`. `pre-push` asks the planner again and wants all of it there.
It needs the aws CLI, and Node 22 for aws-lambda's tests, and says so before it builds. Run it after the gates, on the
tree you push; a second run on one tree runs only what is not stamped. `DOZE_SKIP_MAC=1 git push` bypasses it, from a machine that is not a Mac: then nothing has checked the
change on macOS, so say so in the pull request. No run looks at `main` on macOS either: run
`mac-check --all` on `main` before a release.

## Rules that will fail a review or CI

- Push only after `cargo xtask gates` exits 0. Afterwards `git status --short` must show only what you meant to change:
  the gates can rewrite `Cargo.lock`, and they fail, stamping nothing, when the tree changed while they ran.
- Linux differs from macOS. CI's runners are x86_64 Linux (and Windows, Linux arm64 for some jobs), never macOS: run
  `cargo clippy --workspace --all-targets -- -D warnings` on Linux too when you can, and never let a test assume the
  host's architecture, path separator or line endings.
- No `.rs` file under `crates/`, `xtask/` or `codegen/` passes 1000 lines (`cargo xtask lint-size`; it lists files
  over 700). A file holds one concept and is named for it, never split to get under the limit: a part that only
  continues another file goes back into it. The same check refuses names that only mean overflow: `more`, `extras`,
  `other`, `misc` (alone or as `*_more`), `*_rest`, `*_second`, `*_a`/`*_b`, `part<n>`/`*_part<n>`, `r<n>`/`*_r<n>`.
- Production code does not panic: `unwrap`, `expect`, indexing, `panic!`, `todo!` and `dbg!` are denied by clippy
  outside tests, `unsafe` is forbidden, and functions stay under 70 lines (`Cargo.toml` lints, `clippy.toml`).
- Weight is a feature. The `doze-cloud` line in `xtask/weight-limits.txt` (30 MB, 310 packages, 16 MB idle) moves only
  with a written reason in `docs/port/weight.md`. Nothing is built at start that a first request could build: validation
  tables and the like are made lazily, and idle memory is measured. `doze-cloud-alone` is the standalone build's line: it
  holds no doze module code, so what only the module face uses is behind `#[cfg(feature = "module")]`.
- Never edit `crates/aws-model-*`: change the model, the overlay or the generator and run `cargo xtask codegen`. The
  gates and CI fail on a stale or hand-edited file (`codegen --check`).
- `crates/aws-console/web-dist` is rebuilt from `console/` (`bun run build`) and committed with the sources; never edit
  it. `cargo test -p aws-console` and CI's `console-check` fail on a stale bundle. The same test rewrites
  `console/apps/aws/src/api/types` when the API's Rust types change: commit them, then rebuild.
- A parser marked `// fuzz:parser <target>` needs `crates/<crate>/fuzz/fuzz_targets/<target>.rs`
  (`cargo xtask fuzz-check`).
- Tooling is bun and TypeScript; no Python. Python appears only as a test subject: the boto3 suite in `conformance/`
  and the Lambda runtime shims a function runs under.
- The SDK is pinned by tag in the root `Cargo.toml`'s `[workspace.dependencies]`: one tag for every SDK crate, moved
  together. A crate may not name the SDK any other way.
- A crate that reads a file outside its own folder needs a line in `tools/ci-plan/rules.ts` (`guard.ts` says which);
  a new top-level path with no rule makes CI run everything.
- Never `git stash` in a shared checkout (the stash is shared by every worktree); use a WIP commit. Commit subjects
  are imperative and say what changed; the body says why.
- British spelling in docs and UI text (licence, behaviour, colour). Say what a thing does not do: an operation that
  is not served is listed as such in `docs/aws/COMPATIBILITY.md`, never claimed.

## How a change lands

Open a pull request. Nothing runs until it has the `ci` label; after each push take the label off and put it back
(`gh pr edit <n> --remove-label ci && gh pr edit <n> --add-label ci`). A pull request runs the jobs its changes can
reach (`bun tools/ci-plan/plan.ts` shows the plan; the label `ci-all` runs every job). `main` changes only through the
merge queue, which runs every job, and `all-green` is the one required check. Never merge red.

## Releases

- A tag `module/aws/v<version>` on main, pushed here, runs `modules-release.yml`: tests and builds per target, then
  publishes the standalone download on the tag's own release, then the module archives and index on this repository's
  rolling `aws` release.
- The macOS files are built on the owner's Mac: `just release-mac module/aws/v<version> --upload`. Until they are there,
  signed by a key `tools/release-mac/allowed-signers` on main lists, the workflow stops at `mac-files` and publishes
  nothing. An agent never signs or uploads them. `docs/release.md` has the steps.
- Dry run: `gh workflow run modules-release --ref <branch> -f version=<version> -f dry_run=true`, or the label
  `modules-release-dry-run` on a pull request. It publishes nothing and has no macOS files; `just release-mac --dry-run` is that half.
- doze-registry signs what doze installs, from that release.

## Where to read more

- `docs/aws/COMPATIBILITY.md`: which operations of which services are served, and how closely.
- `docs/port/aws/PLAN.md`, `STATUS.md`, `stages/`: the design, where it stands, and each stage's notes.
- `docs/port/weight.md`: every weight number and why it moved.
- `docs/port/aws/console-react-plan.md`, `console/packages/ui/README.md`: the console and its components.
- `tools/ci-plan/README.md`: CI's plan and its rules; `conformance/README.md`, `models/PROVENANCE.md`.
