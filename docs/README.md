# doze-cloud's documentation

Using it:

| Page | |
|---|---|
| [Running it](aws/running.md) | the download, SDKs, tests and CI, containers, the settings people change |
| [The console](aws/console.md) | the web console, and the Lab, where you make calls slow or make them fail on purpose |
| [Lambda](aws/lambda.md) | zip and image functions, triggers, logs |
| [ECS and ECR](aws/containers.md) | running tasks and services, the image registry, the container engine they need |
| [Email](aws/ses.md) | reading what your app sent through SES, from the console and from tests |
| [CloudFormation, CDK, SAM and Terraform](aws/cloudformation.md) | making resources from a template |
| [Permissions](aws/permissions.md) | IAM policies, signatures, and what is open by default |
| [Data and durability](aws/data.md) | what is on disk, what a crash can lose, freeing the disk |
| [Compatibility](aws/COMPATIBILITY.md) | every operation of every service, and where it differs from AWS |

Changing it:

| Page | |
|---|---|
| [Architecture](architecture.md) | the parts, and a request's way through them to disk and back |
| [Decisions](decisions.md) | why some of it is built the way it is |
| [Development](development.md) | the crates, the tests, and how behaviour is held to real AWS |
| [Releasing](releasing.md) | how a version is built, signed and published |

Using it inside a doze project is covered on doze's own site: [AWS in a
project](https://doze-dev.com/docs/aws/in-a-project/).
