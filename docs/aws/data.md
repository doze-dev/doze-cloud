# Data and durability

Everything doze-cloud keeps is in one folder, `doze-cloud-aws-data` in the place you started it. `--data-dir` names
another. A change you were told succeeded is in that folder, and is still there after a crash of doze-cloud, `kill -9`
included.

## What is in it

Each service has a folder of its own, made when you first use it.

```console
$ doze-cloud aws data
doze-cloud keeps 3.0 MB in ./doze-cloud-aws-data

  S3               1.0 MB   2 buckets       largest: photos 183 B
  CloudFormation   1.0 MB   1 stack         largest: shop 6.7 KB
  SQS              1.0 MB   2 queues
…
$ doze-cloud aws data s3
S3 keeps 1.0 MB on disk

  photos    183 B  1 object
  album       0 B  0 objects
…
```

A database file takes about 1 MB even when it is nearly empty. One server at a time can use a folder; a second one says
which program holds it and stops.

Secrets and SecureString parameters are encrypted in the files, but the keys to them are in the same folder. Treat the
folder as you would treat the secrets.

## Free some space

These work whether doze-cloud is running or not. Each says what will go and asks first. `--dry-run` only looks, and
`--yes` does not ask.

```sh
doze-cloud aws data empty sqs orders                    # the messages; the queue stays
doze-cloud aws data empty s3 photos --older-than 7d     # or --prefix tmp/, or --old-versions
doze-cloud aws data empty lambda --unused               # code that no function uses any more
doze-cloud aws data reset s3                            # every bucket
doze-cloud aws data reset                               # everything
```

Each names the folder it is about before it asks, and the address of the server when one is running on it. With no
`--data-dir` that is the folder of the server at your address, wherever you type the command. If you name a folder and the
server at that address uses another, the command stops: it reads and removes nothing.

- Emptying a bucket also removes objects under Object Lock. Nothing else could free that space.
- Resetting KMS makes secrets and SecureString parameters unreadable, because their keys are gone.
- Resetting CloudFormation forgets the stacks and leaves what they made.

The console has the same buttons.

## What goes by itself

- **Logs** of a group with no retention of its own are kept 7 days and at most 100,000 lines (`--logs-retention-days`,
  `--logs-max-events`). A retention you set on a group wins over both. A group is tidied when somebody writes to it or
  reads it.
- **Metrics** are kept 24 hours (`--cloudwatch-retention-hours`).
- **Mail** is kept up to 1,000 messages or 50 MB ([Email](ses.md#how-much-is-kept)).
- **Step Functions** keeps the newest 1,000 finished executions of each state machine.
- Whatever the service itself ends: SQS retention, DynamoDB TTL, S3 lifecycle rules, ECR lifecycle policies.

Buckets, tables and queues otherwise grow until you empty them. Above 1 GB, doze-cloud says so when it starts
(`--data-warn-gb`).

## What survives

| | doze-cloud is killed | the system crashes | the power goes |
|---|---|---|---|
| Linux | kept | kept | kept |
| macOS | kept | kept | the last writes can be lost |
| macOS with `--full-fsync` | kept | kept | kept |

On macOS, an ordinary flush leaves data in the drive's own cache. The stronger one stalls every program on the machine
while it runs, so it is off by default.

Some things are in memory only, and gone after any stop: Lambda events waiting for a retry, a schedule's retries, the
calls in the console's Live page, the Lab's rules, and the list of refused calls. What a function printed is stored a
moment after the call is answered, so a crash just then can lose its last lines.

A read can show a write that another client has not yet been told about. If that write then fails, because the disk is
full for example, the read showed something that was never stored.
