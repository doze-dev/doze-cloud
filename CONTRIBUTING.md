# Contributing

Bug reports are welcome as [issues](https://github.com/doze-dev/doze-cloud/issues). The most useful ones have the
version (`doze-cloud --version`), the SDK or tool and its version, and the smallest thing that shows the problem. If AWS
answers differently, say what it answers: that settles most questions. Security problems go through
[SECURITY.md](SECURITY.md).

For a larger change, open an issue first, so nobody builds something we would have to turn down. The same goes for
missing operations: say what you use it for, because that decides whether it is built, stored or refused
([Decisions](docs/decisions.md#build-it-store-it-or-refuse-it)).

## Build

You need Rust, which `rustup` fetches at the version in `rust-toolchain.toml`, and a C compiler.

```sh
git clone https://github.com/doze-dev/doze-cloud && cd doze-cloud
cargo build -p doze-cloud
./target/debug/doze-cloud aws
```

The console's pages are already built and committed, so you need [bun](https://bun.sh) only to change them.
[`just`](https://just.systems) is optional; it lists shortcuts for the commands here.

[docs/development.md](docs/development.md) says what lives where, how it is tested, and how to add an operation.

## Check

```sh
cargo xtask gates
```

This runs the formatter's check, clippy, a few checks of our own and all the tests. It takes some minutes; `--quick`
leaves out the tests. If you change an answer an app can see, add a test, and say in the pull request how AWS behaves.

`just hooks` turns on the git hooks, which refuse a push that has not passed. There is a second check for Macs,
`cargo xtask mac-check`, because CI has none. If you have no Mac, push with `DOZE_SKIP_MAC=1` and say so in the pull
request.

A few rules the checks enforce:

- No `unsafe`, and no `unwrap`, `expect` or indexing outside tests. One panic would take every service down.
- Functions stay under 70 lines and files under 1,000. Split a file where it holds two ideas, and name each part for its
  idea.
- The program's size and memory have limits ([Weight](docs/development.md#weight)).
- Scripts are TypeScript, run with bun. Python is here only as something to test: boto3, and Lambda's Python functions.

## Send it

Open a pull request against `main`. A maintainer adds the label `ci`, which starts the checks your change can affect.
Once it is approved it goes through a merge queue that runs all of them.

Write the commit's subject as an instruction ("Answer unknown queues as SQS does") and give the reason in the body.
