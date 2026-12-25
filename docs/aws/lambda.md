# Lambda in doze-cloud

doze-cloud runs Lambda inside `doze-aws`. A zip function runs as a process on this machine, under the runtime's own
interpreter. A container-image function runs in a container on a container engine. Both are invoked, logged, retried and
triggered as AWS does it, and both call the other services at doze-cloud's address. `docs/aws/COMPATIBILITY.md` lists every
operation and how closely each matches AWS.

## Zip functions

```sh
eval "$(doze-aws env)"
zip -j fn.zip handler.py
aws lambda create-function --function-name hello --runtime python3.13 --handler handler.main \
  --role arn:aws:iam::000000000000:role/hello --zip-file fileb://fn.zip
aws lambda invoke --function-name hello --payload '{"name":"doze"}' --cli-binary-format raw-in-base64-out out.json
```

- **Runtimes.** `python*`, `nodejs*` and `ruby*` run on the interpreter found on `PATH` (or the one `DOZE_LAMBDA_PYTHON`,
  `DOZE_LAMBDA_NODE` or `DOZE_LAMBDA_RUBY` names), under a Runtime API client built into doze-aws. `provided*` runs the
  `bootstrap` in the code, or the code itself when it is one file: a Go or Rust binary built for this machine. `java*` and
  `dotnet*` launch with `java` and `dotnet`, and are not tested yet.
- **Processes.** Each function gets warm processes, up to 8 for one version. A process waits 300 seconds for its next
  invocation (`--lambda-idle-secs`); at most 32 are alive at once (`--lambda-max-processes`), and the one idle longest makes room.
  A timeout ends the process and answers as AWS does (`Task timed out after 3.00 seconds`).
- **Memory.** `MemorySize` is passed to the function and reported, and is not enforced on a process (it is on a container).
- **Layers** go on the language's search path (`PYTHONPATH`, `NODE_PATH`, `RUBYLIB`, `PATH` and the library paths), in order.
  A layer of another account, or one that is not kept here, is accepted, and the function runs without it, with a warning in its
  log.

### In doze.hcl

Inside doze, a function can be declared in the `aws` module's block, with its code in a directory beside `doze.hcl`. doze
creates it, and keeps it as declared, when the stack starts:

```hcl
module aws "cloud" {
  queue "orders" {}

  function "ship" {
    runtime = "python3.13"
    handler = "app.main"
    code    = "functions/ship"
    env     = { STAGE = "dev" }
    timeout = 10

    trigger {
      queue = "orders"
      batch = 10
    }
  }
}
```

doze packages the folder (links followed, `.git` left out) and deploys it from a bucket of its own, `doze-function-code`. After
an edit, `doze sync` deploys it, and `doze sync --dry-run` lists the function as changed. Code that did not change is not
deployed again. A `function` block declares a zip function only; a container-image function is made with the API (below).

The function runs as a role of its own, `doze-<function>` (`doze-ship` here), which may do what the block connects: read its
trigger queues, send to its dead-letter queue and destinations, and write its logs. What its code calls beyond that is logged under
`iam = "soft"` and refused under `iam = "enforce"`, until you allow the role to:

```sh
aws iam put-role-policy --role-name doze-ship --policy-name orders-table --policy-document '{"Version":"2012-10-17",
  "Statement":[{"Effect":"Allow","Action":"dynamodb:*","Resource":"arn:aws:dynamodb:*:*:table/orders"}]}'
```

## Container-image functions

An image function runs in a container on a container engine that speaks Docker's API. Build the image with one of AWS's Lambda
base images (`public.ecr.aws/lambda/python:3.13` and the like) or your own runtime client, as for AWS.

```sh
docker build -t orders-fn .
aws ecr create-repository --repository-name orders-fn
# "repositoryUri": "<registry>/orders-fn"
aws ecr get-login-password | docker login --username AWS --password-stdin <registry>
docker tag orders-fn <registry>/orders-fn:1
docker push <registry>/orders-fn:1

aws lambda create-function --function-name orders --package-type Image \
  --code ImageUri=<registry>/orders-fn:1 --role arn:aws:iam::000000000000:role/orders
aws lambda invoke --function-name orders --payload '{}' --cli-binary-format raw-in-base64-out out.json
```

`<registry>` is the address in `repositoryUri` (`ecr.md` says which address applies where). The real ECR form of the same image
(`123456789012.dkr.ecr.us-east-1.amazonaws.com/orders-fn:1`) works too, so a template written for AWS needs no change.

### Where the image comes from

At the first invocation the image is made ready on the engine:

1. **The engine's own.** An image the engine already has under the exact `ImageUri` is used as it is, so a locally built image
   wins: `docker build -t <ImageUri> .` is enough, with no push.
2. **doze-cloud's ECR.** An image pushed to doze-cloud's ECR, named in any of its forms, is handed to the engine as an archive.
   The engine needs no login, no route to the registry and no insecure-registry setting.
3. **A pull.** Any other image (Docker Hub, `public.ecr.aws`) is pulled by the engine.

