# Architecture

doze-cloud is one process that behaves like 21 AWS services. This page follows a request through it, then says where
state lives, how functions and tasks run, and what the console and doze see.

```mermaid
flowchart LR
  sdk[SDK, CLI, Terraform] <-->|HTTP| gateway[aws-gateway<br>route, sign, decode]
  browser[Browser] <-->|HTTP| console[aws-console]
  gateway --> service[a service<br>one actor per region]
  console --> bus
  service <--> bus[aws-peers<br>calls between services]
  service --> store[(redb file<br>per service and region)]
  service --> run[Lambda processes<br>containers]
  gateway -.may I?.-> iam[aws-iam]
  bus -.may I?.-> iam
```

The program is `crates/doze-cloud`. It reads the settings, starts the parts and stops them. Each service is a crate of
its own (`aws-sqs`, `aws-s3`, …) that knows nothing about HTTP.

## A request's way in

An app sends a message to a queue.

1. **The gateway** (`aws-gateway`) finds the service. All of them share one port, so it reads the name from the
   signature, which says `sqs`, and from the operation's header or path. If AWS has the service and doze-cloud does not
   run it, the answer says that, in the form the SDK expects.
2. **Who is it?** With `--auth verify` the signature is checked. Otherwise the key is only read, to know the caller.
3. **What is asked?** The body is decoded against AWS's own description of the API: required members, lengths, patterns.
   A wrong request gets AWS's validation error here, and the service never sees it. An operation nobody has built ends
   here too: it is either stored, with the header `X-Doze-Held`, or refused with a 501. [Decisions](decisions.md) says
   which and why.
4. **The Lab** may slow, fail or drop the call, if a rule says so.
5. **May they?** IAM, itself one of the services, weighs the caller's policies and the queue's. In the default mode a no
   is only logged.
6. **The service** gets the decoded call. Its state for a region belongs to one actor: a task that takes calls one at a
   time, so nothing in it needs a lock. SQS picks an id, puts the message in the queue, and hands the change to its
   store.
7. **The answer** waits until the change is on disk. The store groups the changes of callers that wait together into one
   flush. Then the gateway writes the answer in the protocol the request came in, which is one of five.

S3 bodies take a side road, because they can be gigabytes: they stream to and from files, and only the object's record
goes through the actor.

## State

The logic of most services is a state machine without I/O: it is told what was asked and what time it is, and returns
what changed. The tests can therefore move the clock. Around it sits the actor, opened by the first call to a service in
a region and closed after five quiet minutes (`--idle-secs`). A service nobody uses costs no memory beyond its code.

Each service keeps its records in [redb](https://github.com/cberner/redb) files under the data folder, apart by region.
Large things are plain files beside them: S3 objects, function code, image layers.

What must follow a change, such as starting a task's containers or waking a poller, happens after the change is on disk,
even if the caller has gone. If saving fails, none of it happens, the caller hears that it was not saved, and the actor
closes. The next call opens it from what the disk really holds. One crate, `aws-actor`, does this for all services, and
its opening comment has the table of cases.

[Data and durability](aws/data.md) says what that means for a user.

## Services that need each other

SNS delivers to SQS, S3 notifies Lambda, CloudFormation calls nearly everybody. They do it over a bus inside the process
(`aws-peers`). A call names the operation and carries JSON, and it is checked and authorised like one from outside, but
there is no socket and no signature.

A service that calls Lambda must say on whose behalf (the queue, the rule), because the function's policy may ask. And a
service must never call one that is waiting for it.

Nothing polls on a timer. A poller waits for its queue or stream to say it has something, and a schedule sleeps until it
is due.

## Functions and tasks

A zip function is a process on this machine. `aws-lambda` serves AWS's Runtime API on a local port, one per function,
and starts the interpreter with a small client that ships inside doze-cloud. `provided` runtimes bring their own.
Processes are kept warm and reused. Management calls go through the actor; running a function does not, since it can
take minutes.

An image function runs in a container and speaks the same Runtime API. ECS tasks are containers too. Both go through
`aws-containers`, which talks to any engine with Docker's API and looks for one only when it is needed. Every container
it makes carries a label with the data folder's identity, and only those are ever removed.

Outgoing web calls (webhooks, API destinations, HTTP integrations, key fetches) all go through `aws-webhook`.

## The console

The console is a React app, built ahead and embedded in the program, with a JSON API behind it (`aws-console`). It has a
port of its own for safety: the main port serves whatever people put in S3 buckets, and a page from there must not be
able to act as the console.

It changes and reads resources over the same bus. For Live, the gateway and the bus drop a short note about each call
into a ring in memory. With no call, nothing wakes up.

## Memory and threads

The server runs on one thread, plus at most eight for work that blocks: opening files, hashing, RSA keys. The tables
that describe the APIs are packed data in the program and are read in place. Patterns, routes and certificates are
prepared when first needed.

`cargo xtask weight` measures size, packages and idle memory, and CI fails above the limits.

## Inside doze

When doze runs doze-cloud, the same binary is started as a module, under the name `aws-plugin` or as
`doze-cloud aws module`. That part (`crates/doze-cloud/src/module`) checks the `aws` block of a `doze.hcl` and tells
doze which command to run. Once the server is up, it turns the block's queues, buckets and functions into one
CloudFormation stack, named `doze`, and updates it. A block you delete leaves its resource and data in place.

The Cargo feature `module` leaves all of it out, which is how the download is built.
