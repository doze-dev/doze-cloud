# Lambda

A function uploaded as a zip runs as a process on your machine, under the Python, Node.js or Ruby you have installed. A
function made from a container image runs in a container. Both are invoked, retried, triggered and logged as on AWS, and
the SDK inside them talks to doze-cloud without any change.

## Make one and call it

`app.py`:

```python
def main(event, context):
    print("hello", event["name"])
    return {"greeting": f"Hello, {event['name']}"}
```

```console
$ zip -q fn.zip app.py
$ aws lambda create-function --function-name hello --runtime python3.13 --handler app.main \
    --role arn:aws:iam::000000000000:role/hello --zip-file fileb://fn.zip --query State
"Active"
$ aws lambda invoke --function-name hello --payload '{"name":"doze"}' \
    --cli-binary-format raw-in-base64-out out.json
{
    "StatusCode": 200,
    "ExecutedVersion": "$LATEST"
}
$ cat out.json
{"greeting": "Hello, doze"}
```

What the function printed is in CloudWatch Logs, and in doze-cloud's own output too (unless you give `--lambda-quiet`):

```console
$ aws logs tail /aws/lambda/hello
2026-12-26T15:37:38.272000+00:00 2026/12/26/[$LATEST]249ff6bba… START RequestId: 855d0254-… Version: $LATEST
2026-12-26T15:37:38.321000+00:00 2026/12/26/[$LATEST]249ff6bba… hello doze
2026-12-26T15:37:38.321000+00:00 2026/12/26/[$LATEST]249ff6bba… END RequestId: 855d0254-…
2026-12-26T15:37:38.321000+00:00 2026/12/26/[$LATEST]249ff6bba… REPORT RequestId: 855d0254-…	Duration: 0.27 ms	…
```

The log is written a moment after `invoke` answers, as on AWS. A test that reads it should wait for the `REPORT` line.

## Runtimes

| `--runtime` | Runs with |
|---|---|
| `python…`, `nodejs…`, `ruby…` | the interpreter on your `PATH`, whatever its version. `DOZE_LAMBDA_PYTHON`, `DOZE_LAMBDA_NODE` and `DOZE_LAMBDA_RUBY` name another |
| `provided…` | the `bootstrap` file in the zip. A Go or Rust program must be built for this machine, not for Linux |
| `java…`, `dotnet…` | the `java` or `dotnet` on your `PATH`. No test covers these |

The version in the runtime's name is not checked: a `python3.13` function runs on Python 3.12 if that is what you have.
Use an image function where the exact version or Linux matters.

A function's process sees your shell's environment, except the variables that start with `AWS_`, plus the function's own
settings. On macOS it does not see your `DYLD_` variables either: put those in the function's settings.

Processes stay warm for 5 minutes (`--lambda-idle-secs`). One version has at most 8, and all functions together 32
(`--lambda-max-processes`). When all are busy, a call waits up to 10 seconds and is then throttled. A function that runs
past its timeout is stopped. Its memory setting is reported and not enforced; for an image function it is.

Layers work. One that belongs to another account is not fetched: the function runs without it, and its log says so.

## Triggers

SQS, Kinesis and DynamoDB streams are polled through event source mappings, with batches, filters, partial failures and
failure destinations. S3 notifications, SNS subscriptions, EventBridge rules and schedules call functions as on AWS. So
do API Gateway and Step Functions. A function URL looks like `http://<id>.lambda-url.us-east-1.localhost:4566/`.

An event sent with `--invocation-type Event` is tried again after 1 second and after 2 more, then goes to the
dead-letter queue or the failure destination. One that finds the function busy, or cannot be run yet (the container
engine is off, the image is not built), waits, and is tried again: soon at first, then every five minutes, for up to
six hours. Of many events that wait for the same thing, one is tried. The wait ends at once when a busy function has
room again, when a call runs the image, or when you change the function's code, its configuration, an alias or its
reserved concurrency. Events for a version that runs do not wait for those of one that cannot. Events that still wait
when doze-cloud stops are run after the next start.

A function runs as its role. By default, a call its role does not allow is logged and let through. With `--iam enforce`
it is refused; see [Permissions](permissions.md).

## Image functions

These need a container engine; [ECS and ECR](containers.md#the-container-engine) says which ones, and how it is found.
Build on one of AWS's base images:

```dockerfile
FROM public.ecr.aws/lambda/python:3.13
COPY app.py .
CMD ["app.main"]
```

```sh
repo=$(aws ecr create-repository --repository-name greet --query repository.repositoryUri --output text)
docker build -t $repo:1 .
aws lambda create-function --function-name greet --package-type Image --code ImageUri=$repo:1 \
  --role arn:aws:iam::000000000000:role/greet
aws lambda invoke --function-name greet --payload '{"name":"doze"}' --cli-binary-format raw-in-base64-out out.json
```

There is no push in that. An image the engine already has under that exact name is used as it is. Otherwise doze-cloud
looks in its own [ECR](containers.md#push-an-image), and then lets the engine pull it.

Inside the container, `AWS_ENDPOINT_URL` leads back to doze-cloud. On Linux with Docker Engine the container uses the
machine's own network for that.

Containers are removed when doze-cloud stops. If it was killed, the next start removes them. Images stay.

## In a doze project

A `function` block in `doze.hcl` packages a folder and deploys it when the stack starts. See [Lambda, API Gateway and
Step Functions](https://doze-dev.com/docs/aws/functions/) on doze's site.

## What is missing

- Streaming a response from a Node.js function (`awslambda.streamifyResponse`). A function URL's `RESPONSE_STREAM` mode
  is stored and not used.
- Triggers from Kafka, Amazon MQ and DocumentDB. They are refused.
- Tumbling windows, provisioned concurrency, code signing and runtime management are stored, and nothing acts on them.
- Image functions on Windows, and on rootless Docker on Linux. Podman works there.
- `Max Memory Used` in the `REPORT` line.

[COMPATIBILITY.md](COMPATIBILITY.md#lambda) has every operation.
