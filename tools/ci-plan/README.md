# ci-plan: what CI runs for a change

A pull request does not run every job. The `plan` job in `.github/workflows/ci.yml` reads what the change touches and
runs the jobs that change can reach; its summary shows every job and why it runs or not. The merge queue, the nightly
run and a run started by hand run everything, and so does a pull request with the label `ci-all`.

```sh
bun tools/ci-plan/plan.ts                     # what CI will run for this branch (against origin/main)
bun tools/ci-plan/plan.ts --base A --head B   # between two commits
bun tools/ci-plan/plan.ts --mac-checks        # what `cargo xtask mac-check` runs for it, in words
bun tools/ci-plan/replay.ts 200               # what it would have run for the last 200 commits on main
bun tools/ci-plan/guard.ts                    # the assumptions below, checked against the code
bun test tools/ci-plan                        # the rules' tests
```

## How a change becomes a plan

1. **Files to crates** (`rules.ts`, `decide.ts`). The first line that matches a file decides:

   | A changed file | Means |
   |---|---|
   | `.github/**`, `xtask/**`, `tools/ci-plan/**`, the root `Cargo.toml`, `Cargo.lock`, `rust-toolchain.toml`, `deny.toml`, `clippy.toml`, `rustfmt.toml`, `.cargo/**`, `.gitattributes` | **everything** |
   | `models/*.json`, `codegen/**` (the generator and its overlays) | **every generated crate changed** (`aws-model-*`), so `codegen --check` runs and so does every crate that stands on a model; `codegen/**` is also the generator's own crate, and a model is read by aws-modelcheck's tests |
   | `crates/<crate>/fuzz/**` | that crate's fuzz targets, and that crate's own tests |
   | anything else inside a crate's folder (sources, tests, test data, notes, `web-dist`) | that crate changed |
   | `docs/**`, a root `*.md`, `LICENSE`, `NOTICE`, `.gitignore`, `justfile`, `.prototools`, `packaging/**`, `models/*.md`, `conformance/**`, the recorders, reports and generators under `tools/` | nothing: no job reads them |
   | `console/**` | the `console-check` and `console-e2e` jobs, and aws-console's own tests (they hash the sources against the committed bundle and compare the API's types) |
   | `.githooks/**` | xtask's own tests (they run the hooks' shell test) |
   | **anything no line places** | **everything**, so a new top-level folder is never silently skipped |

   The diff is taken with `--no-renames`: a moved file counts at its old path too.
2. **Crates to affected crates** (`graph.ts`). A changed crate reaches every crate that depends on it, through the
   graph in `Cargo.lock` (normal, dev and build edges). There is no test-only shortcut: a crate's tests and test data
   count as the crate. A crate retested for a file only its own tests read (the rows above that say "own tests") does
   not pull in the crates that depend on it.
3. **Affected crates to jobs:**

   | Job | Runs when |
   |---|---|
   | check; macos-check | any crate is affected; they lint, test and document those crates. check runs `codegen --check` when a generated crate or the generator is among them |
   | windows | any crate is affected (`cargo check` of the workspace) |
   | modules; macos-modules | doze-cloud is affected (nearly every crate reaches it) |
   | weight-aws | a crate doze-cloud is *built* from changed: its normal and build dependencies, and only their own files (the console's sources reach the binary through `web-dist`, which is aws-console's) |
   | console-check | `console/**` changed, or aws-console did (it holds the bundle, and writes the API types `console/` compiles against) |
   | console-e2e | `console/**` changed, or a crate the console's server is built from did: doze-cloud, aws-console, and aws-console's normal dependencies (the gateway, the bus, the wire, schema, auth, core and seal crates) |
   | supply-chain | a `Cargo.toml` changed (the root manifest, `Cargo.lock` and `deny.toml` run everything) |
   | fuzz | a fuzzed crate or a crate it is built from changed, or its fuzz folder did, or a crate its fuzz manifest names; only those crates' targets, each in its usual shard |

   **The `macos-*` names are not CI jobs.** CI has no macOS job for any event (owner 2026-12-24). They are the parts of
   `cargo xtask mac-check` (`MAC_CHECKS` in `decide.ts`), planned by the same rules into the plan's `mac`, apart from
   its `jobs`, so `all-green` never looks for them. `plan.ts --mac-checks` prints them as words, a line each:
   `macos-modules` is a part whole, `macos-check:<crate>` a part for one crate. mac-check runs those words and stamps the
   ones that passed, and `.githooks/pre-push` wants every one of them in the stamp.

`all-green`, the check main requires, fails if any job the plan wanted did not pass, or if a job ran that the plan
skipped.

## What a plan can miss, and what catches it

- **A service breaks a page of the console.** The browser tests (about half an hour in each of three browsers) drive
  the console against a real doze-cloud, and a page shows what a service answers. A change to one service's crate alone
  does not run them. What it does run: aws-console's Rust tests, which call the same API over the real services (every
  service is a dev-dependency of aws-console, so every service change reaches them). The merge queue then runs the
  browsers before anything reaches main. If a pull request changes what a service answers the console, give it `ci-all`.
- **A planned check builds fewer crates.** It lints and tests with `-p`, where the full run uses `--workspace`. Cargo
  then unifies features over fewer crates, so a crate that only compiled because another member turned a feature on can
  fail a planned run that the full run passes. That is a real defect in the crate's manifest: name the feature there.
  (Every crate linted clean on its own when the planner was added, 2026-12-06.)
- **A file read in a way the guard cannot see** (a path built at run time, a tool a test shells out to). The guard
  finds `include_str!`, `include_bytes!` and paths joined to `CARGO_MANIFEST_DIR`; anything else is the merge queue's
  and the nightly run's to find.

## What keeps it honest

- **`guard.ts`**, which `check.sh` runs, fails when the planner's crate graph is not the one `cargo metadata` gives,
  when a crate reads a path outside its folder that no rule ties back to it (a change there would skip that crate), or
  when a model has no generated crate (a change to it would reach nothing).
- **The tests** pin each rule on a made-up workspace with this repository's shape, and hold `ci.yml` to the plan: every
  job asks it, and `all-green` waits for every job.
- **The merge queue** runs every job over every crate on main plus the change: nothing reaches main on a plan alone.
- **The nightly run** runs everything too (no macOS), fuzzes each target for a minute and checks today's advisories. It opens
  "Nightly CI is red" when it fails, and is the only run that saves the build caches.
- **`ci-all`**: the label on a pull request makes every `ci` run a full one.

## Adding things

- **A new crate:** nothing to do; the graph comes from `Cargo.lock`.
- **A new model:** nothing to do once `cargo xtask codegen` has written its crate; the guard fails until it has.
- **A crate that reads a file outside its folder:** add an `EXTRA` line in `rules.ts`. The guard tells you which.
- **A new top-level file or folder:** give it a line in `rules.ts`, or it runs everything.
- **A new fuzz target:** nothing to do. `fuzz.sh` finds targets on disk.
- **A new CI job:** give it a rule in `decide.ts` (and a name in `JOBS`), a `run_<job>` output on `plan` in `ci.yml`,
  an `if:` on the job, and a place in `all-green`'s `needs`. The tests fail until all four are there.
