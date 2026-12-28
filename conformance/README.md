# Comparing with real AWS

The scenarios in `tests/` are written once, for boto3. Run against a real AWS account, they record what it answered, and
the recordings are committed in `snapshots/`. Run against doze-cloud, they compare. So "it behaves like AWS" can be
checked by anybody, without an account.

Python is here because boto3 is what is being tested. The scenarios bring out what an SDK does by itself, too: checksums
on every upload, retries, its own ideas about addresses.

## Compare

You need [uv](https://docs.astral.sh/uv/), which fetches the rest.

```sh
cargo build -p doze-cloud
cargo xtask conformance --cmd "$PWD/target/debug/doze-cloud aws --listen {addr} --data-dir {data} --account 111122223333" sqs dynamodb
```

The account is the one the harness expects to be answered as. Each module gets a fresh server. Without names, every module that has a recording runs. The table counts, per module,
the answers that are exactly AWS's, those that differ in wording only, those that differ in behaviour, and those nobody
has recorded. Unverified is not passed: nothing was compared. A module that has a
recording and compared nothing fails the run.

`--save` writes the scores to `results.tsv`, from which `docs/aws/COMPATIBILITY.md` is made.

To work on one scenario, call pytest. It builds doze-cloud and starts it on a free port with an empty folder:

```sh
cd conformance
uv run --frozen pytest tests/test_sqs.py -k fifo
```

`CONFORMANCE_ENDPOINT=http://127.0.0.1:4666` uses one you started yourself. `bun tools/conformance/snap.ts sqs test_batch_refusals` prints what AWS answered in a
scenario, and `CONFORMANCE_CLOUDWATCH_PROTOCOL=cbor` makes boto3 speak CloudWatch's other protocol.

## Differences on purpose

A difference is a bug until somebody decides otherwise. `deviations.py` holds those decisions, each with its reason. A
listed difference does not fail the run and is still counted. One that no longer differs fails it, so the list cannot go
stale. What belongs there is what cannot exist on a laptop, such as the address of AWS's image registry, or a default
chosen for local work.

Some errors carry a hint of doze-cloud's own after AWS's words. The harness cuts it off before comparing.

## Write a scenario

```python
def test_standard_queue_lifecycle(client, names, cleanup, snapshot, eventually):
    sqs = client("sqs")
    url = snapshot.match("create", sqs.create_queue(QueueName=names("queue")))["QueueUrl"]
    cleanup(sqs.delete_queue, QueueUrl=url)
    snapshot.error("no-such-queue", lambda: sqs.get_queue_url(QueueName=names("absent")))
```

| | |
|---|---|
| `client("sqs")` | a boto3 client for whichever side is being asked |
| `names("queue")` | a name unique to this run; a snapshot shows it as `<name:queue>` |
| `cleanup(fn, **kw)` | undoes something when the test ends, last in first out |
| `snapshot.match(label, response)` | compares a response with the recording |
| `snapshot.error(label, fn)` | `fn` must be refused; compares code, message and status |
| `snapshot.outcome(label, fn)` | compares whichever happened |
| `eventually(fn)` | tries until `fn` stops raising `AssertionError` |

The account, the address, names, ids and times are evened out without being asked. For the rest, `match` takes three
exceptions, and each wants a comment saying why it is true of AWS: `opaque=("ReceiptHandle",)` must be there but its
value is the service's own; `drop=("ItemCount",)` changes when it likes; `unordered=("Items",)` has no promised order.

Three rules keep a scenario true on both sides:

1. It must be right for AWS. Poll with `eventually` where AWS takes a moment, although doze-cloud does not.
2. To test a refusal, send something only the service can refuse. boto3 checks required members and lengths itself and
   never sends those.
3. One question per scenario. The first difference ends it and hides the rest.

`selftest/` tests the harness and needs no server. Recording is in [RECORDING.md](RECORDING.md).

`jsonata-corpus.json` is a recording of another kind: 185 JSONata expressions and what Step Functions made of each,
written by `tools/aws-rec/asl-corpus.ts`.
