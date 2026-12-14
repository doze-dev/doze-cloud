//! State survives a stop and a start; a call writes only what it changes.

use serde_json::json;

use super::World;

#[test]
fn tables_items_indexes_streams_and_settings_survive_a_restart() {
    let mut w = World::new();
    w.ok(
        "CreateTable",
        json!({"TableName": "docs", "BillingMode": "PAY_PER_REQUEST", "Tags": [{"Key": "team", "Value": "a"}],
            "KeySchema": [{"AttributeName": "pk", "KeyType": "HASH"}],
            "AttributeDefinitions": [{"AttributeName": "pk", "AttributeType": "S"}, {"AttributeName": "owner", "AttributeType": "S"}],
            "GlobalSecondaryIndexes": [{"IndexName": "by-owner", "KeySchema": [{"AttributeName": "owner", "KeyType": "HASH"}], "Projection": {"ProjectionType": "ALL"}}],
            "StreamSpecification": {"StreamEnabled": true, "StreamViewType": "NEW_IMAGE"}}),
    );
    w.ok("UpdateContinuousBackups", json!({"TableName": "docs", "PointInTimeRecoverySpecification": {"PointInTimeRecoveryEnabled": true, "RecoveryPeriodInDays": 10}}));
    w.put("docs", json!({"pk": {"S": "a"}, "owner": {"S": "ada"}}));
    let before = w.ok("DescribeTable", json!({"TableName": "docs"}));
    w.restart();
    let after = w.ok("DescribeTable", json!({"TableName": "docs"}));
    assert_eq!(before["Table"]["TableId"], after["Table"]["TableId"]);
    assert_eq!(
        before["Table"]["LatestStreamArn"],
        after["Table"]["LatestStreamArn"]
    );
    assert_eq!(
        w.ok(
            "GetItem",
            json!({"TableName": "docs", "Key": {"pk": {"S": "a"}}})
        )["Item"]["owner"],
        json!({"S": "ada"})
    );
    let by = w.ok("Query", json!({"TableName": "docs", "IndexName": "by-owner", "KeyConditionExpression": "#o = :o", "ExpressionAttributeNames": {"#o": "owner"}, "ExpressionAttributeValues": {":o": {"S": "ada"}}}));
    assert_eq!(by["Count"], 1);
    let arn = after["Table"]["LatestStreamArn"].as_str().unwrap();
    assert_eq!(
        w.core
            .as_ref()
            .unwrap()
            .read_stream(arn, 0, 10)
            .unwrap()
            .records
            .len(),
        1
    );
    let tags = w.ok(
        "ListTagsOfResource",
        json!({"ResourceArn": "arn:aws:dynamodb:us-east-1:000000000000:table/docs"}),
    );
    assert_eq!(tags["Tags"], json!([{"Key": "team", "Value": "a"}]));
    let pitr = w.ok("DescribeContinuousBackups", json!({"TableName": "docs"}));
    assert_eq!(
        pitr["ContinuousBackupsDescription"]["PointInTimeRecoveryDescription"]["RecoveryPeriodInDays"],
        10
    );
    // The sequence goes on from where it was.
    w.put("docs", json!({"pk": {"S": "b"}}));
    let all = w
        .core
        .as_ref()
        .unwrap()
        .read_stream(arn, 0, 10)
        .unwrap()
        .records;
    assert_eq!(all.iter().map(|r| r.seq).collect::<Vec<_>>(), [1, 2]);
}

#[test]
fn every_call_leaves_what_the_next_one_reads() {
    let mut w = World::new();
    w.table("tab", true);
    let calls = [
        (
            "PutItem",
            json!({"TableName": "tab", "Item": {"pk": {"S": "a"}, "sk": {"N": "1"}}}),
        ),
        (
            "UpdateItem",
            json!({"TableName": "tab", "Key": {"pk": {"S": "a"}, "sk": {"N": "1"}}, "UpdateExpression": "SET x = :v", "ExpressionAttributeValues": {":v": {"S": "y"}}}),
        ),
        (
            "DeleteItem",
            json!({"TableName": "tab", "Key": {"pk": {"S": "a"}, "sk": {"N": "1"}}}),
        ),
        (
            "PutItem",
            json!({"TableName": "tab", "Item": {"pk": {"S": "b"}, "sk": {"N": "2"}}}),
        ),
    ];
    for (op, req) in calls {
        w.ok(op, req);
        let before = w.ok("Scan", json!({"TableName": "tab"}));
        w.restart();
        assert_eq!(
            w.ok("Scan", json!({"TableName": "tab"})),
            before,
            "after {op}"
        );
    }
}

#[test]
fn a_deleted_table_takes_its_items_with_it() {
    let mut w = World::new();
    w.table("tab", false);
    w.put("tab", json!({"pk": {"S": "a"}}));
    w.ok("DeleteTable", json!({"TableName": "tab"}));
    w.restart();
    w.table("tab", false);
    assert_eq!(w.ok("Scan", json!({"TableName": "tab"}))["Count"], 0);
}

