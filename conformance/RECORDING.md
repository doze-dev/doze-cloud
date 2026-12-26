# Recording from a real account

This is for maintainers: it makes real resources in a real AWS account. [README.md](README.md) says what a recording is
for.

## What it needs

- **An account you may make things in**, and its number, typed. `CONFORMANCE_AWS_ACCOUNT` must be the account your
  credentials belong to, or nothing is created.
- **The narrow role.** `tools/aws-rec` generates a policy that allows only names starting with `doze-rec-`, and denies
  what would cost money ([its README](../tools/aws-rec/README.md)). Every resource of a run has that prefix;
  `CONFORMANCE_NAME_PREFIX` changes it.
- **No redirection.** Unset `AWS_ENDPOINT_URL`, `AWS_ENDPOINT_URL_<SERVICE>` and `CONFORMANCE_ENDPOINT`.
- **Region `us-east-1`**, the default.

## Record

```sh
bun tools/aws-rec/record.ts sqs            # one module; more names for more
bun tools/aws-rec/record.ts s3:presigned   # only the scenarios that match
```

It runs one module at a time and sweeps the account after each. Underneath is:

```sh
cd conformance
AWS_PROFILE=<profile> CONFORMANCE_TARGET=aws CONFORMANCE_AWS_ACCOUNT=<account> CONFORMANCE_RECORD=1 \
  uv run --frozen pytest tests/test_sqs.py
bun ../tools/aws-rec/teardown.ts            # what is left; --delete removes it
```

The scenarios are meant to cost fractions of a cent: on-demand tables, empty queues, a few kilobytes. One that needs
something billed by the hour or the month says so at the top of its file.

Each snapshot file says when and against what it was recorded. Recording doze-cloud into `snapshots/` is refused,
because then it would be compared with itself.

## Afterwards

1. Read the diff. Labels made with `outcome` matter most: their scenario did not know what AWS would do. If a scenario
   expected a refusal and AWS allowed it, the run fails and writes nothing for it; correct the scenario.
2. Compare as usual. Fix doze-cloud in the direction the recording shows, or list the difference in `deviations.py` with
   its reason.
3. Where code rested on memory, its comment says `(memory)`. Change it to say recorded, with the date.
4. Run with `--save`, and generate `docs/aws/COMPATIBILITY.md` again.

One recording is one observation. Where AWS answered differently from one time to the next, say so beside the code.
