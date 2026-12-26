# doze-cloud (standalone)

doze-cloud answers the AWS APIs on your computer, for development: S3, SQS, SNS, DynamoDB, Lambda, IAM and more, 21
services at one address. The AWS SDKs and the `aws` command talk to it as they talk to AWS. It needs no AWS account, and
what you put in stays on your disk. It is not for production.

It is one program, `doze-aws`. This build runs by itself. It has every service and the web console; the only thing it
leaves out is the part that [doze](https://github.com/doze-dev/doze) talks to when it runs doze-cloud in a project.

## Run it

    ./doze-aws

The APIs are then at `http://127.0.0.1:4566`, and a console for your browser at `http://127.0.0.1:4567`. Both are for
this computer only. Ctrl-C stops it.

In another terminal, point the AWS tools at it. It prints this line, with the right path, when it starts:

    eval "$(/path/to/doze-aws env)"
    aws s3 mb s3://photos

Or set it by hand, there or in your program's settings:

    AWS_ENDPOINT_URL=http://127.0.0.1:4566
    AWS_REGION=us-east-1
    AWS_ACCESS_KEY_ID=test
    AWS_SECRET_ACCESS_KEY=test

Any other keys do as well. To type `doze-aws` from any folder, put the program in one that is on your `PATH`, such as
`/usr/local/bin`.

## The data

It is kept in `doze-aws-data`, in the folder you start it from, and is there again at the next start. `--data-dir` names
another folder. `doze-aws data` shows what is kept, and `doze-aws data reset` removes it all.

## More

| Command | |
|---|---|
| `doze-aws --help` | how to start, and the settings most people want |
| `doze-aws config print --help` | every setting |
| `doze-aws doctor` | checks what could be in the way |
| `doze-aws --listen 127.0.0.1:4666` | another port, when 4566 is taken (the console is on the one after it) |
| `doze-aws --version` | which release this is, and its services |

Python, Node.js and Ruby functions in Lambda run on the interpreter you have installed. ECS tasks, and functions made from container
images, need a container engine such as Docker or doze-containers. Nothing else needs either.

Which operations of which services it answers, and how closely, is in
https://github.com/doze-dev/doze-cloud/blob/main/docs/aws/COMPATIBILITY.md.

## macOS

For Apple silicon, macOS 11 or newer. The program is not notarised. If you downloaded the archive with a browser, macOS
refuses to open it; clear the quarantine flag once:

    xattr -d com.apple.quarantine ./doze-aws

An archive fetched with `curl` carries no such flag.

## Linux

For x86_64 and arm64, on a distribution with glibc 2.35 or newer (Ubuntu 22.04, Debian 12, Fedora 36, and later).

## Checking the download

`checksums.txt`, beside the archives on the release, holds each archive's SHA-256:

    shasum -a 256 -c checksums.txt --ignore-missing

## Licence

Apache License 2.0: see `LICENSE` and `NOTICE`. Source: https://github.com/doze-dev/doze-cloud (`crates/doze-aws`).

AWS, Amazon Web Services and the names of AWS services are trademarks of Amazon.com, Inc. or its affiliates. doze-cloud
is not affiliated with, endorsed by or sponsored by Amazon.