/// A call does not wait for the one before it to be on disk: the next call reads the queued write, and the write's own answer waits
/// for its commit; after the commit and a restart the item is there.
#[test]
fn a_read_sees_a_put_still_queued_and_the_put_answers_once_it_is_on_disk() {
    let mut w = World::new();
    w.table("tab", false);
    let (release, held) = w.core.as_ref().unwrap().disk.hold();
    let item = json!({"TableName": "tab", "Item": {"pk": {"S": "a"}, "v": {"S": "one"}}});
    let (put, acks) = w.call_queued("PutItem", &item);
    put.unwrap();
    assert!(
        !acks.is_empty(),
        "the put's answer has a commit to wait for"
    );
    assert!(
        w.core.as_ref().unwrap().disk.queued(),
        "and it is still queued"
    );
    let key = json!({"TableName": "tab", "Key": {"pk": {"S": "a"}}});
    let (got, none) = w.call_queued("GetItem", &key);
    assert_eq!(got.unwrap()["Item"]["v"], json!({"S": "one"}));
    assert!(none.is_empty(), "a read writes nothing");
    let (scanned, _) = w.call_queued("Scan", &json!({"TableName": "tab"}));
    assert_eq!(scanned.unwrap()["Count"], 1);
    let (deleted, more) = w.call_queued("DeleteItem", &key);
    deleted.unwrap();
    let (gone, _) = w.call_queued("GetItem", &key);
    assert!(
        gone.unwrap().get("Item").is_none(),
        "the queued delete is read too"
    );
    let (back, last) = w.call_queued("PutItem", &item);
    back.unwrap();
    release.send(()).unwrap();
    held.wait().unwrap();
    for ack in acks.into_iter().chain(more).chain(last) {
        w.rt.block_on(ack).unwrap();
    }
    assert!(!w.core.as_ref().unwrap().disk.queued());
    w.restart();
    assert_eq!(w.ok("GetItem", key)["Item"]["v"], json!({"S": "one"}));
}

/// Before: a queued put that failed on the writer was dropped alone, and the conditional update and transaction judged against it
/// (`attribute_exists`) still committed. After: the database fails: every write queued from the failed one on answers an error,
/// nothing of them is on disk or read, and the next write is refused until the region is opened again.
#[test]
fn a_queued_write_that_fails_takes_the_writes_judged_against_it_with_it() {
    let mut w = World::new();
    w.table("tab", false);
    let (release, held) = w.core.as_ref().unwrap().disk.hold();
    w.core.as_ref().unwrap().disk.fail_next_write();
    let x = json!({"pk": {"S": "x"}});
    let (put, put_acks) = w.call_queued(
        "PutItem",
        &json!({"TableName": "tab", "Item": {"pk": {"S": "x"}, "v": {"S": "one"}}}),
    );
    put.unwrap();
    let (update, update_acks) = w.call_queued(
        "UpdateItem",
        &json!({"TableName": "tab", "Key": x, "UpdateExpression": "SET w = :w", "ConditionExpression": "attribute_exists(pk)",
            "ExpressionAttributeValues": {":w": {"S": "two"}}}),
    );
    update.expect("judged against the queued put");
    let (txn, txn_acks) = w.call_queued(
        "TransactWriteItems",
        &json!({"TransactItems": [
            {"ConditionCheck": {"TableName": "tab", "Key": x, "ConditionExpression": "attribute_exists(pk)"}},
            {"Put": {"TableName": "tab", "Item": {"pk": {"S": "y"}}}}]}),
    );
    txn.expect("judged against the queued put");
    release.send(()).unwrap();
    held.wait().unwrap();
    for (what, acks) in [
        ("the put", put_acks),
        ("the update", update_acks),
        ("the transaction", txn_acks),
    ] {
        assert!(!acks.is_empty(), "{what} has a commit to wait for");
        assert!(
            w.rt.block_on(crate::core::durable(acks)).is_err(),
            "{what}'s caller hears an error"
        );
    }
    let get = |w: &mut World, pk: &str| {
        w.ok(
            "GetItem",
            json!({"TableName": "tab", "Key": {"pk": {"S": pk}}}),
        )
        .get("Item")
        .cloned()
    };
    assert_eq!(get(&mut w, "x"), None, "the overlay is gone");
    assert_eq!(get(&mut w, "y"), None);
    w.err(
        "PutItem",
        json!({"TableName": "tab", "Item": {"pk": {"S": "z"}}}),
    );
    w.restart();
    for pk in ["x", "y", "z"] {
        assert_eq!(get(&mut w, pk), None, "{pk} is not on disk");
    }
    w.put("tab", json!({"pk": {"S": "z"}}));
    assert!(get(&mut w, "z").is_some(), "opened again, it takes writes");
}

/// Before: a refused call dropped only its queued item writes; a table record it had already changed in memory was saved by the
/// next call that succeeded. Every handler checks before it changes anything today, so this is guarded, not live: a refusal
/// forgets what its records noted, as S3's does, and the actor reopens from disk (which this harness, holding the core itself,
/// does not do: the next call here does not change the record again).
#[test]
fn a_refused_call_leaves_nothing_for_the_next_call_to_save() {
    let mut w = World::new();
    w.table("tab", false);
    // The table becomes ACTIVE at the next call; after that, nothing changes its record but a call about it.
    w.ok("ListTables", json!({}));
    let key = w
        .core
        .as_ref()
        .unwrap()
        .tables
        .iter()
        .map(|(k, _)| k.to_owned())
        .next()
        .unwrap();
    let core = w.core.as_mut().unwrap();
    core.tables.get_mut(&key).unwrap().created_ms = 12_345;
    let refused =
        w.rt.block_on(core.finish(Err(aws_wire::ApiError::internal("refused half-way"))));
    assert!(refused.reply.is_err());
    w.table("other", false);
    w.restart();
    let core = w.core.as_ref().unwrap();
    assert_ne!(core.tables.get(&key).unwrap().created_ms, 12_345);
}
