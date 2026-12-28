# doze-cloud beside Floci and AWS Emulator

Measured on 28 December 2026, on a MacBook Pro with an M5 Max. This page says how, gives every reading, and shows how to
repeat it. [Floci](https://floci.io/) and [AWS Emulator](https://github.com/aws/aws-emulator) are good tools that cover
far more of AWS than doze-cloud does; nothing here is a verdict on either.

| | Version |
|---|---|
| doze-cloud | 0.3.18, the release's own Linux program |
| Floci | 2.7.0, its own image, run as its README says |
| AWS Emulator | 1.0.1401, AWS's own package, telemetry off |

## How

Each tool ran alone, in a Linux container of its own, in turn: five rounds, starting with a different one each time. The
client is AWS's own SDK for JavaScript, in a second container that shares the first one's network. It checks the content of
what comes back, so a wrong answer counts as a failure. There were none.

The work was the same for all: about 16,000 small calls and 20 files of 5 MB, on S3, SQS and DynamoDB
([client.ts](../../tools/compare/client.ts)).

The containers ran on doze-containers 0.1.12, and the computer had little else to do. Floci ran twice in each round: as it
comes, with everything in memory, and with `FLOCI_STORAGE_MODE=persistent`, which saves to disk. doze-cloud always keeps
its data in files.

Every number is the middle of five rounds; where there are brackets, they hold the lowest and the highest.

## Memory

MB, as Linux counts a process's memory (`VmRSS`).

| | doze-cloud | Floci | AWS Emulator | Floci, saving to disk |
|---|---|---|---|---|
| While idle | 14 (14 to 14) | 210 (210 to 210) | 505 (505 to 505) | 222 (222 to 222) |
| After the work | 21 (21 to 22) | 500 (492 to 508) | 852 (848 to 882) | 266 (258 to 280) |
| While idle, without the program file's own pages (`RssAnon`) | 1.7 | 35 | 245 | 43 |

After the work, Floci as it comes and AWS Emulator held the stored files in memory, about 100 MB of them.

## Start and processor

| | doze-cloud | Floci | AWS Emulator | Floci, saving to disk |
|---|---|---|---|---|
| From the start of the process to its first right answer, ms | 15 (15 to 25) | 116 (107 to 357) | 342 (332 to 675) | 125 (116 to 135) |
| Processor time for the work, seconds | 1.9 (1.8 to 2.0) | 2.6 (2.6 to 2.8) | 6.6 (6.5 to 6.6) | 41.5 (41.1 to 42.6) |

Linux notes a process's start in steps of 10 ms, so a difference that small means nothing in the first row.

## Speed

Milliseconds for one call at a time, as the client sees it; lower is better.

| | doze-cloud | Floci | AWS Emulator | Floci, saving to disk |
|---|---|---|---|---|
| S3, put 1 KB | 0.81 (0.79 to 0.88) | 0.26 (0.21 to 0.27) | 0.35 (0.34 to 0.36) | 0.30 (0.25 to 0.30) |
| S3, get 1 KB | 0.14 (0.14 to 0.16) | 0.20 (0.17 to 0.21) | 0.26 (0.25 to 0.27) | 0.20 (0.18 to 0.22) |
| S3, put 5 MB | 16.9 (16.7 to 17.3) | 13.1 (12.5 to 14.1) | 72.5 (72.2 to 73.6) | 13.9 (13.3 to 14.4) |
| S3, get 5 MB | 1.6 (1.5 to 1.6) | 1.8 (1.6 to 2.0) | 9.9 (9.8 to 10.0) | 2.5 (2.4 to 3.3) |
| SQS, send | 0.31 (0.30 to 0.34) | 0.23 (0.18 to 0.26) | 0.21 (0.21 to 0.21) | 3.41 (3.35 to 3.59) |
| SQS, receive and delete | 0.59 (0.59 to 0.67) | 0.49 (0.44 to 0.49) | 0.42 (0.41 to 0.42) | 6.25 (6.22 to 6.33) |
| DynamoDB, put 1 KB | 0.38 (0.37 to 0.41) | 0.24 (0.18 to 0.25) | 0.22 (0.21 to 0.23) | 1.92 (1.86 to 1.98) |
| DynamoDB, get 1 KB | 0.10 (0.10 to 0.11) | 0.24 (0.17 to 0.25) | 0.21 (0.21 to 0.22) | 0.26 (0.17 to 0.27) |
| DynamoDB, query | 0.16 (0.16 to 0.17) | 0.29 (0.23 to 0.31) | 0.24 (0.24 to 0.25) | 0.31 (0.22 to 0.33) |

Calls a second with 16 at once; higher is better.

| | doze-cloud | Floci | AWS Emulator | Floci, saving to disk |
|---|---|---|---|---|
| DynamoDB, put 1 KB | 11,816 | 14,617 | 7,233 | 151 |
| S3, get 1 KB | 14,050 | 13,347 | 5,907 | 11,810 |

In short: doze-cloud was the quickest to read, and slower than Floci and AWS Emulator at small writes, which those two kept
in memory. The largest gap is S3's small put, about three times Floci's time. The slowest 1 in 100 of every call is in the
[readings](aws-readings.jsonl).

## What each does behind the API

[does.ts](../../tools/compare/does.ts) makes a thing and then uses it. Only the thing's own right answer counts.

| | doze-cloud | Floci | AWS Emulator |
|---|---|---|---|
| A Python 3 and a Node.js function run | yes, as processes | yes, a container for each | yes, inside its own process |
| A message goes from SNS to SQS | yes | yes | yes |
| A file put in S3 starts a function, which reads it and writes another | yes | yes | yes |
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

`run.ts` starts containers named `tool`, `net` and `ready`, and removes them. For the last table, start one of the three
and run `does.ts` against it with `AWS_ENDPOINT_URL` set.

Did we do one of them an injustice? [Tell us](https://github.com/doze-dev/doze-cloud/issues), and we'll measure again.
