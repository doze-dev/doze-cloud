# doze-cloud: rules for coding agents

Local cloud APIs for development, in Rust; today the AWS ones. Read [docs/development.md](docs/development.md) for where
things are and how they are tested, [docs/architecture.md](docs/architecture.md) before changing how parts work
together, and [CONTRIBUTING.md](CONTRIBUTING.md) for how a change is sent. This file has only what those leave out.

## Names

The products are doze, doze-cloud and doze-broker. AWS, Kafka and Docker are named only as what a product is compatible
with, never in a product's name or its command. A person types `doze-cloud aws`, and what is named for that command has
both words: `doze-cloud-aws.toml`, `./doze-cloud-aws-data`, `DOZE_CLOUD_AWS_*`. The module's key is `aws`, and
`aws-plugin` is the file doze starts. `crates/doze-cloud/src/former.rs` reads what is left from the name `doze-aws`.
British spelling in docs and UI text.

## Never call real AWS

Tests and trials run against a doze-cloud you started, with the keys `test` and `test` and `AWS_ENDPOINT_URL` set.
Recording from a real account (`conformance/RECORDING.md`, `tools/aws-rec`) is for a maintainer.

## Checking

- Push only after `cargo xtask gates` exits 0. Then look at `git status --short`: the gates can rewrite `Cargo.lock`.
- CI runs on Linux and Windows. A test may not assume the machine's architecture, path separator or line endings. Run
  `cargo clippy --workspace --all-targets -- -D warnings` on Linux too when you can.
- `cargo xtask mac-check` needs the `aws` command and Node.js 22. `DOZE_SKIP_GATES=1 git push` is for a push that
  changes only docs.
- `.github/ci/check.sh` is CI's main job: the gates, plus the download's build and the API docs.

## Where a change needs a second change

- `console/`: run `bun run build` there and commit `crates/aws-console/web-dist` too. Never edit that folder.
  `cargo test -p aws-console` fails on a stale one. It also rewrites `console/apps/aws/src/api/types` when the API's
  Rust types change; commit those, then build again.
- `models/` or `codegen/`: run `cargo xtask codegen` and commit the `aws-model-*` crates. Never edit those by hand.
- An operation built, changed, stored or refused: `docs/aws/compatibility-notes.toml`, then
  `bun tools/compat/generate.ts`. `aws-gateway` is built from that file, and doze's website reads
  `docs/aws/COMPATIBILITY.md`: its summary table and a section for each API. Do not move either.
- The README's "When something is wrong" has the anchor `health`, which released programs link to.
- What only the doze module uses goes behind `#[cfg(feature = "module")]`; the download is built without it.
- A parser of bytes from outside: mark it `// fuzz:parser <target>` and add the target in the crate's `fuzz/`.
- A crate that reads a file outside its own folder, or a new top-level path: a line in `tools/ci-plan/rules.ts`.
- More weight: raise the line in `xtask/weight-limits.txt` and write why beside it. Build nothing at start that a first
  request could build.
- doze's SDK: one tag for all its crates, in the root `Cargo.toml`. Move them together.

## Files

- One idea in a file, and its name says which. Never split one because it is long. Names such as `more.rs`, `misc.rs`,
  `part2.rs` or `cases_r4.rs` fail `cargo xtask lint-size`.
- `tools/release-mac` and `xtask/src/size_names.rs` are the same, word for word, in doze's other repositories, apart
  from `recipe.ts` and its test. Change them everywhere or not at all.
- Tools are bun and TypeScript, never Python.

## Git

- Never `git stash`: every worktree of a clone shares one stash. Commit work in progress instead.
- `main` changes only through the merge queue. CI starts with the label `ci`; after another push, take it off and put it
  on again.
- An agent does not tag, sign or upload a release ([docs/releasing.md](docs/releasing.md)).
