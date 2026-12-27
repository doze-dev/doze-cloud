//! The Kinesis and DynamoDB stream pollers. They read records after the position they last saved, wait for the source to say records
//! arrived when they have caught up, and hand a batch to [`deliver`], which owns the semantics both share: a failed batch is
//! retried (with a growing pause) up to `MaximumRetryAttempts`, split in two when `BisectBatchOnFunctionError` is set, dropped
//! when its records are older than `MaximumRecordAgeInSeconds`, and sent to the failure destination when it gives up; a function
//! that reports item failures has the batch retried from the first failed record.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use aws_core::time::format_iso8601;
use serde_json::{Value, json};

use super::Run;

/// One record of a stream: where it is, its event, and when it arrived.
#[derive(Clone, Debug)]
pub(super) struct Rec {
    /// The sequence number as text, and as a number to compare.
    pub(super) pos: String,
    pub(super) seq: u128,
    /// The partition key (Kinesis) or the item's key (DynamoDB): records of one key stay in order across parallel lanes.
    pub(super) key: String,
    pub(super) doc: Value,
    /// What filters see: the event with the record's data decoded.
    pub(super) filter: Value,
    pub(super) arrived_ms: i64,
}

/// How a batch ended up.
pub(super) enum Delivered {
    Done,
    Stopped,
}

/// The pause before attempt `n + 1`: a second, doubling, up to a minute.
fn backoff(attempt: i64) -> Duration {
    Duration::from_secs(1_u64 << attempt.clamp(0, 5) as u32)
}

/// The batch description a failure destination receives.
/// What a failed batch is described by.
struct Failure<'a> {
    kind: &'a str,
    shard: &'a str,
    batch: &'a [Rec],
    condition: &'a str,
    attempts: i64,
}

fn failure_doc(run: &Run, f: &Failure<'_>, last: &super::Invoked) -> Value {
    let Failure {
        kind,
        shard,
        batch,
        condition,
        attempts,
    } = *f;
    let first = batch.first();
    let end = batch.last();
    json!({
        "requestContext": {"requestId": last.request_id, "functionArn": run.text("FunctionArn"), "condition": condition, "approximateInvokeCount": attempts},
        "responseContext": {"statusCode": 200, "executedVersion": last.executed, "functionError": "Unhandled"},
        "version": "1.0",
        "timestamp": format_iso8601(run.inner.clock.now_ms() / 1000),
        kind: {
            "shardId": shard,
            "startSequenceNumber": first.map(|r| r.pos.clone()),
            "endSequenceNumber": end.map(|r| r.pos.clone()),
            "approximateArrivalOfFirstRecord": first.map(|r| format_iso8601(r.arrived_ms / 1000)),
            "approximateArrivalOfLastRecord": end.map(|r| format_iso8601(r.arrived_ms / 1000)),
            "batchSize": batch.len(),
            "streamArn": run.source_arn(),
        },
    })
}

/// The first failed record's sequence number the function reported, if it reported any; `Err` for a report that is not valid.
fn first_failure(payload: &[u8], batch: &[Rec]) -> Result<Option<u128>, ()> {
    if payload.iter().all(u8::is_ascii_whitespace) {
        return Ok(None);
    }
    let v: Value = serde_json::from_slice(payload).map_err(|_| ())?;
    let list = match v.get("batchItemFailures") {
        None | Some(Value::Null) => return Ok(None),
        Some(Value::Array(a)) => a,
        Some(_) => return Err(()),
    };
    let mut lowest: Option<u128> = None;
    for item in list {
        let id = item
            .get("itemIdentifier")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .ok_or(())?;
        let rec = batch.iter().find(|r| r.pos == id).ok_or(())?;
        lowest = Some(lowest.map_or(rec.seq, |l| l.min(rec.seq)));
    }
    Ok(lowest)
}

/// Delivers `records` of one shard until each has succeeded, been skipped, or been given up on; saves the position after each part
/// when `save` (a parallel lane leaves that to [`super::parallel::deliver`]).
pub(super) async fn deliver_batches(
    run: &Run,
    kind: &str,
    shard: &str,
    records: Vec<Rec>,
    save: bool,
) -> Delivered {
    let retries = run.int("MaximumRetryAttempts", -1);
    let max_age = run.int("MaximumRecordAgeInSeconds", -1);
    let bisect = run
        .cfg
        .get("BisectBatchOnFunctionError")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let mut stack = vec![records];
    while let Some(mut batch) = stack.pop() {
        let Some(last_pos) = batch.last().map(|r| r.pos.clone()) else {
            continue;
        };
        if max_age >= 0 {
            let now = aws_core::expiry::by(run.inner.clock.now_ms());
            batch.retain(|r| (now - r.arrived_ms) / 1000 <= max_age);
        }
        batch.retain(|r| run.passes(&r.filter));
        let mut attempt = 0_i64;
        let mut split = false;
        while !batch.is_empty() {
            attempt += 1;
            let docs: Vec<Value> = batch.iter().map(|r| r.doc.clone()).collect();
            let done = run.invoke(&docs).await;
            if !done.failed {
                match (run.reports_failures(), first_failure(&done.payload, &batch)) {
                    (true, Ok(Some(from))) => {
                        // Retry from the first record the function could not handle.
                        batch.retain(|r| r.seq >= from);
                        run.note("PARTIAL").await;
                    }
                    (true, Err(())) => run.note("FAILED").await,
                    _ => {
                        run.note("OK").await;
                        break;
                    }
                }
            } else if done.ran {
                run.note("FAILED").await;
            }
            if bisect && batch.len() > 1 {
                let second = batch.split_off(batch.len() / 2);
                stack.push(second);
                stack.push(batch);
                split = true;
                break;
            }
            if retries >= 0 && attempt > retries {
                let failure = Failure {
                    kind,
                    shard,
                    batch: &batch,
                    condition: "RetryAttemptsExhausted",
                    attempts: attempt,
                };
                let doc = failure_doc(run, &failure, &done);
                run.on_failure(&doc).await;
                break;
            }
            if !run.pause(backoff(attempt)).await {
                return Delivered::Stopped;
            }
        }
        // The batch (or the half of it) is over: the position moves past it, so a restart does not read it again.
        if save && !split {
            run.save_position(shard, &last_pos).await;
        }
    }
    Delivered::Done
}

