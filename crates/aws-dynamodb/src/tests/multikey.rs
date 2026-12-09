//! Global secondary indexes whose key has several partition or sort attributes (multi-attribute keys).

use serde_json::{Value, json};

use super::{World, message};

fn defs() -> Value {
    json!([
        {"AttributeName": "pk", "AttributeType": "S"},
        {"AttributeName": "tid", "AttributeType": "S"},
        {"AttributeName": "region", "AttributeType": "S"},
        {"AttributeName": "bracket", "AttributeType": "S"},
        {"AttributeName": "round", "AttributeType": "N"},
    ])
}

fn schema() -> Value {
    json!([
        {"AttributeName": "tid", "KeyType": "HASH"},
        {"AttributeName": "region", "KeyType": "HASH"},
        {"AttributeName": "bracket", "KeyType": "RANGE"},
        {"AttributeName": "round", "KeyType": "RANGE"},
    ])
}

fn matches_table(w: &mut World) {
    w.ok(
        "CreateTable",
        json!({"TableName": "matches", "BillingMode": "PAY_PER_REQUEST",
            "KeySchema": [{"AttributeName": "pk", "KeyType": "HASH"}],
            "AttributeDefinitions": defs(),
            "GlobalSecondaryIndexes": [{"IndexName": "by-round", "KeySchema": schema(), "Projection": {"ProjectionType": "KEYS_ONLY"}}]}),
    );
    let rows = [
        ("m1", "t1", "eu", "upper", "2"),
        ("m2", "t1", "eu", "upper", "10"),
        ("m3", "t1", "eu", "lower", "1"),
        ("m4", "t1", "us", "upper", "1"),
        ("m5", "t2", "eu", "upper", "1"),
    ];
    for (pk, tid, region, bracket, round) in rows {
        w.put(
            "matches",
            json!({"pk": {"S": pk}, "tid": {"S": tid}, "region": {"S": region}, "bracket": {"S": bracket}, "round": {"N": round}, "score": {"N": "3"}}),
        );
    }
    // Sparse: an item missing one key attribute is not in the index.
    w.put(
        "matches",
        json!({"pk": {"S": "m6"}, "tid": {"S": "t1"}, "region": {"S": "eu"}, "bracket": {"S": "upper"}}),
    );
}