An ECR address of an image that was never pushed says to push it or to build it under that name. ECS tasks find their images the
same way.

### The engine

The engine is found at the first invocation of an image function, and no engine is contacted before:

| Where doze-aws runs | The engine |
|---|---|
| Inside doze | `aws { containers { socket } }` when given, else the engine doze hands the stack (its built-in engine). doze stops the stack's containers when it sleeps, and removes them with its data. |
| On its own | `--containers-socket`, else `DOCKER_HOST`, else the first socket that answers of doze-containers, Docker Desktop, OrbStack, Colima and Podman. |

With no engine, an invocation answers `InvalidRuntimeException` naming the sockets it tried and how to install one. The console's
Code tab names the engine a function runs on.

### What a container is given

- `ImageConfig`: `EntryPoint`, `Command` (the handler, for AWS's base images) and `WorkingDirectory`.
- `Architectures`: the platform the image is made ready and run for. With none given, the engine's own platform is used, where
  AWS uses x86_64. An image the engine has for another architecture is refused with the `docker build --platform` line.
- `MemorySize` as the container's memory limit; the timeout, concurrency and warm reuse as for zip functions.
- Lambda's environment and the function's own variables, with the Runtime API and `AWS_ENDPOINT_URL` at addresses the container
  reaches (next section).

Every container carries the label `dev.doze.owner`, and doze-aws removes only its own: those an earlier run left behind are
removed at the next start, on every engine the server started containers on (one list for the server, shared with ECS's tasks,
kept in `containers-used` in the data directory). A server that never started a container contacts no engine. Images are never
removed.

## Calling the other services

Every function is given `AWS_ENDPOINT_URL`, so an AWS SDK in it calls doze-cloud with no change, and keys: the function's role's,
or the test keys.

- **Inside doze**, the address is the stack's (`http://cloud.shop.doze:4566`), from a zip function and from a container on doze's
  engine alike. Queue URLs, S3 URLs and the like that a function is handed work from the Mac too, and stay the same after a
  restart. A container on doze's engine reaches the stack's other services by their names as well (`db.shop.doze:5432`).
- **On its own**, a zip function is given the address it was called at. A container is given `host.docker.internal` (Podman:
  `host.containers.internal`) at doze-aws's port; on Linux with Docker Engine the container uses the host's network.
- A function runs as its role: it holds a session for the role, so `--iam enforce` holds it to what the role allows.

## Invoking

- `Invoke`: `RequestResponse`, `Event` (202, retried twice after a failure, then to the dead-letter queue and the `OnFailure`
  destination) and `DryRun`; `LogType: Tail` returns the last 4 KB of the log. Each attempt of an `Event` runs the function as
  it is then: a retry after `UpdateFunctionCode` runs the new code. An event whose function (or version, or alias) was deleted
  before its next attempt is dropped and noted in doze-aws's log; its invoke configuration went with it, so nothing is sent to a
  destination. AWS does not document this case.
- A caller that goes away during an invocation (its connection closed) does not end it: as in AWS, the function runs to its
  end, its log and metrics are written, and its place in the function's reserved concurrency is given back when it finishes.
- `InvokeWithResponseStream` answers an event stream; a runtime that streams is sent on chunk by chunk.
- Function URLs: `http://<id>.lambda-url.<region>.localhost:<port>/`, or `/_aws/lambda-url/<region>/<id>/` on the gateway.
- Event source mappings poll SQS, Kinesis and DynamoDB streams: batch size and window, filters, `ReportBatchItemFailures`, retries,
  bisect and failure destinations. A stream's position moves only forward: a poller replaced while a batch was in flight (its
  mapping was updated) does not save the position it reached; the poller after it reads that batch again, as AWS may.
- S3 notifications, SNS subscriptions, EventBridge rules and Scheduler schedules invoke functions as on AWS.
- Durable functions run with AWS's durable execution SDKs unchanged.

## Logs

Each invocation's `START`, the lines the function printed, `END` and `REPORT` go to CloudWatch Logs, in `/aws/lambda/<name>` (or
the function's log group), when the invocation ends. They are written just after `Invoke` answers, so a test that reads them
right after should wait for the `REPORT` line. They are echoed to doze-aws's log too, unless `--lambda-quiet`. `REPORT` has no
`Max Memory Used`.

## Not built

- Container-image functions on Windows, and on rootless Docker on Linux (Podman works).
- A `function` block for an image in `doze.hcl`.
- The `AWS/Lambda` metrics other than `AsyncEventsDropped`.
- Event sources other than SQS, Kinesis and DynamoDB streams (Kafka, Amazon MQ, DocumentDB): refused with 501 by name.
  Tumbling windows, `ParallelizationFactor` above 1 and enhanced fan-out.
- Lambda Managed Instances (capacity providers) and `InvokeAsync`.
- Stored and not acted on: provisioned concurrency (reported ready; nothing is kept warm ahead), code signing, runtime management
  and recursion settings.
