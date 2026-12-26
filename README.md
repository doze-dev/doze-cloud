# doze-cloud

Local cloud APIs for [doze](https://github.com/doze-dev/doze): cloud services that run on your machine, start when a
client connects and sleep when nothing uses them. Today it answers the AWS APIs, as doze's `aws`
module and by itself; more providers will join it here.

```hcl
module aws "cloud" {}
```

in a stack's `doze.hcl` gives the stack an endpoint the AWS SDKs and CLI talk to (`cloud.<stack>.doze:4566`).
Which operations of which services it answers, and how closely, is in
[docs/aws/COMPATIBILITY.md](docs/aws/COMPATIBILITY.md); the module's settings are on its
[registry page](https://registry.doze-dev.com/doze/aws/).
doze-cloud is one Rust binary: the stack doze runs, and, started as `aws-plugin`, the module doze talks to.

## Without doze

doze-cloud also runs by itself. Each `module/aws/v<version>` release has a download for macOS (Apple silicon) and Linux
(x86_64 and arm64), one program with every service and the console:

```sh
./doze-cloud aws                          # the APIs on http://localhost:4566, the console on http://127.0.0.1:4567
eval "$(/path/to/doze-cloud aws env)"     # in another terminal: its AWS tools now come here
aws s3 mb s3://photos
```

[docs/aws/install.md](docs/aws/install.md) has the files, the first start and the build from source.

## What is here

| Part | Where |
|---|---|
| The aws module: the server, its services and their stores | `crates/doze-cloud`, `crates/aws-*` |
| The service models the protocol crates are generated from | `models/`, `codegen/` (`cargo xtask codegen`) |
| The web console doze-cloud serves (React), and the UI kit it is built from | `console/`, bundled into `crates/aws-console/web-dist` |
| How close each operation is to real AWS, scored against recordings | `docs/aws/COMPATIBILITY.md`, `conformance/` |
| What the standalone download holds, and its Homebrew formula | `packaging/` |
| Design notes and plans | `docs/port/aws/` |

doze-cloud builds on doze's module SDK (doze-module, doze-runtime, doze-store and their kin), taken from doze-dev/doze
by git at the commit `Cargo.toml` pins. It was cut from doze's history in the repository split (December 2026), so
`git log` reaches back to the module's first commit.

## Health

Run by doze, doze-cloud tells doze when something is wrong that stays wrong until it is mended, and doze shows it on
the instance with its fix. There is one such condition today:

- **Calls out over https fail** (bad; fix: Restart). The first call out over `https://` (an SNS https subscription, an
  API destination, an API Gateway HTTP integration, a JWT key fetch, the SES relay over TLS) found no certificate to
  trust: the machine's trust store could not be read. Every later such call fails the same way until doze-cloud
  restarts and reads the store again. Mend the store first (on Linux, install the `ca-certificates` package), then
  restart. Run without doze, `--ca-file <PEM>` names the authorities to trust instead.

It clears when the instance restarts. Nothing restarts it by itself. A failed write to a service's data is not
reported: the service reopens its files from disk at its next call. A container engine that cannot be reached is not
reported either: the call that needed it says so, and the next call looks for it again. A doze older than this module
hands it no channel, and nothing is said.

## Build and check

```sh
cargo build -p doze-cloud
just gates          # fmt, clippy, codegen, lint-size, fuzz-check, tests: what CI runs; push only when it exits 0
just weight         # doze-cloud's size, packages and idle memory against its line
just aws-web        # the console: build its bundle, lint, test (bun)
```

`just` lists the rest. `just hooks` opts in to the committed git hooks (`git config core.hooksPath .githooks`):
`pre-commit` checks the format, and `pre-push` refuses a tree the gates have not passed (`DOZE_SKIP_GATES=1 git push`
bypasses it), or one that could reach macOS and `just mac-check` has not passed on a Mac (`DOZE_SKIP_MAC=1`): CI has
no macOS job. Pull requests run CI (`.github/workflows/ci.yml`) when they get the `ci` label, only the jobs their
changes can reach ([tools/ci-plan](tools/ci-plan/README.md)), and merge through the merge queue, which runs every job;
main is changed only through the queue. [AGENTS.md](AGENTS.md) has the rules a change is held to. A module release is
a `module/aws/vX.Y.Z` tag ([docs/release.md](docs/release.md)), which doze's registry signs from this repository's
`aws` release.

## Trademarks

Amazon Web Services, AWS and the names of AWS services are trademarks of Amazon.com, Inc. or its affiliates. doze-cloud
implements those services' public APIs for local development; it is not affiliated with, endorsed by or sponsored by
Amazon.com, Inc. or its affiliates.

## License

Apache-2.0: see `LICENSE` and `NOTICE`.
