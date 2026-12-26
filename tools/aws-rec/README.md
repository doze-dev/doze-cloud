# Tools for recording from AWS

For maintainers who record `conformance/snapshots` from a real account ([RECORDING.md](../../conformance/RECORDING.md)).
The tools sign in with the AWS profile `doze-rec-main` (`aws sso login --profile doze-rec-main`), through IAM Identity
Center, so no access key exists. They refuse to run in any account but the recorder's.

| | |
|---|---|
| `record.ts ecr ecs …` | records modules, one at a time, and sweeps after each |
| `teardown.ts` | lists everything named `doze-rec-…`, and KMS keys tagged `doze-rec=true`; `--delete` removes it and lists again; `--only sqs,s3` narrows it |
| `recorder-permission-set.ts` | writes the policy of the role that records |
| `permission-audit.ts` | compares what the scenarios call with what that policy allows |
| `seed-test.ts` | makes throwaway resources to test the teardown on; `--new` only the ECS, ECR and SES ones |
| `asl-corpus.ts` | records `conformance/jsonata-corpus.json` through Step Functions' `TestState`, which makes nothing |
| `recorder-scp.json` | a service control policy for an account made only for recording. Not in use |

What the policy keeps out, so those answers are unrecorded:

- **ECS**: running a task, and services that name subnets, which is how Fargate starts. The scenarios stay with
  clusters, definitions, and services of zero tasks.
- **ECR**: scans, replication and registry-wide settings. Images are a few hundred bytes.
- **SES**: every send, and verifying an address, because both write to somebody. Identities are domains under
  example.com.
- Whatever changes a whole account, and the Identity Center's own KMS key.

Two things to know when the sweep looks wrong: a deleted task definition shows as `DELETE_IN_PROGRESS` for a while, and
AWS matches `familyPrefix` of `ListTaskDefinitions` up to a hyphen only, so the sweep lists everything and filters by
name.
