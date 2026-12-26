# The console

The console is a web page for looking into a running doze-cloud: which calls arrive, what is stored, and what would have
been refused. It starts with doze-cloud, on the port after the API's. By default that is `http://127.0.0.1:4567`.

| Page | |
|---|---|
| **Home** | what you have, and what happened lately |
| **Live** | each call as it is answered: who made it, what it named, the result, how long it took. The map draws the same calls as lines between your apps and your resources |
| **Resources** | every service's resources. Browse a bucket, read a queue without taking its messages, query a table, run a function, read a log |
| **Access** | users, roles and policies, and the calls that IAM would refuse |
| **Lab** | rules that make calls slow, make them fail, or drop them |
| **Settings** | how it was started, what is on disk, and buttons to empty it |

Live keeps the last 1,024 calls, in memory, without their bodies. A restart clears it. The console's own calls are
hidden until you ask for them.

The console has no login, so it answers on this machine only. `--console 127.0.0.1:5000` moves it; an address that
others could reach is refused. `--no-console` turns it off.

## The Lab

Your app's error handling runs rarely, because the services rarely fail here. In the Lab you make them. A rule says
which calls (a service, an operation, a resource, a region or a key), what happens to them, and for how long.

| A rule can | |
|---|---|
| slow a call | by 1 ms to 60 seconds, with some jitter if you like |
| fail it | throttled, unavailable, internal error, access denied, or a code of your choice. The answer has the form the service would use, so an SDK retries it as it would on AWS |
| drop it | the connection closes with no answer |

It can hit every call, every Nth, or a share of them at random. A call that is failed or dropped never reaches the
service, so nothing is written. When two rules fit one call, dropping wins over failing, and failing over slowing.

A rule ends by itself, after 24 hours at the latest, and a restart ends them all. Calls bent by a rule are marked in
Live, and the error's text ends with "made by doze-cloud Lab rule" and its number, so nobody mistakes it for a real
failure.

Some things the Lab leaves alone: calls one service makes to another, requests to a deployed API or a function URL, and
anything the console does.

The Lab can also make things happen now that would otherwise take time: run a schedule, let a message become visible
again, expire old items of a table, or start a function cold.

Rules are made only here. There is no flag or API for them, and `--lab=off` removes the Lab.

[The Lab](https://doze-dev.com/docs/aws/the-lab/) on doze's site walks through an example.
