# doze-cloud

[![ci](https://github.com/doze-dev/doze-cloud/actions/workflows/ci.yml/badge.svg?event=merge_group)](https://github.com/doze-dev/doze-cloud/actions/workflows/ci.yml)

The cloud APIs your app calls, answered by a program on your own computer. Today that means the AWS APIs: S3, SQS, SNS,
DynamoDB, Lambda, IAM and fifteen more. Point the AWS SDKs, the `aws` command, Terraform or the CDK at it, and they work
as they do against AWS. You need no AWS account, and what you store stays on your disk.

It is for development and tests. It runs on one machine, for one developer, so do not run production on it.

![The web console's live map: apps on the left, and the queues, tables and buckets they are calling](docs/aws/console.webp)

*The console's Live page, while an example shop is using it.*

## Install

There are three ways:

- **In a project.** [doze](https://github.com/doze-dev/doze) runs it for you when your project's `doze.hcl` has an `aws`
  module. See [AWS in a project](https://doze-dev.com/docs/aws/in-a-project/).
- **By itself, from source.** You need Rust from [rustup](https://rustup.rs) and a C compiler.

  ```sh
  git clone https://github.com/doze-dev/doze-cloud && cd doze-cloud
  cargo build --profile release-aws -p doze-cloud --no-default-features
  ./target/release-aws/doze-cloud --version
  ```

  `--no-default-features` leaves out the part that only doze uses.
- **By itself, ready-made.** Releases after 0.3.16 have a program for macOS (Apple silicon) and Linux on the [releases
  page](https://github.com/doze-dev/doze-cloud/releases). If you see none there yet, build it. [Running
  it](docs/aws/running.md#the-download) says which file to take.

The rest of this page writes `doze-cloud` without a path. Move the program to a folder on your `PATH`, or write its full
path each time.

## Make a bucket

Start it. The word after the program is the cloud you want.

```console
$ doze-cloud aws

  doze-cloud is up in 7 ms

    endpoint   http://localhost:4566
    console    http://127.0.0.1:4567
    serving    21 services in us-east-1, account 000000000000
    data       ./doze-cloud-aws-data

    use it     eval "$(doze-cloud aws env)"  in another terminal
    stop it    Ctrl-C  the data stays for the next start
    check it   doze-cloud aws doctor  when something looks wrong
```

A few log lines may come first. If the port is taken, choose another with `--listen 127.0.0.1:4666`, and give `env` and
the other commands the same `--listen`.

It keeps running in that terminal. Open a second one. The first line below points that terminal's AWS tools at your
computer, and nothing else on the machine changes. (`eval "$(doze-cloud aws env --unset)"` undoes it.) You need the [AWS
CLI](https://docs.aws.amazon.com/cli/latest/userguide/getting-started-install.html) for the others.

```console
$ eval "$(doze-cloud aws env)"
$ aws s3 mb s3://photos
make_bucket: photos
$ echo hello > hello.txt
$ aws s3 cp hello.txt s3://photos/
upload: ./hello.txt to s3://photos/hello.txt
$ aws s3 ls s3://photos
2026-12-26 21:07:09          6 hello.txt
```

Now open the console, `http://127.0.0.1:4567`, in a browser. It has no login and opens only on this computer. The bucket
is under **Resources**, and **Live** shows each call you just made.

Stop doze-cloud with Ctrl-C in the first terminal. The bucket is in the folder `doze-cloud-aws-data`, and it is there
again the next time you start from the same place. To throw everything away, run `doze-cloud aws data reset`, with the
server running or not. It names the folder, shows what it will remove, and asks first.

## Point your app at it

Your app needs these settings in its environment, and no change to its code:

```sh
AWS_ENDPOINT_URL=http://localhost:4566
AWS_REGION=us-east-1
AWS_ACCESS_KEY_ID=test
AWS_SECRET_ACCESS_KEY=test
```

Any keys do. An SDK too old to know `AWS_ENDPOINT_URL` takes the address in its client's settings.

## What it does not do

It runs 21 services, and AWS has over two hundred. A call to one it does not run, such as Cognito or EC2, is answered
with an error that says so. `doze-cloud aws --version` lists the 21.

Within a service, a few operations are refused, and the error says so. Others are accepted and what you sent is kept,
but nothing acts on it. S3 replication is one: the bucket remembers the rule, and no object is copied. Don't count on
the `aws` command to show you the difference. [COMPATIBILITY.md](docs/aws/COMPATIBILITY.md) has the known limits of each
service. It also says how closely each one matches answers we recorded from real AWS.

Missing permissions are logged and let through. Start with `--iam enforce` to have them refused
([Permissions](docs/aws/permissions.md)).

Lambda runs Python, Node.js and Ruby functions with the ones you have installed. Only ECS tasks and functions made from
container images need a container engine such as Docker.

<a id="health"></a>

## When something is wrong

`doze-cloud aws doctor` checks the port, the data folder, the disk and your terminal's settings, and says how to fix
what it finds.

**Calls out over https fail.** A few things call the outside world, such as an SNS subscription to an `https://` address
or an API Gateway integration. They need this computer's list of trusted certificates. doze-cloud reads the list once,
at the first such call; if it finds none, every https call fails until you restart it. On Linux, install the
`ca-certificates` package, then restart. You can also name a file of certificates yourself, with `--ca-file`. If doze
runs doze-cloud for you, doze shows this problem beside the `aws` module.

## Read on

- [Running it](docs/aws/running.md): SDKs, tests and CI, containers, the settings people change
- [Lambda](docs/aws/lambda.md), [ECS and ECR](docs/aws/containers.md), [email](docs/aws/ses.md), [CloudFormation, CDK
  and Terraform](docs/aws/cloudformation.md)
- [How it works](docs/architecture.md)
- [Every page](docs/README.md)

To change the code, start with [CONTRIBUTING.md](CONTRIBUTING.md).

## Licence and trademarks

Apache License 2.0: see `LICENSE` and `NOTICE`.

Amazon Web Services, AWS and the names of AWS services are trademarks of Amazon.com, Inc. or its affiliates. doze-cloud
is not affiliated with, endorsed by or sponsored by Amazon.com, Inc. or its affiliates; "compatible" means it answers
those services' public APIs.
