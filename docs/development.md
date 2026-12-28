# Development

How the code is laid out, how to run it while you work, and how it is tested. For what a pull request goes through, see
[CONTRIBUTING.md](../CONTRIBUTING.md); for how the parts work together, [Architecture](architecture.md).

## Where things are

| Path | |
|---|---|
| `crates/doze-cloud` | the program: settings, commands, starting and stopping, the doze module |
| `crates/aws-gateway` | the HTTP front: routing, protocols, uploads, health |
| `crates/aws-wire`, `aws-schema`, `aws-auth` | what a service is to the gateway; decoding against the models; signatures |
| `crates/aws-peers`, `aws-actor` | the bus between services; saving before answering |
| `crates/aws-sqs`, `aws-s3`, `aws-lambda`, … | one crate per service |
| `crates/aws-iam-policy`, `aws-expr`, `aws-asl`, `aws-cron`, `aws-yaml`, … | engines that services share: policies, DynamoDB expressions, state machines, schedules, YAML |
| `crates/aws-containers`, `aws-webhook`, `aws-seal` | the container engine; outgoing web calls; secrets on disk |
| `crates/aws-model-*` | **generated** from `models/`: a table of each API's operations and shapes |
| `crates/aws-console`, `aws-lab` | the console's API and built pages; the Lab's rules |
| `console/` | the console's pages, in React ([its components](../console/packages/ui/README.md)) |
| `models/`, `codegen/` | AWS's published models ([where from](../models/PROVENANCE.md)) and what turns them into crates |
| `conformance/` | the comparison with real AWS ([its README](../conformance/README.md)) |
| `xtask/` | the checks behind `cargo xtask` |
| `tools/` | reports and recorders run by hand, what CI runs for a change ([ci-plan](../tools/ci-plan/README.md)), the Mac half of a release |
| `packaging/` | the download and its Homebrew formula |

Crates whose names start with `doze-` and are not in `crates/` come from [doze](https://github.com/doze-dev/doze) by git
tag: the actors (`doze-runtime`), the store (`doze-store`), file access (`doze-fs`), the image registry
(`doze-oci-registry`), the module protocol.

## Run what you build

```sh
cargo run -p doze-cloud -- aws --listen 127.0.0.1:4666 --data-dir /tmp/cloud-dev
eval "$(target/debug/doze-cloud aws env --listen 127.0.0.1:4666)"
```

Port 4666 stays out of the way of a doze-cloud you may already be running. `RUST_LOG=aws_sqs=debug` shows more of one
service.

To work on the console's pages, leave that running and start the dev server, which reloads as you type:

```sh
cd console && bun install --frozen-lockfile
cd apps/aws && DOZE_CLOUD_AWS_CONSOLE=http://127.0.0.1:4667 bun run dev
```

Before you commit, run `bun run build` in `console/` and commit `crates/aws-console/web-dist` with your change.

## The tests

`cargo test --workspace` needs Rust, and Python and Node.js 22 for Lambda's tests. A few kinds are worth knowing:

- **State machines.** A service's logic is tested without a network, and with a clock the test moves.
- **Over HTTP.** Each service crate also has tests that start a gateway and send it real requests.
- **The program.** `crates/doze-cloud/tests` starts the binary itself. With `DOZE_ACCEPTANCE=1` it also drives the doze
  module with the `aws` command.
- **Containers.** Tests use a stand-in for the engine, whose containers are ordinary processes. Nothing in `cargo test`
  touches Docker.
- **Fuzzing.** Each parser of bytes from outside has a target. `just fuzz-list` names them, and
  `just fuzz aws-yaml fuzz_yaml 60` runs one for a minute. It needs nightly Rust and `cargo-fuzz`. A parser is marked
  `// fuzz:parser <target>`, and `cargo xtask fuzz-check` fails if the target does not exist.
- **The console in a browser.** `just aws-e2e` drives the real program in Firefox, WebKit and Chromium. It is slow.

Large uploads have a check of their own, run by hand:
`bun crates/aws-s3/tests/large_upload.ts target/release-aws/doze-cloud 1024 64`.

## Held to real AWS

`conformance/` has scenarios written once, for boto3. Run against a real account, they record what AWS answered. Run
against doze-cloud, they compare:

```sh
cargo build -p doze-cloud
cargo xtask conformance --cmd "$PWD/target/debug/doze-cloud aws --listen {addr} --data-dir {data} --account 111122223333" sqs
```

You need [uv](https://docs.astral.sh/uv/) for it, and no AWS account. Leave out `sqs` to run all of them. CI does not
run this, so run the module of the service you changed. With `--save` the scores go to `conformance/results.tsv`, and
[COMPATIBILITY.md](aws/COMPATIBILITY.md) shows them.

COMPATIBILITY.md itself is generated. When you build an operation or change what one does, edit
`docs/aws/compatibility-notes.toml` where words are needed, then:

```sh
bun tools/compat/generate.ts --bin target/debug/doze-cloud
```

## Add an operation

1. Its shape is already there: the model crate has every operation of the service. If AWS answers something the
   published model does not say, add it to `codegen/overlays/<service>.json` and run `cargo xtask codegen`. Never edit a
   generated crate.
2. Name it in the service's dispatch, in `core.rs` for most services. From then on it counts as built.
3. Say which permission it needs, in the service's `authz.rs`.
4. Write a scenario in `conformance/tests`. Without an account it is counted as unverified, and somebody with one can
   record it.
5. Generate COMPATIBILITY.md again.

If what you store changes: new members need a default, and a new variant of an enum goes last, because the files hold
its position and not its name.

## Weight

`cargo xtask weight doze-cloud doze-cloud-alone` builds both forms of the program and compares size, number of packages
and idle memory with `xtask/weight-limits.txt`. The limits are for Linux on x86_64, where CI measures. A Mac's program
is smaller, so passing here does not mean passing there. If a change needs a higher limit, raise it in the same commit
and write the reason beside the line.