fn query(w: &mut World, cond: &str, forward: bool) -> Result<Vec<String>, String> {
    let values = json!({":t": {"S": "t1"}, ":r": {"S": "eu"}, ":b": {"S": "upper"}, ":n": {"N": "2"}, ":m": {"N": "10"}, ":p": {"S": "up"}});
    let mut used = serde_json::Map::new();
    for (k, v) in values.as_object().unwrap() {
        if cond.contains(k.as_str()) {
            used.insert(k.clone(), v.clone());
        }
    }
    w.call(
        "Query",
        json!({"TableName": "matches", "IndexName": "by-round", "KeyConditionExpression": cond,
            "ExpressionAttributeNames": {"#r": "region"}, "ExpressionAttributeValues": used, "ScanIndexForward": forward}),
    )
    .map(|out| {
        out["Items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|i| i["pk"]["S"].as_str().unwrap().to_owned())
            .collect()
    })
    .map_err(|e| e.message)
}

#[test]
fn a_multi_attribute_index_is_described_in_order_and_its_definitions_listed() {
    let mut w = World::new();
    matches_table(&mut w);
    let d = w.ok("DescribeTable", json!({"TableName": "matches"}));
    let g = &d["Table"]["GlobalSecondaryIndexes"][0];
    assert_eq!(g["KeySchema"], schema());
    assert_eq!(g["ItemCount"], 5);
    let names: Vec<&str> = d["Table"]["AttributeDefinitions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| a["AttributeName"].as_str().unwrap())
        .collect();
    assert_eq!(names.len(), 5);
    w.restart();
    let again = w.ok("DescribeTable", json!({"TableName": "matches"}));
    assert_eq!(
        again["Table"]["GlobalSecondaryIndexes"][0]["KeySchema"],
        schema()
    );
}

#[test]
fn queries_name_every_partition_attribute_and_sort_attributes_left_to_right() {
    let mut w = World::new();
    matches_table(&mut w);
    // Sorted by bracket, then by round as a number.
    assert_eq!(
        query(&mut w, "tid = :t AND #r = :r", true).unwrap(),
        ["m3", "m1", "m2"]
    );
    assert_eq!(
        query(&mut w, "tid = :t AND #r = :r", false).unwrap(),
        ["m2", "m1", "m3"]
    );
    assert_eq!(
        query(&mut w, "tid = :t AND #r = :r AND bracket = :b", true).unwrap(),
        ["m1", "m2"]
    );
    assert_eq!(
        query(
            &mut w,
            "tid = :t AND #r = :r AND bracket = :b AND round > :n",
            true
        )
        .unwrap(),
        ["m2"]
    );
    assert_eq!(
        query(
            &mut w,
            "#r = :r AND tid = :t AND bracket = :b AND round BETWEEN :n AND :m",
            false
        )
        .unwrap(),
        ["m2", "m1"]
    );
    assert_eq!(
        query(
            &mut w,
            "tid = :t AND #r = :r AND begins_with(bracket, :p)",
            true
        )
        .unwrap(),
        ["m1", "m2"]
    );
    assert_eq!(
        query(&mut w, "tid = :t", true).unwrap_err(),
        "Query condition missed key schema element: region"
    );
    for refused in [
        "tid = :t AND #r = :r AND round = :n",
        "tid = :t AND #r = :r AND bracket > :b AND round = :n",
        "tid = :t AND #r > :r",
    ] {
        assert_eq!(
            query(&mut w, refused, true).unwrap_err(),
            "Query key condition not supported"
        );
    }
}

#[test]
fn pages_continue_from_a_key_holding_every_index_attribute() {
    let mut w = World::new();
    matches_table(&mut w);
    let first = w.ok(
        "Query",
        json!({"TableName": "matches", "IndexName": "by-round", "Limit": 2, "KeyConditionExpression": "tid = :t AND #r = :r",
            "ExpressionAttributeNames": {"#r": "region"}, "ExpressionAttributeValues": {":t": {"S": "t1"}, ":r": {"S": "eu"}}}),
    );
    let last = first["LastEvaluatedKey"].clone();
    assert_eq!(last.as_object().unwrap().len(), 5);
    let next = w.ok(
        "Query",
        json!({"TableName": "matches", "IndexName": "by-round", "ExclusiveStartKey": last, "KeyConditionExpression": "tid = :t AND #r = :r",
            "ExpressionAttributeNames": {"#r": "region"}, "ExpressionAttributeValues": {":t": {"S": "t1"}, ":r": {"S": "eu"}}}),
    );
    assert_eq!(next["Items"][0]["pk"]["S"], "m2");
    let scan = w.ok(
        "Scan",
        json!({"TableName": "matches", "IndexName": "by-round"}),
    );
    assert_eq!(scan["Count"], 5);
}

#[test]
fn writes_keep_the_index_and_wrong_types_are_refused() {
    let mut w = World::new();
    matches_table(&mut w);
    w.ok(
        "UpdateItem",
        json!({"TableName": "matches", "Key": {"pk": {"S": "m3"}}, "UpdateExpression": "SET bracket = :b",
            "ExpressionAttributeValues": {":b": {"S": "upper"}}}),
    );
    assert_eq!(
        query(&mut w, "tid = :t AND #r = :r", true).unwrap(),
        ["m3", "m1", "m2"]
    );
    w.ok(
        "DeleteItem",
        json!({"TableName": "matches", "Key": {"pk": {"S": "m1"}}}),
    );
    assert_eq!(
        query(&mut w, "tid = :t AND #r = :r", true).unwrap(),
        ["m3", "m2"]
    );
    let e = w.err(
        "PutItem",
        json!({"TableName": "matches", "Item": {"pk": {"S": "x"}, "tid": {"S": "t1"}, "region": {"S": "eu"}, "bracket": {"S": "a"}, "round": {"S": "1"}}}),
    );
    assert!(
        message(&e).contains("Type mismatch for Index Key round"),
        "{}",
        e.message
    );
}

#[test]
fn an_index_added_by_update_table_is_backfilled() {
    let mut w = World::new();
    w.table("tab", false);
    w.put(
        "tab",
        json!({"pk": {"S": "a"}, "tid": {"S": "x"}, "region": {"S": "eu"}}),
    );
    w.ok(
        "UpdateTable",
        json!({"TableName": "tab", "AttributeDefinitions": [{"AttributeName": "tid", "AttributeType": "S"}, {"AttributeName": "region", "AttributeType": "S"}],
            "GlobalSecondaryIndexUpdates": [{"Create": {"IndexName": "two", "Projection": {"ProjectionType": "ALL"},
                "KeySchema": [{"AttributeName": "tid", "KeyType": "HASH"}, {"AttributeName": "region", "KeyType": "HASH"}]}}]}),
    );
    let out = w.ok(
        "Query",
        json!({"TableName": "tab", "IndexName": "two", "KeyConditionExpression": "tid = :t AND #r = :r",
            "ExpressionAttributeNames": {"#r": "region"}, "ExpressionAttributeValues": {":t": {"S": "x"}, ":r": {"S": "eu"}}}),
    );
    assert_eq!(out["Count"], 1);
}

#[test]
fn bad_key_schemas_are_refused() {
    let mut w = World::new();
    let create = |schema: Value| {
        json!({"TableName": "bad", "BillingMode": "PAY_PER_REQUEST",
            "KeySchema": [{"AttributeName": "pk", "KeyType": "HASH"}], "AttributeDefinitions": defs(),
            "GlobalSecondaryIndexes": [{"IndexName": "idx", "KeySchema": schema, "Projection": {"ProjectionType": "ALL"}}]})
    };
    let five: Vec<Value> = ["tid", "region", "bracket", "round", "pk"]
        .iter()
        .map(|n| json!({"AttributeName": n, "KeyType": "HASH"}))
        .collect();
    let e = w.err("CreateTable", create(Value::Array(five)));
    assert!(message(&e).contains("at most 4"), "{}", e.message);
    let e = w.err(
        "CreateTable",
        create(json!([{"AttributeName": "tid", "KeyType": "HASH"}, {"AttributeName": "bracket", "KeyType": "RANGE"}, {"AttributeName": "region", "KeyType": "HASH"}])),
    );
    assert!(message(&e).contains("before the RANGE"), "{}", e.message);
    let e = w.err(
        "CreateTable",
        create(json!([{"AttributeName": "tid", "KeyType": "HASH"}, {"AttributeName": "tid", "KeyType": "HASH"}])),
    );
    assert!(
        message(&e).contains("Duplicate key attribute name"),
        "{}",
        e.message
    );
    // A local index keeps its two-element schema.
    let e = w.err(
        "CreateTable",
        json!({"TableName": "bad", "BillingMode": "PAY_PER_REQUEST",
            "KeySchema": [{"AttributeName": "pk", "KeyType": "HASH"}, {"AttributeName": "round", "KeyType": "RANGE"}], "AttributeDefinitions": defs(),
            "LocalSecondaryIndexes": [{"IndexName": "idx", "KeySchema": schema(), "Projection": {"ProjectionType": "ALL"}}]}),
    );
    assert!(message(&e).contains("at most 2 elements"), "{}", e.message);
}
