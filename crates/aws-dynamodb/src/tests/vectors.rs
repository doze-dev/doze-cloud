//! Vector indexes and SearchVectors: an exact search, scored as the model says.

use serde_json::{Value, json};

use super::{World, message};

fn vec_of(xs: &[f32]) -> Value {
    Value::Array(xs.iter().map(|x| json!({"N": x.to_string()})).collect())
}

fn index(name: &str, metric: &str) -> Value {
    json!({"IndexName": name, "VectorAttribute": {"AttributeName": "emb"}, "Dimensions": 2, "DistanceFunction": metric,
        "Projection": {"ProjectionType": "KEYS_ONLY"},
        "SearchSchema": [{"AttributeName": "cat", "SearchSchemaElementType": "HASH"}, {"AttributeName": "price", "SearchSchemaElementType": "INLINE_FILTER"}]})
}

fn products(w: &mut World) {
    w.ok(
        "CreateTable",
        json!({"TableName": "products", "BillingMode": "PAY_PER_REQUEST",
            "KeySchema": [{"AttributeName": "pk", "KeyType": "HASH"}],
            "AttributeDefinitions": [{"AttributeName": "pk", "AttributeType": "S"}, {"AttributeName": "cat", "AttributeType": "S"}],
            "VectorIndexes": [index("by-cos", "COSINE")]}),
    );
    let rows: [(&str, &str, [f32; 2], &str); 5] = [
        ("a", "toys", [1.0, 0.0], "5"),
        ("b", "toys", [0.0, 1.0], "7"),
        ("c", "toys", [1.0, 1.0], "9"),
        ("d", "books", [1.0, 0.0], "3"),
        ("e", "toys", [-1.0, 0.0], "1"),
    ];
    for (pk, cat, v, price) in rows {
        w.put(
            "products",
            json!({"pk": {"S": pk}, "cat": {"S": cat}, "emb": {"L": vec_of(&v)}, "price": {"N": price}, "title": {"S": pk}}),
        );
    }
    // Not in the index: no vector, and a vector of the wrong length.
    w.put("products", json!({"pk": {"S": "f"}, "cat": {"S": "toys"}}));
    w.put(
        "products",
        json!({"pk": {"S": "g"}, "cat": {"S": "toys"}, "emb": {"L": vec_of(&[1.0, 0.0, 0.0])}}),
    );
}

fn search(w: &mut World, index: &str, v: &[f32], k: u32, cond: &str) -> Result<Value, String> {
    let mut req =
        json!({"TableName": "products", "IndexName": index, "SearchVector": vec_of(v), "TopK": k});
    if !cond.is_empty() {
        let mut values = serde_json::Map::new();
        for (name, val) in [(":c", json!({"S": "toys"})), (":p", json!({"N": "6"}))] {
            if cond.contains(name) {
                values.insert(name.into(), val);
            }
        }
        req["SearchConditionExpression"] = json!(cond);
        req["ExpressionAttributeValues"] = Value::Object(values);
    }
    w.call("SearchVectors", req).map_err(|e| e.message)
}

fn keys(out: &Value) -> Vec<String> {
    out["SearchResults"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["Item"]["pk"]["S"].as_str().unwrap().to_owned())
        .collect()
}

#[test]
fn cosine_search_ranks_the_nearest_first_within_the_partition() {
    let mut w = World::new();
    products(&mut w);
    let out = search(&mut w, "by-cos", &[1.0, 0.0], 3, "cat = :c").unwrap();
    assert_eq!(keys(&out), ["a", "c", "b"]);
    let scores: Vec<f64> = out["SearchResults"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["Score"].as_f64().unwrap())
        .collect();
    assert!(scores[0].abs() < 1e-9);
    assert!((scores[1] - (1.0 - 1.0 / 2f64.sqrt())).abs() < 1e-6);
    assert!((scores[2] - 1.0).abs() < 1e-9);
    // KEYS_ONLY keeps the table key, the search schema and the vector.
    let item = out["SearchResults"][0]["Item"].as_object().unwrap();
    let mut held: Vec<&str> = item.keys().map(String::as_str).collect();
    held.sort_unstable();
    assert_eq!(held, ["cat", "emb", "pk", "price"]);
    let opposite = search(&mut w, "by-cos", &[1.0, 0.0], 10, "cat = :c").unwrap();
    assert_eq!(keys(&opposite).last().unwrap(), "e");
    assert_eq!(keys(&opposite).len(), 4);
    let filtered = search(&mut w, "by-cos", &[1.0, 0.0], 10, "cat = :c AND price > :p").unwrap();
    assert_eq!(keys(&filtered), ["c", "b"]);
}

