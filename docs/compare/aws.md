# doze-cloud beside Floci and AWS Emulator

Measured on 27 December 2026, on a MacBook Pro with an M5 Max. This page says how, gives every reading, and shows how to
repeat it. [Floci](https://floci.io/) and [AWS Emulator](https://github.com/aws/aws-emulator) are good tools that cover
far more of AWS than doze-cloud does; nothing here is a verdict on either.

| | Version |
|---|---|
| doze-cloud | the code of 27 December 2026, a release build |
| Floci | 2.7.0, its own image, run as its README says |
| AWS Emulator | 1.0.1401, AWS's own package, telemetry off |

## How

Each tool ran alone, in a Linux container of its own, in turn: five rounds, starting with a different one each time. The
client is AWS's own SDK for JavaScript, in a second container that shares the first one's network. It checks the content of
what comes back, so a wrong answer counts as a failure. There were none.

The work was the same for all: about 16,000 small calls and 20 files of 5 MB, on S3, SQS and DynamoDB
([client.ts](../../tools/compare/client.ts)).

## Memory

The middle of five rounds; the lowest and highest in brackets. MB, as Linux counts a process's memory (`VmRSS`).

| | doze-cloud | Floci | AWS Emulator |
|---|---|---|---|
| While idle | 13 (13 to 13) | 199 (199 to 199) | 505 (505 to 505) |
| After the work | 21 (19 to 21) | 487 (435 to 497) | 860 (836 to 881) |
| While idle, without the program file's own pages (`RssAnon`) | 1.7 | 28 | 245 |

The other two held the stored files in memory, about 100 MB of them, and doze-cloud held them on disk. Floci can do that
too: with `FLOCI_STORAGE_MODE=persistent` it used 244 MB after the work.

## Speed

Not on this page yet. The computer was busy with other work while these rounds ran, and some times moved by two to five
times between rounds. They are in the [readings](aws-readings.jsonl), and shouldn't be used to call any of the three fast
or slow.

## What each does behind the API

[does.ts](../../tools/compare/does.ts) makes a thing and then uses it. Only the thing's own right answer counts.

| | doze-cloud | Floci | AWS Emulator |
|---|---|---|---|
| A Python 3 and a Node.js function run | yes, as processes | yes, a container for each | yes, inside its own process |
| A message goes from SNS to SQS | yes | yes | yes |
| A Postgres made through RDS | not offered | PostgreSQL 16.3 in a container; all six queries | its own engine; three of the six queries |

The six queries: the version, a `jsonb` path, a `do` block with `perform`, a running total over `generate_series`, a GIN
index, and `create extension`.

## Do it again

You need Docker, or anything that takes its commands, and [Bun](https://bun.sh/). Put a release build of doze-cloud for
Linux beside the Dockerfile first.

```sh
cd tools/compare
bun install
docker build -t doze-cloud-beside -f doze-cloud.Dockerfile .
docker build -t aws-emulator -f aws-emulator.Dockerfile .
bun run.ts readings.jsonl 5 1000
```

`run.ts` starts containers named `tool`, `net` and `ready`, and removes them. For the second table, start one of the three
and run `does.ts` against it with `AWS_ENDPOINT_URL` set.

Did we do one of them an injustice? [Tell us](https://github.com/doze-dev/doze-cloud/issues), and we'll measure again.
