# Decisions

Choices in the code that look odd until you know the reason.

## What AWS answered decides

AWS's documentation and AWS's behaviour differ, and apps depend on the behaviour. So the same calls were made against a
real account, the answers are in `conformance/snapshots`, and doze-cloud is compared with them. Some surprises from it:

- KMS and Step Functions answer 400 for errors their published models call 404 or 409.
- API Gateway's `UpdateRoute` answers 201.
- EventBridge Scheduler accepts `rate(5 minute)`.
- Whoever calls Kinesis's `SubscribeToShard` again within five seconds takes over the subscription.

One recording is not always the whole truth. SQS once counted a moved message as 0 and once as 1. The comment beside
such code says so.

## Build it, store it, or refuse it

AWS has far more operations than a laptop needs, and most of the rest still turn up in templates. What happens to one
that is not built depends on what an app would do with the answer.

- **Store it**, if it only sets something up. A Terraform run that configures a maintenance window should not fail
  because no window will ever open. The request is checked, kept and shown again, the answer has the header
  `X-Doze-Held: stored, not active`, and the log warns once.
- **Refuse it** with a 501, if the answer is data the app acts on. An empty list of scan findings would say "no
  vulnerabilities".

[COMPATIBILITY.md](aws/COMPATIBILITY.md) lists the operations of both kinds, from the program itself. A built operation
can have a setting that nothing acts on, such as S3's replication rules, and then there is no header. Those are written
down by hand in `compatibility-notes.toml`, so if you find one that is missing, add it.

## Light

It runs beside an editor, a browser and the app itself, often all day, so what it costs while nobody uses it matters
more than its top speed. That explains several things:

- The program is compiled for size (`opt-level = "z"`).
- The descriptions of the APIs are packed tables read by one decoder. Generated types with a serialiser for each came
  out several times larger.
- One serving thread. Each further one keeps memory of its own, and a laptop's traffic does not need it.
- At most eight threads for blocking work, where the runtime's default is 512. A burst of large downloads once left
  dozens of threads' memory behind.
- Services open at their first call and close when idle.
- `xtask/weight-limits.txt` has a limit for size, packages and idle memory. A change that needs more raises it and says
  why, in the same commit.

## Answered after the flush, and flushes are shared

"Saved" should mean saved, so a change is answered only when it is on disk. One flush per change would be slow, so the
changes of everybody waiting go in one.

On macOS the flush is `F_BARRIERFSYNC`: the drive writes what it was given before anything that comes later, and nobody waits
for that. A plain `fsync` leaves the order to the drive, and a power cut could then damage a database. The stronger
`F_FULLFSYNC` empties the drive's cache for every program on the machine and made DynamoDB's writes several times slower. The
price is that a power cut can lose the last ones.
`--full-fsync` is there for whoever minds.

## Functions are processes

Lambda runs functions in a Linux container. Here a zip function is a process under your own interpreter: it needs no
container engine, starts at once, and a debugger can attach to it. The price is that you get your computer's Python and
your computer's system. If that matters, use an image function.

## IAM warns before it refuses

Refusing by default would make the first hour about policies. Saying nothing would hide the missing permission until the
first deployment. So the default evaluates everything, logs what AWS would refuse, and lets it through.

## A template may name things that are not here

A real template has a user pool or a load balancer in it. Failing would mean keeping a second template for local use. So
CloudFormation skips what doze-cloud does not run, and says so on the resource. `--cfn-unsupported fail` is for people
who would rather know at once.

Most of the helper functions the CDK puts in a template need Node.js and the real AWS. The common ones are done by
doze-cloud itself.

## The console has its own port

S3 serves people's files on the main port. If the console lived there, a page in a bucket could script it.

## Certificates come from the system, through its own tool

On macOS the list of trusted certificates is read with `/usr/bin/security`. Linking Apple's security framework added
megabytes to the memory of a server that may never make an outgoing call. All of the keychain's certificates are
trusted, yours included.

## The system's allocator, no `unsafe`

Memory that was freed can stay with the process for a while. The usual cures are another allocator, a C dependency, or
calls that need `unsafe`, which the workspace forbids. Instead, big work takes turns and buffers are kept small.

## JSONata is worth its size

The query language of Step Functions comes from the crate `jlens-core`. It is one of the largest parts of the program
and brings its own regular-expression engine. Without it, new state machines written for AWS would not run. It can be
left out with the feature `jsonata` of `aws-sfn`.

## One program, and the cloud is a word

The command is `doze-cloud aws`, so another cloud can be another word and not another program. AWS is not part of the
product's name, because the name is not ours to use. What belongs to the command carries both words:
`doze-cloud-aws.toml`, `./doze-cloud-aws-data`, `DOZE_CLOUD_AWS_…`.
