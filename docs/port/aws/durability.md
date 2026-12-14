# What an acknowledged write means in doze-aws

A call that changes stored state (CreateQueue, SendMessage, PutItem, PutObject, StartExecution and the rest) is answered only after
its change is committed to the store under `--data-dir`. Each service's answer waits for its own commit. DynamoDB's actor takes the
next call while a commit is queued, and its reads see the queued writes, but the answer still waits for the commit. The table per
service is in `docs/port/weight.md`, "Workstream 7a".

What "committed" survives depends on the platform and on `--full-fsync`:

| | doze-aws killed or crashed | the OS crashes | power cut, or the drive loses power |
|---|---|---|---|
| Linux | kept | kept | kept: `fsync` flushes the drive's cache |
| macOS, default | kept | kept | the last writes still in the drive's cache can be lost |
| macOS, `--full-fsync` | kept | kept | kept: `F_FULLFSYNC` flushes the drive's cache |

**Why the macOS default is fsync(2).**
- `F_FULLFSYNC` empties the drive's whole cache, for every program on the machine, on every durable write.
- With it, DynamoDB PutItem ran at 270/s; with fsync(2) it ran at 1,400-2,270/s (weight.md, "Workstream 2").
- doze-kafka makes the same choice. Its `--fsync-on-ack` is the matching opt-in.
- A local emulator's data is test state, and a power cut is the rare case. Turn the flag on when it is not test state.

**Setting it.** Use any of these:
- the flag `--full-fsync`;
- the variable `DOZE_AWS_FULL_FSYNC=true`;
- `full-fsync = true` in `doze-aws.toml`.

It does nothing on Linux or Windows, whose flush already reaches the drive.

**What a read may see.** A read is answered from the service's memory at once; it does not wait for writes still being committed.
So a read made while another caller's write waits for its commit can see that write. If the commit then fails (a full disk), the
writer is told "could not save", the service reopens from disk, and the change is gone: the read saw something the disk never held.
Every acknowledged write is seen, as AWS promises; what a read may see beyond that is a write not yet acknowledged, for the time of
one commit. doze-cloud does not close this window: closing it would make every read that follows a write wait for that commit, and
it needs a commit to fail, which leaves the service refusing writes until it reopens. (`doze-store`'s `pending` module says the
same of the store underneath; `aws-actor`'s state table has the row.)

**Not covered:** what Lambda functions print is written to CloudWatch Logs a moment after the invocation answers, as AWS's own log
is. A crash in that moment can lose the last lines of a function's log, but never the answer itself. So `END`, `REPORT` and the last lines
may not be in the log yet when `Invoke` returns: a test that reads a function's log right after `Invoke` must poll for them (see
[stages/a13-lambda.md](stages/a13-lambda.md), "Logs").
