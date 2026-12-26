# Permissions

By default nothing is locked. Any access key works, no signature is checked, and a call that IAM would refuse is logged
and let through. That suits a server that only your own machine can reach, and it is why doze-cloud listens on
`127.0.0.1`. Two settings change it.

| | Default | Stricter |
|---|---|---|
| `--iam`: what happens to a call its policies do not allow | `soft`: a warning in the log | `enforce`: refused, with AWS's error. (`off` does not look at policies at all) |
| `--auth`: whether a request must prove who it is | `trust`: any key | `verify`: the signature must be right |

## See what a policy would refuse

With the default you find missing permissions without being stopped by them. Every call that would be refused is a line
in the log and on the console's **Access** page:

```
WARN aws_iam::authz: iam soft mode: this request would be refused: User: arn:aws:sts::000000000000:assumed-role/hello/awslambda_mapping is not authorized to perform: sqs:ReceiveMessage on resource: arn:aws:sqs:us-east-1:000000000000:jobs because no identity-based policy allows the sqs:ReceiveMessage action
```

Here a function's role lacks the right to read its queue. On AWS that trigger would not work.

The keys `test` and `test` belong to nobody, so calls made with them count as the account's root, which may do
everything. To try a policy, make a user and call with that user's keys, or assume a role.

## Refuse them

```sh
doze-cloud aws --iam enforce
```

Users, roles, groups, permission boundaries, session policies and resource policies (buckets, queues, topics, keys,
functions, secrets) are evaluated together, as on AWS.

A few things are less exact:

- A policy that AWS manages, such as `AmazonS3ReadOnlyAccess`, is derived from its name. It may allow a little more or
  less than the real one.
- Conditions on DynamoDB's leading keys or attributes do not match, because the services do not supply those values.
- `AssumeRoleWithWebIdentity` and `AssumeRoleWithSAML` check the token but not the role's trust policy.
- KMS grants, and resource policies on Kinesis streams and ECR repositories, are stored and not applied.

## Check signatures

```sh
doze-cloud aws --auth verify --access-key shop --secret-key s3cret
```

Now a request needs a right signature from that key, or from one that IAM or STS here gave out. `doze-cloud aws env`
prints the key you chose. An unsigned request is refused, except for S3 objects a bucket policy makes public.

doze-cloud's own addresses under `/_doze/` cannot be signed. With `--auth verify` they want the secret key in a header:

```sh
curl -H 'X-Doze-Key: s3cret' http://localhost:4566/_doze/data
```

Two do not ask for it, because they show nothing of yours: the health address, and the public keys of the web identity
issuer (`/_doze/sts/issuer/…`).

## Before you open it to a network

`--listen 0.0.0.0:4566` lets every machine on your network in. A person who can make a Lambda function can run programs
on your computer, so without `--auth verify` that is anybody on the network. Use `--auth verify` with a secret of your
own, and `--iam enforce` if other people get keys. Traffic is plain HTTP, so on a network you do not trust, keep it on
`127.0.0.1` and use a tunnel.

A web page open in your browser cannot use the console, or read or remove your data and mail through `/_doze/`: requests
that come from another site are refused there.

More about writing policies against a local cloud: [Permissions](https://doze-dev.com/docs/aws/permissions/) on doze's
site.
