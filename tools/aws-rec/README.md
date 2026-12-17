# aws-rec: the recorder account's tools

The recorder account is the main AWS account, reached through IAM Identity Center with the permission set
`doze-recorder-limited` (profile `doze-rec-main`; `aws sso login --profile doze-rec-main` every 8 hours). No access keys exist.

- `teardown.ts`: deletes everything named `doze-rec-*` (and KMS keys tagged `doze-rec=true`). Dry run by default; `--delete` deletes
  and then lists again. `--only sqs,s3` restricts it. Run it after every recording session. It refuses to run in another account.
- `seed-test.ts`: creates throwaway `doze-rec-td-*` resources to test the teardown. `--new` makes only the ECS, ECR and SES ones.
- `recorder-permission-set.ts`: generates the inline policy of the permission set (`bun recorder-permission-set.ts` writes the JSON).
- `recorder-scp.json`: a service control policy for a dedicated member account. Not used now (the member account is parked).

The Identity Center KMS key in the account is not ours and the policy denies touching it.

## ECS, ECR and SES (added 2026-12-17)

`bun tools/aws-rec/record.ts ecr ecs ses sesv2` records `conformance/tests/test_{ecr,ecs,ses,sesv2}.py`, one module at a time, each followed by a sweep.
What those scenarios may do is what the policy allows, and nothing in them costs money while it stands:

- **ECS**: the control plane. Clusters, task definitions, capacity-provider settings, services at a desired count of 0 and task sets of an
  external service. No task is run (`RunTask` and `StartTask` are denied), and a service that names subnets, which is how Fargate starts,
  is denied. The sweep removes services, clusters, capacity providers and task definitions (deregistered, then deleted; a deleted revision
  shows as `DELETE_IN_PROGRESS` for a while and is AWS's, not ours).
- **ECR**: small repositories with images of a few hundred bytes, pushed through the registry's `/v2/` API. The sweep force-deletes them.
  Image scans, replication, the registry policy and registry-wide settings are not touched (reads only).
- **SES**: v1 and v2 share one store. Identities are domains under example.com (an address identity would mail a verification
  message, so `ses:CreateEmailIdentity` on a name with `@` is denied). Nothing is sent: `ses:Send*` and `ses:VerifyEmail*` are denied.
  The sweep removes identities, templates, configuration sets and contact lists.
- Not recordable with this policy (those answers stay doze-cloud's own): sends, address verification, receipt rules and filters, the
  suppression list, dedicated IPs, tenants, import and export jobs, pull-through cache rules, repository creation templates, and every
  account-wide setting. `proof/aws-recorder-additions-2026-12-17.md` (in the workspace, outside this repository) lists what was granted
  and the cost risk of each.
- AWS matches `familyPrefix` of `ListTaskDefinitions` against the whole family name up to a hyphen: `doze-rec-` finds nothing, so the
  sweep lists every revision and filters by name.
