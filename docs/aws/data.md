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

All of these remove data, and go by the machine's clock. If the clock is more than a day ahead of when the data was last in use, nothing
expires by it until it has held for an hour, so a clock set wrong for a moment costs you nothing. A laptop that was off
over the weekend looks the same: what ended meanwhile goes after an hour of use, which adds up over starts. A clock that
stays wrong for longer is believed.

Two things do not wait for that hour. A one-time schedule whose time is over by the clock is invoked, and is gone if you
asked for that. And `doze-cloud aws data` run while doze-cloud is stopped goes by the clock as it is, so set the clock
right before you remove old data with it.

Buckets, tables and queues otherwise grow until you empty them. Above 1 GB, doze-cloud says so when it starts
(`--data-warn-gb`).

## What survives

| | doze-cloud is killed | the system crashes | the power goes |
|---|---|---|---|
| Linux | kept | kept | kept |
| macOS | kept | kept | not certain: see below |
| macOS with `--full-fsync` | kept | kept | kept |

On macOS, an ordinary flush leaves data in the drive's own cache, and the drive may write that cache in any order. When the
power goes, the last writes can be lost, and a database file that was being written can be damaged so that its service
does not open. A laptop on its battery is at little risk; a desktop without a backup supply, or an external drive that is
pulled out, is at more.

`--full-fsync` waits until the drive has really stored each write. A write then takes about 4 ms longer, and it slows
every program that uses the drive, so it is off by default. Turn it on when the data matters more than the speed, or copy
the folder now and then while doze-cloud is stopped.

Work that was accepted is on disk too, and goes on after a restart: a Lambda event that has not run, a schedule's
invocation, an SNS message on its way to an HTTP endpoint. The attempts it had count, and so does its age:

- A Lambda event is not run once it is six hours old (or what you set), tried before or not, as on AWS. Friday's event
  does not run on Monday.
- An SNS message, a schedule's invocation and an EventBridge delivery are made however late when they were never tried.
  One that had failed is not tried again once an hour has passed since its first try for SNS, and 24 hours for the
  others (or what you set).

What is given up goes to its dead-letter queue or failure destination; without one, the log names it. If doze-cloud is
killed while one runs, it runs again, so it can happen twice but not be lost.

Ages go by the machine's clock as it is, with no hour of doubt as for what is removed. If the clock is wrong by hours at
a start, a Lambda event or a delivery that waits for another try can be given up, though little time has passed. Work
accepted while the clock was ahead counts as accepted at the start that finds it.

Some things are in memory only, and gone after any stop: the calls in the console's Live page, the Lab's rules, and the
list of refused calls. So are an S3 notification between the change of the object and its queue, topic or function, and
an EventBridge call to an API destination that waits for another try. A notification that was not taken is named in the
log. What a function printed is stored a moment after the call is answered, so a crash just then can
lose its last lines.

A stop also stops the ECS tasks doze-cloud started, and removes their containers and the volumes that belong to one
task. Kept volumes stay. The next start starts the tasks of your services again; tasks you ran by hand stay stopped
([ECS and ECR](containers.md#keep-a-service-running)).

## When your data seems to be gone

- **Another region.** Each region has its own data in the same folder. If the region you start in has none and another
  has, the start says so and names it. `--region` (`region` in `doze.hcl`) goes back. It is said until you use a service
  in the new region, so look at the first start.
- **Another folder.** The first lines of a start say which folder it uses. A folder from 0.3.15 or older is named
  `doze-aws-data` and is still found; 0.3.15 does not find one named `doze-cloud-aws-data`, so going back to it needs
  `--data-dir`.
- **Going back to 0.3.17 or older.** The volumes that ECS tasks share are found by a label. The data folder now
  keeps it in `containers-scope`; 0.3.17 makes it from the folder's path. For a folder made by a newer version it finds
  none of those volumes, and the tasks start with empty ones. They are not removed: the newer version finds them again.
- **A copy of a folder** has shared volumes of its own for ECS tasks, which start empty. A folder you rename keeps them,
  and so does a backup you put back in the folder's place. A folder that was moved by copying it and deleting the first
  one, as a move to another disk does, is a copy too. The start warns of it and names the old label. To have the old
  volumes back, stop doze-cloud, write that label over the first line of `containers-scope` in the folder, and start
  again. Do that only when the first folder is gone: two folders with one label remove each other's containers. That can
  also happen if you put a backup back and go on using the original under another name.
- **A disk that is not connected.** A data folder on one is refused, not made anew. If only the mount point is there,
  the start warns that no disk is mounted at it. On Linux a folder directly in `/mnt` may be a disk or a plain folder: if it
  is not there it is made, and the start warns of it.

## Reading while others write

A read can show a write that another client has not yet been told about. If that write then fails, because the disk is
full for example, the read showed something that was never stored.
