# CloudFormation, CDK, SAM and Terraform

A template that makes your queues and tables on AWS makes them here too. CloudFormation runs inside doze-cloud, so
everything that talks to it works, and `doze-cloud aws apply` is a short way to use it by hand. Terraform calls each
service itself.

## Apply a template

`stack.yml`:

```yaml
Resources:
  Photos:
    Type: AWS::S3::Bucket
    Properties:
      BucketName: album
  Orders:
    Type: AWS::SQS::Queue
    Properties:
      QueueName: new-orders
  Users:
    Type: AWS::Cognito::UserPool
Outputs:
  OrdersUrl:
    Value: !Ref Orders
```

```console
$ doze-cloud aws apply stack.yml --stack shop

  Creating shop from stack.yml

    time    logical id            type                        status                 reason
    0.0s    shop                  AWS::CloudFormation::Stack  CREATE_IN_PROGRESS     User Initiated
    …
    0.0s    Users                 AWS::Cognito::UserPool      CREATE_COMPLETE        Not created: doze-cloud does not run Cognito. …
    0.0s    Photos                AWS::S3::Bucket             CREATE_COMPLETE
    0.0s    Orders                AWS::SQS::Queue             CREATE_COMPLETE
    0.0s    shop                  AWS::CloudFormation::Stack  CREATE_COMPLETE

  ✓ shop CREATE_COMPLETE in 0.2s

    outputs
    OrdersUrl  http://127.0.0.1:4566/000000000000/new-orders
```

Run it again after a change and it updates the stack. With no change it says so and does nothing. Without `--stack`, the
stack is named after the folder. `apply` never asks you to confirm IAM resources, as `aws cloudformation deploy` does.

`doze-cloud aws export --stack shop` prints the template a stack was made from. To apply one each time the server
starts, start it with `--template stack.yml`; that stack is named after the folder too.

## What a template cannot make

A resource of a service doze-cloud does not run, like the user pool above, is skipped: the stack goes on, the resource's
status reason says it was not created, and `Ref` gives a placeholder. So a template for your whole production can be
applied as it is, and the parts that exist here work. ECS, ECR and SES resources are skipped too, although those
services run here; make them with the CLI or Terraform.

To be told instead, refuse such templates with `--cfn-unsupported fail`. `--cfn-skip` and `--cfn-fail` choose for single
types.

A stack's role and its timeout are stored and not acted on. If doze-cloud is stopped in the middle of a stack operation,
the operation is marked failed at the next start.

## CDK

```sh
eval "$(doze-cloud aws env)"
npx cdk bootstrap aws://000000000000/us-east-1
npx cdk deploy
```

Bootstrapping is needed once per data folder. The stack's account must be `000000000000`, or whatever you gave
`--account`.

## SAM

```console
$ sam deploy -t template.yaml --stack-name products --resolve-s3 --capabilities CAPABILITY_IAM
…
Successfully created/updated stack - products in us-east-1
$ id=$(aws apigateway get-rest-apis --query 'items[?name==`products`].id' --output text)
$ curl http://localhost:4566/_aws/execute-api/$id/Prod/products/oat-milk
{"product": "oat-milk"}
```

That is how you call a deployed API here: `/_aws/execute-api/<api id>/<stage>/<path>`. The address SAM prints in its
outputs, ending in `amazonaws.com`, is AWS's.

## Terraform

The AWS provider reads the same variables as the SDKs, so an empty provider block is enough:

```hcl
provider "aws" {}
```

```console
$ eval "$(doze-cloud aws env)"
$ terraform apply
…
Apply complete! Resources: 2 added, 0 changed, 0 destroyed.
```

A second `terraform plan` finds nothing to change. A queue takes about 25 seconds: the provider itself waits that long,
on AWS as well.

Keep the `AWS_ENDPOINT_URL` out of your configuration, and the same files work for AWS. But look at your terminal before
you type `apply`: without the variable, Terraform talks to the real thing.
