# ECS in doze-cloud

doze-cloud runs ECS inside `doze-aws`: clusters, task definitions, and tasks that run as containers on a container engine
(Colima, Docker Desktop, OrbStack, Podman, doze-containers), and services that keep them running.

## What works

```sh
eval "$(doze-aws env)"
aws ecs create-cluster --cluster-name orders
aws ecs register-task-definition --family web \
  --container-definitions '[{"name":"app","image":"nginx:1.27","memory":256,"portMappings":[{"containerPort":80}]}]'
aws ecs describe-task-definition --task-definition web
```

- Clusters: create (creating one that exists answers it), describe (`include` shows tags, settings, statistics,
  configuration and attachments), list, update, settings, delete. A deleted cluster is `INACTIVE` and still described, as on
  AWS; creating it again makes it `ACTIVE`.
- Capacity providers: `FARGATE` and `FARGATE_SPOT` are there, others can be made, described, updated and deleted, and a cluster
  names only ones that exist. None of them starts or scales anything.
- Container instances: a cluster has none. Listing them answers none, and one asked for by id is `MISSING`.
- Task definitions: register (each call is the family's next revision; a number is never given twice, even after a delete),
  describe by family (its latest `ACTIVE` revision), by `family:revision` or by ARN, list (by family, status, order), list
  families, deregister (`INACTIVE`), delete (`DELETE_IN_PROGRESS`, only once inactive).
- A definition is checked as ECS checks it before keeping it, and refused in AWS's words: each container has a name, an image
  and memory (its own or the task's, and no more than the task's), names are unique, one container is essential, `dependsOn`
  names containers of the same definition, a mount names a volume of the definition, ports are in range (and equal under
  `awsvpc`), and Fargate needs `awsvpc` with a `cpu` and `memory` it sells. Described definitions carry ECS's defaults
  (`essential`, `cpu`, empty lists, `protocol`, and `hostPort` equal to `containerPort` under `awsvpc` and `host`),
  `compatibilities` and `requiresAttributes`. `networkMode` is shown when the definition gave one; without one a task runs as
  `bridge`.
- Tags on clusters, task definitions, tasks, services and capacity providers.
- Tasks: `RunTask` (count 1 to 10, overrides, tags, `group`, `startedBy`), `StartTask` (the container instances are
  ignored), `StopTask`, `DescribeTasks`, `ListTasks`. See "Tasks" below.
- `doze-aws data` lists each task definition family (its revisions) and each cluster. A reset removes everything ECS keeps
  (definitions, clusters, tasks and services), stops every running task and waits until its containers are removed, then
  removes the clusters' networks; its count includes the tasks and services.

## Tasks

```sh
aws ecs run-task --cluster orders --task-definition web
aws ecs describe-tasks --cluster orders --tasks <task id or ARN>
aws ecs stop-task --cluster orders --task <task id or ARN> --reason deploying
```

A task runs as one container per container definition on the engine doze-cloud finds: `--containers-socket` (under doze,
`aws { containers { socket } }`), else, under doze, the engine doze hands the instance, else `DOCKER_HOST`, doze-containers,
Docker Desktop, OrbStack, Colima, Podman. No engine is looked for until the first task. With none, `RunTask` answers a failure
(`RESOURCE:ENGINE`) that says what was tried. FARGATE and EC2 tasks run alike.

- **Its life.** `PROVISIONING`, `PENDING` (images), `RUNNING` once every container that is to run has started, then
  `DEPROVISIONING` and `STOPPED`. An essential container that ends stops the task (`EssentialContainerExited`); `StopTask`
  stops each container, giving it its `stopTimeout` (30 s by default) before it is killed (`UserInitiated`); a task that cannot
  start says why (`TaskFailedToStart`: `CannotPullContainerError`, `ResourceInitializationError`). Exit codes, health and
  `runtimeId` (the engine's container id) are in `DescribeTasks`. A stopped task is described for an hour, then forgotten.
- **Images.** One the engine has under that name is used as it is, so a locally built image wins. One pushed to doze-cloud's
  ECR, named in any of its forms (`123456789012.dkr.ecr.us-east-1.amazonaws.com/app:v1` included), is handed to the engine as
  an archive: the engine needs no login and no route to the registry. Any other is pulled.
- **Containers.** `command`, `entryPoint`, `environment`, `workingDirectory`, `user`, `hostname`, `extraHosts`, cpu
  and memory (and `memoryReservation`), `healthCheck`, `portMappings` (published on 127.0.0.1: under `bridge` at the `hostPort` given, else one the engine picks; under
  `awsvpc` always one the engine picks, so a service's tasks never meet on a port; `networkBindings` says where), `dependsOn` (`START`, `COMPLETE`, `SUCCESS`, `HEALTHY`, each after what it waits for), `essential`,
  `stopTimeout`.
- **Volumes.** `volumes`, `mountPoints` and `volumesFrom` (what the other container's `mountPoints` mount). What each volume is:

  | In the task definition | Here |
  |---|---|
  | `host.sourcePath` | that path of this machine; a folder that is not there is made |
  | nothing but a name, or `dockerVolumeConfiguration` with the scope `task` | a volume the task's containers share, removed with the task |
  | `dockerVolumeConfiguration` with the scope `shared` | a volume kept for the cluster's next tasks (`doze-ecs-<scope>-<cluster>-<name>`) |
  | `efsVolumeConfiguration`, `fsxWindowsFileServerVolumeConfiguration` | a volume on this machine, empty at first and kept, one for each file system and root directory |
  | `configuredAtLaunch` (EBS) | a volume of the task, removed with it |

  Every volume uses the engine's own driver: `driver`, `driverOpts` and a file system's access options are kept in the
  definition and not used. A kept volume stays until you remove it: `docker volume ls --filter label=dev.doze.aws.ecs.cluster`
  lists them.
- **Secrets.** `secrets` are read when the task starts: SSM parameters by name or ARN (decrypted), Secrets Manager secrets by
  ARN, with `:json-key:version-stage:version-id`. A secret that cannot be read fails the task to start and names it.
- **Credentials.** Each container gets `AWS_REGION`, `AWS_DEFAULT_REGION`, `AWS_ENDPOINT_URL` and keys: the task role's
  (`taskRoleArn`, assumed through STS, so `--iam enforce` holds the task to its role), else the local test keys.
- **Logs.** A container with the `awslogs` driver writes each line to CloudWatch Logs, in `awslogs-group` (made first when
  `awslogs-create-group` is `true`; a missing group otherwise fails the task, as on AWS), stream
  `<awslogs-stream-prefix>/<container>/<task id>`. Other drivers are left to the engine (`docker logs` while it runs).
- **Events.** Each change of a task's `lastStatus` is put on the default event bus as `aws.ecs` / `ECS Task State Change`.
- **ExecuteCommand** is refused: tasks here run no Session Manager agent. The refusal gives the `docker exec` line for the
  container instead.

### Networks

A cluster has a network on the engine, `doze-ecs-<scope>-<cluster>`, while it has tasks: its first task makes it, and it is
removed with its last one, unless a container of your own is on it. An idle cluster has none.

- `awsvpc`: the task's containers share one network namespace, as they share an interface on AWS, so they reach each other on
  `localhost`; other tasks of the cluster reach the task by any of its container names. The namespace is held by the first
  container to start that nothing waits on to finish (a migration that others wait on to `SUCCESS` runs beside it). AWS holds
  it with a pause container; here it ends with the container that holds it.
- `bridge` (the default): each container is on the cluster's network under its own name.
- `host` and `none` are given to the engine as they are.

### Reaching doze-cloud and the stack from a task

- **Standalone.** `AWS_ENDPOINT_URL` is `http://host.docker.internal:<port>`: Docker Desktop, OrbStack, Colima and Podman carry
  that name to this machine. On Linux with Docker Engine the name is added to the container (`host-gateway`); doze-aws must then
  listen where the containers' bridge can reach it (`--listen 0.0.0.0:4566`), as a bridge network cannot reach this machine's
  127.0.0.1. Rootless Docker on Linux cannot reach this machine and is not supported.
- **Inside doze.** The engine doze hands the instance is used, and tasks reach doze-cloud by its `.doze` name (as functions do)
  and the stack's other services by theirs. With names off (the advertised address on loopback), tasks on any engine reach
  doze's front at the advertised port (`http://host.docker.internal:4566`), not doze-cloud's private port, which changes at
  every start: the URLs services hand back keep working after a restart.
- **When doze-cloud stops**, its tasks' containers are removed, and the clusters' networks with them. The next start marks
  the tasks that were running `STOPPED` (`TerminationNotice`) and removes any container, network or task volume a run that did not stop
  cleanly left. It knows them by the data directory: if that was deleted after such a run, they stay on the engine until you
  remove them
  (`docker network ls --filter label=dev.doze.aws.scope` lists the networks of every doze-cloud).

Not built: `environmentFiles` (the task fails to start and says so), FireLens, the task
metadata endpoint, `attachments` (empty: there is no ENI), placement constraints and strategies (accepted, not used).

## Services

```sh
aws ecs create-service --cluster orders --service-name api --task-definition api --desired-count 2
aws ecs update-service --cluster orders --service api --task-definition api:2
aws ecs describe-services --cluster orders --services api
```

- `CreateService`, `UpdateService` (desired count, task definition, `forceNewDeployment`), `DescribeServices` (with
  deployments, their service revisions and events), `ListServices`, `DeleteService` (refused while scaled above 0 unless
  `force`; the service is `DRAINING` until its tasks have stopped, and for at least five seconds, then `INACTIVE`).
- `ListServiceDeployments` and `DescribeServiceDeployments` read the deployments a service still shows.
- **Desired count.** A task of the service that stops is replaced. One that stops within 30 seconds of starting makes the next
  start wait, 10 seconds and doubling up to five minutes, so a crashing image does not loop.
- **Rolling deployments.** A new task definition (or `forceNewDeployment`) is a new `PRIMARY` deployment: its tasks start while
  the service runs at most `maximumPercent` of its desired count (200), and the old ones stop while `minimumHealthyPercent`
  (100) stay running and not `UNHEALTHY`. Then the deployment is `COMPLETED` and the service has reached a steady state. At a
  desired count of 0, with no task to wait for, a deployment completes five seconds after it was made.
- **External deployments.** A service made with the `EXTERNAL` deployment controller needs no task definition of its own. Its
  task sets are made, scaled, made primary, described and deleted; no task is started for them.
- **Discovery.** A service's tasks answer on the cluster's network by the service's name, so a task of another service in the
  cluster reaches `http://api:8080`. This stands in for Service Connect and Cloud Map names within a cluster.
- **After a restart** of doze-cloud the tasks the earlier run left are stopped (`TerminationNotice`) and each service starts
  its tasks again. This happens in a region before any request reaches it, so a task started after the restart is never
  taken for one of the earlier run's. The containers and networks the earlier run left are removed then, on every engine it
  used (one list for the server, shared with Lambda's image functions); the next task makes its cluster's network again.
- Load balancers, service registries, Service Connect settings, the deployment circuit breaker, blue/green deployments,
  placement and capacity provider strategies are kept as given and answered back; nothing acts on them.

## In the console

Resources, Compute and flow, ECS has four lists:

- **Clusters**, each with its counts and the services and tasks in it. A cluster can be made and deleted here.
- **Services**, a cluster at a time (the `default` cluster until another is picked; one no one made lists none). A service's
  page has its deployments, its tasks and its events, and links to its cluster and task definition. Services are made with the
  AWS CLI or a deploy tool; the console deletes one (with `force`).
- **Tasks**, a cluster at a time, running or stopped. A task's page has its containers (status, image, health, exit code, reason,
  address) and a **Logs** tab: each container's events from CloudWatch Logs, where its `awslogs` options send them, read again
  every 3 seconds while the task runs. A container with another log driver, or no stream prefix, says why there is nothing to
  read. The console stops a task.
- **Task definitions**, active or deregistered, each with its containers as registered. The console deregisters one.

Clusters, services, tasks and task definitions are tagged on their pages.

## Stored only

Accepted with 200, kept and not acted on (the answer carries `X-Doze-Held`): account settings, attributes, daemons, gateways
and Express services.

## Not built yet

Refused with 501 by name until they are built: `DescribeServiceRevisions`, `StopServiceDeployment`,
`ContinueServiceDeployment`, `ListServicesByNamespace` and task protection. Registering container instances and the agent's calls
are not planned: tasks run on the container engine doze-cloud finds, not on EC2 instances that register.
