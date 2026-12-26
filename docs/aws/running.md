# Running it

`doze-cloud aws` starts everything: the 21 services on `http://localhost:4566` and the console on
`http://127.0.0.1:4567`. This page is about running it by hand, in tests and beside containers. If your project has a
`doze.hcl`, doze starts it for you; see [AWS in a project](https://doze-dev.com/docs/aws/in-a-project/).

## The download

Each release `module/aws/v<version>` after 0.3.16 has an archive per system on the [releases
page](https://github.com/doze-dev/doze-cloud/releases):

| System | Archive |
|---|---|
| macOS 11 or newer, Apple silicon | `doze-cloud_<version>_darwin_arm64.tar.gz` |
| Linux, x86_64 | `doze-cloud_<version>_linux_amd64.tar.gz` |
| Linux, arm64 | `doze-cloud_<version>_linux_arm64.tar.gz` |

Unpack it and run `./doze-cloud aws` in the folder it makes. `checksums.txt` on the same page has each archive's
SHA-256; `shasum -a 256 -c checksums.txt --ignore-missing` checks what you fetched.

- **macOS** refuses a program that came through a browser, because this one is not notarised. Clear the mark once with
  `xattr -d com.apple.quarantine ./doze-cloud`. A download made with `curl` has no such mark.
- **Linux** needs glibc 2.35 or newer: Ubuntu 22.04, Debian 12, Fedora 36, or later.
- There is no download for Intel Macs or Windows. Build from source there, as the [README](../../README.md#install)
  shows. The code is built and tested on Windows, except that image functions do not run.

## Pointing things at it

In a terminal:

```sh
eval "$(doze-cloud aws env)"          # bash and zsh
doze-cloud aws env | source           # fish
doze-cloud aws env | Invoke-Expression  # PowerShell
```

It prints these lines, and clears settings that would send some calls elsewhere, such as a leftover `AWS_SESSION_TOKEN`:

```sh
export AWS_ENDPOINT_URL=http://localhost:4566
export AWS_REGION=us-east-1
export AWS_DEFAULT_REGION=us-east-1
export AWS_ACCESS_KEY_ID=test
export AWS_SECRET_ACCESS_KEY=test
```

`doze-cloud aws env --unset` undoes it. In an app, set the same variables. Any region works, and each keeps its own
resources.

Use `localhost`, not `127.0.0.1`. The SDKs put a bucket's name in front of the address (`photos.localhost`), and a
number has no place for that. If your system cannot find such names, as in some Linux containers, doze-cloud notices and
tells you to use `http://127.0.0.1:4566`. With a number, the SDKs put the bucket in the path instead.

Two Step Functions calls, `StartSyncExecution` and `TestState`, get `sync-` put in front of the address by the SDKs, and
the call fails with "Could not connect to the endpoint URL". For the `aws` command, set
`AWS_DISABLE_HOST_PREFIX_INJECTION=true`.

[Connect an app](https://doze-dev.com/docs/aws/connect/) has the setting for each language.

## In tests and CI

Start it on any free port with its data in a temporary folder, and wait for the health address:

```sh
data=$(mktemp -d)
doze-cloud aws --listen 127.0.0.1:4666 --data-dir "$data" --no-console &
server=$!
until curl -sf http://localhost:4666/_doze/health > /dev/null; do sleep 0.1; done

eval "$(doze-cloud aws env --listen 127.0.0.1:4666)"
aws sqs create-queue --queue-name orders     # your tests, instead of this

kill $server && wait $server
rm -rf "$data"
```

It has nothing to warm up, so one per test run is cheap. Two tests in one server can also keep apart by using different
regions.

AWS makes you wait 60 seconds before you reuse a deleted queue's name or purge a queue twice, and so does doze-cloud.
`--sqs-skip-60s-waits` turns that off.

If a test needs resources first, give the server a template: `--template stack.yml` creates the stack when it starts.

## From a container

A container's `localhost` is the container itself. On Docker Desktop, OrbStack and Colima, use
`http://host.docker.internal:4566`; on Podman, `http://host.containers.internal:4566`.

On Linux with Docker Engine a container cannot reach this machine's `127.0.0.1`, so doze-cloud must listen more widely,
and the container needs the name:

```sh
doze-cloud aws --listen 0.0.0.0:4566
docker run --add-host host.docker.internal:host-gateway -e AWS_ENDPOINT_URL=http://host.docker.internal:4566 my-app
```

`0.0.0.0` also lets in everybody on your network, and with no other setting they need no key. Read
[Permissions](permissions.md) first. The console stays on `127.0.0.1` whatever you choose.

## Settings

A setting can be a flag, an environment variable or a line in `doze-cloud-aws.toml` in the folder you start from. The
flag wins, then the variable, then the file. They share one name:

```sh
doze-cloud aws --iam enforce
DOZE_CLOUD_AWS_IAM=enforce doze-cloud aws
```

```toml
# doze-cloud-aws.toml
iam = "enforce"
services = ["s3", "sqs"]
```

The ones people change:

| Flag | Without it | |
|---|---|---|
| `--listen` | `127.0.0.1:4566` | the address. The console takes the port after it |
| `--data-dir` | `./doze-cloud-aws-data` | where everything is kept |
| `--services` | all | only these; the others answer with how to turn them on |
| `--iam` | `soft` | `enforce` refuses what IAM would refuse |
| `--auth` | `trust` | `verify` checks signatures and keys |
| `--template` | none | a CloudFormation template to apply at start |
| `--account` | `000000000000` | the account number in every ARN |
| `--containers-socket` | found by itself | the container engine, for ECS and image functions |
| `--no-console` | the console is on | |

`doze-cloud aws config print` shows every setting with its value and where the value came from. Its output is a valid
settings file. `doze-cloud aws config print --help` explains each one.

## When the port is taken

doze-cloud says which program has it and stops. Pick another port, and give `env` the same one:

```sh
doze-cloud aws --listen 127.0.0.1:4666
eval "$(doze-cloud aws env --listen 127.0.0.1:4666)"
```

If only the console's port is taken, doze-cloud says so and runs without the console.

`doze-cloud aws doctor` checks the rest:

```console
$ doze-cloud aws doctor

  doze-cloud aws doctor 0.3.17

    ok  running    pid 18838 at http://localhost:4566, 21 services in us-east-1
    ok  port       127.0.0.1:4566 is this doze-cloud
    ok  data       ./doze-cloud-aws-data, held by the running doze-cloud (pid 18838)
    ok  disk       525 GB free
    ok  kept       3.0 MB kept in the data directory
    ok  shell      AWS_ENDPOINT_URL is http://localhost:4566

  Everything is in order.
```

## Its own addresses

Everything under `/_doze/` is doze-cloud's own and not part of any AWS API:

| Address | |
|---|---|
| `/_doze/health` | says it is up, its version and its services. Open to anybody who can reach the port |
| `/_doze/data` | what `doze-cloud aws data` shows and removes |
| `/_doze/ses/messages` | the mail your app sent; see [Email](ses.md) |
| `/_doze/scheduler/<region>/<group>/<name>/fire` | a `POST` runs a schedule now, so a test need not wait |
| `/_doze/sns/DozeSmsSandbox?Region=us-east-1` | the one-time codes of the SMS sandbox, which no phone receives |

## Coming from `doze-aws`

Up to 0.3.16 the program was called `doze-aws`. If the folder `doze-aws-data`, the file `doze-aws.toml` or variables
`DOZE_AWS_…` are there and the new names are not, doze-cloud uses them and tells you the new names. It moves nothing.