#[test]
fn euclidean_and_dot_product_indexes_made_by_update_table() {
    let mut w = World::new();
    products(&mut w);
    for (name, metric) in [("by-l2", "EUCLIDEAN"), ("by-dot", "DOT_PRODUCT")] {
        let out = w.ok(
            "UpdateTable",
            json!({"TableName": "products", "VectorIndexUpdates": [{"Create": index(name, metric)}]}),
        );
        let made = out["TableDescription"]["VectorIndexes"]
            .as_array()
            .unwrap()
            .iter()
            .find(|v| v["IndexName"] == name)
            .unwrap()
            .clone();
        assert_eq!(made["IndexStatus"], "CREATING");
        assert_eq!(made["Backfilling"], true);
    }
    let l2 = search(&mut w, "by-l2", &[2.0, 0.0], 2, "cat = :c").unwrap();
    assert_eq!(keys(&l2), ["a", "c"]);
    assert!((l2["SearchResults"][0]["Score"].as_f64().unwrap() - 1.0).abs() < 1e-9);
    let dot = search(&mut w, "by-dot", &[1.0, 1.0], 2, "cat = :c").unwrap();
    assert_eq!(keys(&dot), ["c", "a"]);
    assert!((dot["SearchResults"][0]["Score"].as_f64().unwrap() - 2.0).abs() < 1e-9);
    let d = w.ok("DescribeTable", json!({"TableName": "products"}));
    let all = d["Table"]["VectorIndexes"].as_array().unwrap();
    assert_eq!(all.len(), 3);
    assert!(all.iter().all(|v| v["IndexStatus"] == "ACTIVE"));
    assert_eq!(all[0]["SearchSchema"][0]["SearchSchemaElementType"], "HASH");
    w.ok(
        "UpdateTable",
        json!({"TableName": "products", "VectorIndexUpdates": [{"Delete": {"IndexName": "by-dot"}}]}),
    );
    w.restart();
    let d = w.ok("DescribeTable", json!({"TableName": "products"}));
    assert_eq!(d["Table"]["VectorIndexes"].as_array().unwrap().len(), 2);
}

#[test]
fn searches_are_checked() {
    let mut w = World::new();
    products(&mut w);
    assert!(
        search(&mut w, "by-cos", &[1.0, 0.0], 3, "")
            .unwrap_err()
            .contains("HASH attribute cat")
    );
    assert!(
        search(&mut w, "by-cos", &[1.0], 3, "cat = :c")
            .unwrap_err()
            .contains("dimensions")
    );
    assert!(
        search(&mut w, "by-cos", &[0.0, 0.0], 3, "cat = :c")
            .unwrap_err()
            .contains("all zeros")
    );
    assert!(
        search(&mut w, "by-cos", &[1.0, 0.0], 3, "cat > :c")
            .unwrap_err()
            .contains("Only the equality operator")
    );
    let e = w.err(
        "SearchVectors",
        json!({"TableName": "products", "IndexName": "nope", "SearchVector": vec_of(&[1.0, 0.0]), "TopK": 1}),
    );
    assert_eq!(e.code, "ResourceNotFoundException");
    let e = w.err(
        "SearchVectors",
        json!({"TableName": "products", "IndexName": "by-cos", "SearchVector": vec_of(&[1.0, 0.0]), "TopK": 1,
            "SearchConditionExpression": "cat = :c AND title = :t", "ExpressionAttributeValues": {":c": {"S": "toys"}, ":t": {"S": "a"}}}),
    );
    assert!(message(&e).contains("search schema"), "{}", e.message);
    let e = w.err(
        "UpdateTable",
        json!({"TableName": "products", "VectorIndexUpdates": [{"Create": {"IndexName": "other", "VectorAttribute": {"AttributeName": "emb"},
            "Dimensions": 3, "DistanceFunction": "COSINE", "Projection": {"ProjectionType": "ALL"}}}]}),
    );
    assert!(
        message(&e).contains("same number of dimensions"),
        "{}",
        e.message
    );
    let e = w.err(
        "UpdateTable",
        json!({"TableName": "products", "VectorIndexUpdates": [{"Create": index("by-cos", "COSINE")}]}),
    );
    assert!(
        message(&e).contains("Duplicate index name"),
        "{}",
        e.message
    );
}

#[test]
fn backups_and_restores_carry_vector_indexes() {
    let mut w = World::new();
    products(&mut w);
    let b = w.ok(
        "CreateBackup",
        json!({"TableName": "products", "BackupName": "weekly"}),
    );
    let arn = b["BackupDetails"]["BackupArn"].clone();
    let d = w.ok("DescribeBackup", json!({"BackupArn": arn}));
    assert_eq!(
        d["BackupDescription"]["SourceTableFeatureDetails"]["VectorIndexes"][0]["Dimensions"],
        2
    );
    w.ok(
        "RestoreTableFromBackup",
        json!({"TargetTableName": "copy", "BackupArn": arn}),
    );
    let r = w.ok("DescribeTable", json!({"TableName": "copy"}));
    assert_eq!(r["Table"]["VectorIndexes"][0]["IndexName"], "by-cos");
    w.ok(
        "RestoreTableFromBackup",
        json!({"TargetTableName": "copy2", "BackupArn": arn, "VectorIndexOverride": [index("by-l2", "EUCLIDEAN")]}),
    );
    let r = w.ok("DescribeTable", json!({"TableName": "copy2"}));
    assert_eq!(r["Table"]["VectorIndexes"][0]["IndexName"], "by-l2");
    assert_eq!(r["Table"]["VectorIndexes"].as_array().unwrap().len(), 1);
}
