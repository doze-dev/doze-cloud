# ECS and ECR

ECS runs your task definitions as real containers on the container engine you already have. ECR is an image registry
inside doze-cloud: you push to it and pull from it with `docker`, and tasks and functions find their images there.

## The container engine

ECS tasks and image functions need one. Nothing else in doze-cloud does, and it looks for one only when the first task
or image function starts. It takes the first of these:

1. `--containers-socket`, if you gave it
2. `DOCKER_HOST`
3. the first that answers of doze-containers, Docker Desktop, OrbStack, Colima and Podman

With none of them, `run-task` answers a failure that says what was tried. When doze runs doze-cloud, it hands over its
own engine.

## Run a task

```console
$ aws ecs create-cluster --cluster-name shop --query cluster.status
"ACTIVE"
$ aws ecs register-task-definition --family web --container-definitions '[{
    "name": "web", "image": "nginx:alpine", "memory": 256,
    "portMappings": [{"containerPort": 80}],
    "logConfiguration": {"logDriver": "awslogs", "options": {
      "awslogs-group": "/ecs/web", "awslogs-create-group": "true",
      "awslogs-region": "us-east-1", "awslogs-stream-prefix": "web"}}}]' --query taskDefinition.revision
1
$ task=$(aws ecs run-task --cluster shop --task-definition web --query 'tasks[0].taskArn' --output text)
$ aws ecs wait tasks-running --cluster shop --tasks $task
$ aws ecs describe-tasks --cluster shop --tasks $task --query 'tasks[0].containers[0].networkBindings[0]'
{
    "bindIP": "127.0.0.1",
    "containerPort": 80,
    "hostPort": 32768,
    "protocol": "tcp"
}
```

nginx now answers on `http://localhost:32768`. A container's port is published on `127.0.0.1`: at the `hostPort` you
gave, or one the engine picks. With `awsvpc` it is always picked, so two tasks never fight over a port. The container's
output is in the log group `/ecs/web`, and on the task's page in the console.

Fargate and EC2 tasks run the same way. If a task does not start, `stoppedReason` says why, in AWS's words. Stopped
tasks are listed for an hour.

What a task gets:

- **Images.** One the engine already has under that name wins, so a local build needs no push. Then doze-cloud's own
  ECR, also when the name is AWS's (`123456789012.dkr.ecr.us-east-1.amazonaws.com/app:v1`). Anything else is pulled.
- **Keys and address.** `AWS_ENDPOINT_URL`, a region, and the keys of the task's role. On Linux with Docker Engine,
  doze-cloud must listen where the container can reach it: `--listen 0.0.0.0:4566`, with the warning in [Running
  it](running.md#from-a-container).
- **Secrets** from SSM and Secrets Manager, read when the task starts. One that cannot be read stops the task and is
  named.
- **Its neighbours.** Tasks of a cluster reach each other by container name, or by the service's name. With `awsvpc`,
  the containers of one task share `localhost`.
- **Volumes.** A host path is that path on your machine. An EFS or FSx volume is an empty folder that is kept, and an
  EBS volume goes with the task. `docker volume ls --filter label=dev.doze.aws.ecs.cluster` lists the kept ones.

## Keep a service running

```sh
aws ecs create-service --cluster shop --service-name api --task-definition web --desired-count 2
aws ecs update-service --cluster shop --service api --force-new-deployment
```

A task that stops is replaced. If it stopped within 30 seconds, the next start waits, 10 seconds at first and up to 5
minutes, so a broken image does not spin. A new task definition is rolled out as on AWS, within the minimum and maximum
percentages you set.

When doze-cloud stops, so do the tasks, and what a container wrote outside a kept volume or a host path is gone. At the
next start each service starts its tasks again; tasks you ran by hand stay stopped.

## Push an image

```console
$ aws ecr create-repository --repository-name team/app --query repository.repositoryUri --output text
localhost:4566/000000000000/us-east-1/team/app
$ aws ecr get-login-password | docker login --username AWS --password-stdin localhost:4566
Login Succeeded
$ docker tag app:dev localhost:4566/000000000000/us-east-1/team/app:dev
$ docker push localhost:4566/000000000000/us-east-1/team/app:dev
```

The login lasts 12 hours. As on AWS, the repository must exist before you push, and an immutable tag cannot be moved.

On a Mac this can fail, because the engine that pushes runs in a virtual machine and may not find `localhost:4566` on
your Mac. It works with doze-containers. With the others you have three ways:

- Do not push. Tag the image with the repository's address, and tasks and functions use it from the engine.
- Push with a tool that runs on the Mac itself: `crane push app.tar localhost:4566/000000000000/us-east-1/team/app:dev`.
- Push to `host.docker.internal:4566/…` and list that address among the engine's `insecure-registries`, since the
  registry speaks plain HTTP. Your engine's documentation says where that setting is.

In a doze project the address has a name instead (`000000000000.dkr.ecr.us-east-1.aws.shop.doze:4566/team/app`), also
over plain HTTP. See [ECS and ECR](https://doze-dev.com/docs/aws/ecs-ecr/) on doze's site.

Lifecycle policies delete images when you set the policy, after a push, and every ten minutes while ECR is in use. The
disk gets the space back when the images are an hour old; `doze-cloud aws data compact` does not wait for the next
round.

## What is missing

- **ECS Exec.** Tasks run no Session Manager agent. The refusal gives you the `docker exec` line to use instead.
- **Load balancers, Service Connect, Cloud Map, autoscaling, the deployment circuit breaker, placement.** They are
  stored and shown, and nothing acts on them. Use the service's name on the cluster's network.
- `environmentFiles` (the task does not start and says so), FireLens, and the task metadata address.
- EventBridge rules, schedules and Step Functions cannot start a task.
- Rootless Docker on Linux.
- **ECR** scans no images, copies none to other regions, and pulls none through from other registries. A repository
  policy is stored and not applied: whoever has the login gets in.

[COMPATIBILITY.md](COMPATIBILITY.md) has every operation.
