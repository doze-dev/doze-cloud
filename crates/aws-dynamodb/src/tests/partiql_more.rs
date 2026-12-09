//! PartiQL's `ORDER BY` and `EXISTS`.

use serde_json::{Value, json};

use super::World;

fn world() -> World {
    let mut w = World::new();
    w.table("music", true);
    for (pk, sk) in [("b", 2), ("a", 10), ("b", 1), ("a", 9), ("c", 5)] {
        w.put(
            "music",
            json!({"pk": {"S": pk}, "sk": {"N": sk.to_string()}}),
        );
    }
    w
}

fn keys(out: &Value) -> Vec<(String, String)> {
    out["Items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| {
            (
                i["pk"]["S"].as_str().unwrap().to_owned(),
                i["sk"]["N"].as_str().unwrap().to_owned(),
            )
        })
        .collect()
}

fn pairs(list: &[(&str, &str)]) -> Vec<(String, String)> {
    list.iter()
        .map(|(a, b)| ((*a).to_owned(), (*b).to_owned()))
        .collect()
}

#[test]
fn order_by_sorts_on_key_attributes_and_pages() {
    let mut w = world();
    let out = w.ok(
        "ExecuteStatement",
        json!({"Statement": "SELECT * FROM music WHERE pk = 'a' ORDER BY sk DESC"}),
    );
    assert_eq!(
        keys(&out),
        pairs(&[("a", "10"), ("a", "9")]),
        "numbers by value, descending"
    );
    let out = w.ok(
        "ExecuteStatement",
        json!({"Statement": "SELECT * FROM music ORDER BY pk DESC, sk"}),
    );
    assert_eq!(
        keys(&out),
        pairs(&[("c", "5"), ("b", "1"), ("b", "2"), ("a", "9"), ("a", "10")])
    );
    let first = w.ok(
        "ExecuteStatement",
        json!({"Statement": "SELECT * FROM music ORDER BY pk, sk", "Limit": 2}),
    );
    assert_eq!(keys(&first), pairs(&[("a", "9"), ("a", "10")]));
    let next = w.ok(
        "ExecuteStatement",
        json!({"Statement": "SELECT * FROM music ORDER BY pk, sk", "Limit": 2, "NextToken": first["NextToken"]}),
    );
    assert_eq!(keys(&next), pairs(&[("b", "1"), ("b", "2")]));
}

#[test]
fn exists_is_a_condition_check_of_a_transaction() {
    let mut w = world();
    w.ok(
        "ExecuteTransaction",
        json!({"TransactStatements": [
            {"Statement": "EXISTS(SELECT * FROM music WHERE pk = 'a' AND sk = 9)"},
            {"Statement": "INSERT INTO music VALUE {'pk': 'd', 'sk': 1}"},
        ]}),
    );
    let e = w.err(
        "ExecuteTransaction",
        json!({"TransactStatements": [
            {"Statement": "EXISTS(SELECT * FROM music WHERE pk = 'a' AND sk = 9 AND title IS NOT MISSING)"},
            {"Statement": "INSERT INTO music VALUE {'pk': 'e', 'sk': 1}"},
        ]}),
    );
    assert_eq!(e.code, "TransactionCanceledException");
    assert!(
        e.message.contains("[ConditionalCheckFailed, None]"),
        "{}",
        e.message
    );
    let e = w.err(
        "ExecuteStatement",
        json!({"Statement": "EXISTS(SELECT * FROM music WHERE pk = 'a' AND sk = 9)"}),
    );
    assert_eq!(e.code, "ValidationException");
}
