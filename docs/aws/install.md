# Install

doze-cloud is one program, `doze-aws`. There are two ways to have it:

| | How you get it | What it is |
|---|---|---|
| **In a doze project** | [doze](https://github.com/doze-dev/doze) fetches it when a `doze.hcl` has a `module aws` block | the APIs and the console, with your buckets and queues made for you, asleep when nobody uses it |
| **By itself** | the download below, or from source | the same services and console, started by hand |

The download leaves out one thing: the part doze talks to when it runs doze-cloud as a module. No service, setting or
page of the console is missing from it.

## The download

Each release `module/aws/v<version>` in [doze-dev/doze-cloud](https://github.com/doze-dev/doze-cloud/releases), from the
first one after 2026-12-26, has an archive per system, with `checksums.txt` beside them.

| System | Archive |
|---|---|
| macOS 11 or newer, Apple silicon | `doze-cloud_<version>_darwin_arm64.tar.gz` |
| Linux, x86_64 | `doze-cloud_<version>_linux_amd64.tar.gz` |
| Linux, arm64 | `doze-cloud_<version>_linux_arm64.tar.gz` |

Each holds `doze-aws`, `README.md`, `LICENSE` and `NOTICE`. The Linux programs need glibc 2.35 or newer (Ubuntu 22.04,
Debian 12, Fedora 36, and later). There is no download for a Mac with an Intel processor, or for Windows.

```sh
curl -LO https://github.com/doze-dev/doze-cloud/releases/download/module/aws/v<version>/doze-cloud_<version>_darwin_arm64.tar.gz
tar -xzf doze-cloud_<version>_darwin_arm64.tar.gz
cd doze-cloud_<version>_darwin_arm64
./doze-aws
```

To type `doze-aws` from any folder, move the program to one on your `PATH`, such as `/usr/local/bin`.

The macOS program is not notarised. An archive downloaded with a browser carries the quarantine flag, and macOS refuses
to open the program until it is cleared once: `xattr -d com.apple.quarantine ./doze-aws`. One fetched with `curl` has no
such flag.

**Checking a download:** `shasum -a 256 -c checksums.txt --ignore-missing`.

## The first start

```
$ ./doze-aws

  doze-cloud is up in 12 ms

    endpoint   http://127.0.0.1:4566
    console    http://127.0.0.1:4567
    serving    21 services in us-east-1, account 000000000000
    data       ./doze-aws-data

    use it     eval "$(/home/ann/doze-cloud_0.4.0_linux_amd64/doze-aws env)"  in another terminal
    stop it    Ctrl-C  the data stays for the next start
    check it   /home/ann/doze-cloud_0.4.0_linux_amd64/doze-aws doctor  when something looks wrong
```

In another terminal, the `use it` line points the AWS tools at it:

```sh
eval "$(doze-aws env)"
aws s3 mb s3://photos
aws s3 ls
```

By hand, for a program or a settings file, that is:

| Variable | Value |
|---|---|
| `AWS_ENDPOINT_URL` | `http://127.0.0.1:4566` |
| `AWS_REGION` | `us-east-1`, or any other |
| `AWS_ACCESS_KEY_ID`, `AWS_SECRET_ACCESS_KEY` | `test` and `test`; any other keys do as well |

**The data** is in `doze-aws-data`, in the folder you start it from; `--data-dir` names another. It is there again at the
next start. `doze-aws data` shows what is kept and removes it.

**When port 4566 is taken**, it says by which program, and what to type instead: `doze-aws --listen 127.0.0.1:4666`. The
console is always on the port after it, and the `use it` line it prints then names the port. If only that one is taken, doze-cloud says so and runs without the console.

`doze-aws --help` has the settings most people want, and `doze-aws config print --help` every one.

## From source

You need Rust (`rustup` picks up the version in `rust-toolchain.toml`) and a C compiler.

```sh
git clone https://github.com/doze-dev/doze-cloud && cd doze-cloud
cargo build --profile release-aws -p doze-aws --no-default-features   # what the download holds
cargo build --profile release-aws -p doze-aws                         # with the part doze talks to
./target/release-aws/doze-aws
```
