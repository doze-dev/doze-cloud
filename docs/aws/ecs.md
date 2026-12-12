# ECS in doze-cloud

doze-cloud runs ECS inside `doze-aws`. This first part keeps clusters and task definitions; running tasks and services on a
container engine is being built on top of it (see "Not built yet").

## What works

```sh
eval "$(doze-aws env)"
aws ecs create-cluster --cluster-name orders
aws ecs register-task-definition --family web \
  --container-definitions '[{"name":"app","image":"nginx:1.27","memory":256,"portMappings":[{"containerPort":80}]}]'
aws ecs describe-task-definition --task-definition web
```

- Clusters: create (creating one that exists answers it), describe (`include` `TAGS`, `SETTINGS`), list, update, settings,
  capacity providers (kept as given), delete. A deleted cluster is `INACTIVE` and still described, as on AWS; creating it again
  makes it `ACTIVE`.
- Task definitions: register (each call is the family's next revision; a number is never given twice, even after a delete),
  describe by family (its latest `ACTIVE` revision), by `family:revision` or by ARN, list (by family, status, order), list
  families, deregister (`INACTIVE`), delete (`DELETE_IN_PROGRESS`, only once inactive).
- A definition is checked as ECS checks it before keeping it: each container has a name and an image, memory (its own or the
  task's), names are unique, one container is essential, `dependsOn` names containers of the same definition, and Fargate needs
  `awsvpc` with the task's `cpu` and `memory`. Described definitions carry ECS's defaults (`essential`, `cpu`, empty lists,
  `protocol`, and `hostPort` equal to `containerPort` under `awsvpc` and `host`).
- Tags on clusters and task definitions.
- `doze-aws data` lists each task definition family (its revisions) and each cluster; a reset removes them.

## Stored only

Accepted with 200, kept and not acted on (the answer carries `X-Doze-Held`): account settings, capacity providers, attributes,
task sets, daemons, gateways and Express services.

## Not built yet

Refused with 501 by name until they are built: running tasks (`RunTask`, `StartTask`, `StopTask`, `DescribeTasks`, `ListTasks`),
services and their deployments, `ExecuteCommand` and task protection. The container instance and agent calls are not planned: tasks
run on the container engine doze-cloud finds, not on EC2 instances that register.
