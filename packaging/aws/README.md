# doze-cloud (standalone)

doze-cloud answers the AWS APIs on your computer, for development: S3, SQS, SNS, DynamoDB, Lambda, IAM and more, 21
services at one address. The AWS SDKs and the `aws` command talk to it as they talk to AWS. It needs no AWS account, and
what you put in stays on your disk. It is not for production.

It is one program, `doze-cloud`, and the cloud is the word after it: `doze-cloud aws`. It has every service and the web
console. The part that [doze](https://github.com/doze-dev/doze) talks to, when it runs doze-cloud in a project, is not
in this download.

## Run it

    ./doze-cloud aws

The APIs are then at `http://localhost:4566`, and a console for your browser at `http://127.0.0.1:4567`. Both are for
this computer only. Ctrl-C stops it.

In another terminal, point the AWS tools at it. It prints this line, with the right path, when it starts:

    eval "$(/path/to/doze-cloud aws env)" aws s3 mb s3://photos

Or set it by hand, there or in your program's settings:

    AWS_ENDPOINT_URL=http://localhost:4566 AWS_REGION=us-east-1 AWS_ACCESS_KEY_ID=test AWS_SECRET_ACCESS_KEY=test

Any other keys do as well. To type `doze-cloud` from any folder, put the program in one that is on your `PATH`, such as
`/usr/local/bin`.

## The data

It is kept in `doze-cloud-aws-data`, in the folder you start it from, and is there again at the next start. `--data-dir`
names another folder. `doze-cloud aws data` shows what is kept, and `doze-cloud aws data reset` removes it all.

In a download before this one the program was `doze-aws`. A folder `doze-aws-data`, a file `doze-aws.toml` and variables
`DOZE_AWS_...` from then are still used, and the program says their new names (`doze-cloud-aws-data`,
`doze-cloud-aws.toml`, `DOZE_CLOUD_AWS_...`) when it starts.

## More

| Command | |
|---|---|
| `doze-cloud aws --help` | how to start, and the settings most people want |
| `doze-cloud aws config print --help` | every setting |
| `doze-cloud aws doctor` | checks what could be in the way |
| `doze-cloud aws --listen 127.0.0.1:4666` | another port, when 4566 is taken (the console is on the one after it) |
| `doze-cloud --version` | which release this is, and its services |

Python, Node.js and Ruby functions in Lambda run on the interpreter you have installed. ECS tasks, and functions made
from container images, need a container engine such as Docker or doze-containers. Nothing else needs either.

The guide is at https://github.com/doze-dev/doze-cloud/blob/main/docs/README.md. Which operations of which services it
answers, and how closely, is in https://github.com/doze-dev/doze-cloud/blob/main/docs/aws/COMPATIBILITY.md.

## macOS

For Apple silicon, macOS 11 or newer. The program is not notarised. If you downloaded the archive with a browser, macOS
refuses to open it; clear the quarantine flag once:

    xattr -d com.apple.quarantine ./doze-cloud

An archive fetched with `curl` carries no such flag.

## Linux

For x86_64 and arm64, on a distribution with glibc 2.35 or newer (Ubuntu 22.04, Debian 12, Fedora 36, and later).

## Checking the download

`checksums.txt`, beside the archives on the release, holds each archive's SHA-256:

    shasum -a 256 -c checksums.txt --ignore-missing

## Licence

Apache License 2.0: see `LICENSE` and `NOTICE`. Source: https://github.com/doze-dev/doze-cloud (`crates/doze-cloud`).

Amazon Web Services, AWS and the names of AWS services are trademarks of Amazon.com, Inc. or its affiliates. doze-cloud
is not affiliated with, endorsed by or sponsored by Amazon.com, Inc. or its affiliates.