/// The poller of one DynamoDB stream mapping.
pub(super) async fn dynamodb(run: Run, ddb: Arc<aws_dynamodb::Dynamodb>) {
    let arn = run.source_arn().to_owned();
    let batch = usize::try_from(super::parallel::read_size(&run, run.int("BatchSize", 100)))
        .unwrap_or(100)
        .clamp(1, 10_000);
    let stream = "stream";
    let Some(saved) = run.position(stream).await else {
        return;
    };
    let mut after: u64 = match saved.and_then(|p| p.parse().ok()) {
        Some(p) => p,
        None => start_of(&run, &ddb, &arn).await,
    };
    let watch = ddb.watch_stream(&arn);
    loop {
        if run.stop.is_cancelled() {
            return;
        }
        // In place before the read, so a record appended between the read and the wait is not missed.
        let arrived = watch.notified();
        tokio::pin!(arrived);
        arrived.as_mut().enable();
        let read = ddb.stream_records(&run.region, &arn, after, batch).await;
        let records: Vec<Rec> = read
            .map(|b| {
                b.records
                    .iter()
                    .map(|r| {
                        let mut doc = r.to_event(&run.region);
                        crate::set(&mut doc, "eventSourceARN", json!(arn));
                        Rec {
                            pos: r.seq.to_string(),
                            seq: u128::from(r.seq),
                            key: doc
                                .pointer("/dynamodb/Keys")
                                .map(Value::to_string)
                                .unwrap_or_default(),
                            filter: doc.clone(),
                            doc,
                            arrived_ms: r.time_ms,
                        }
                    })
                    .collect()
            })
            .unwrap_or_default();
        if let Some(last) = records.last() {
            after = u64::try_from(last.seq).unwrap_or(after);
            if matches!(
                super::parallel::deliver(&run, "DDBStreamBatchInfo", stream, records).await,
                Delivered::Stopped
            ) {
                return;
            }
            continue;
        }
        tokio::select! {
            () = arrived => {}
            () = run.stop.cancelled() => return,
        }
    }
}

/// What a mapping needs settled before the call that made it returns: where a DynamoDB stream starts, and the iterators of a Kinesis
/// stream's shards that have no saved position. A record put right after the mapping is made must not be missed because the poller
/// task had not run yet.
pub(super) async fn prepare(mut run: Run) -> Run {
    let Some(sources) = run.inner.sources.get().cloned() else {
        return run;
    };
    match crate::mappings::Source::of(run.source_arn()) {
        Some(crate::mappings::Source::DynamoDb) => {
            if run.position("stream").await == Some(None) {
                start_of(&run, &sources.dynamodb, run.source_arn()).await;
            }
        }
        Some(crate::mappings::Source::Kinesis) => {
            if let Some(peers) = run.inner.peers.clone() {
                let arn = run.source_arn().to_owned();
                let listed = peers
                    .call(
                        "lambda",
                        &run.caller,
                        "kinesis",
                        "ListShards",
                        &json!({"StreamARN": arn}),
                    )
                    .await;
                let shards: Vec<String> = listed
                    .ok()
                    .and_then(|l| l.get("Shards").and_then(Value::as_array).cloned())
                    .unwrap_or_default()
                    .iter()
                    .filter_map(|s| s.get("ShardId").and_then(Value::as_str).map(str::to_owned))
                    .collect();
                let mut seed = HashMap::new();
                for shard in shards {
                    super::kinesis::shard_iterator(&run, &peers, &arn, &shard, &mut seed, false)
                        .await;
                }
                run.seed = seed;
            }
        }
        _ => {}
    }
    run
}

/// Where a mapping with no saved position starts: the beginning, or after the newest record there is now. Saved at once, so a restart
/// starts from the same place.
async fn start_of(run: &Run, ddb: &aws_dynamodb::Dynamodb, arn: &str) -> u64 {
    let latest = run.cfg.get("StartingPosition").and_then(Value::as_str) != Some("TRIM_HORIZON");
    let start = if latest {
        ddb.stream_records(&run.region, arn, 0, usize::MAX)
            .await
            .ok()
            .and_then(|b| b.records.last().map(|r| r.seq))
            .unwrap_or(0)
    } else {
        0
    };
    run.save_position("stream", &start.to_string()).await;
    start
}
