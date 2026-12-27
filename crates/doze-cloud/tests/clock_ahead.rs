//! A clock that stands days ahead of when the data folder was last in use expires nothing until it has held: here a DynamoDB item whose
//! time to live is over by that clock, and gone at once when the clock is believed.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic
)]

mod start_support;

use std::path::Path;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use start_support::{Server, start};

const DAY_MS: u128 = 86_400_000;

fn now_ms() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_millis()
}

fn last_used(data: &Path, ms: u128) {
    std::fs::create_dir_all(data).unwrap();
    std::fs::write(data.join("clock-seen"), format!("{ms}\n")).unwrap();
}

fn items(server: &Server) -> bool {
    server
        .dynamodb("Scan", r#"{"TableName":"baskets"}"#)
        .contains(r#""Count":1"#)
}

#[test]
fn a_clock_days_ahead_expires_nothing_until_it_has_held() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    last_used(&data, now_ms() - 10 * DAY_MS);
    let server = start(dir.path(), &[]);
    server.dynamodb("CreateTable", r#"{"TableName":"baskets","BillingMode":"PAY_PER_REQUEST","AttributeDefinitions":[{"AttributeName":"id","AttributeType":"S"}],"KeySchema":[{"AttributeName":"id","KeyType":"HASH"}]}"#);
    server.dynamodb("UpdateTimeToLive", r#"{"TableName":"baskets","TimeToLiveSpecification":{"Enabled":true,"AttributeName":"until"}}"#);
    let an_hour_ago = now_ms() / 1000 - 3600;
    let put = server.dynamodb(
        "PutItem",
        &format!(r#"{{"TableName":"baskets","Item":{{"id":{{"S":"a"}},"until":{{"N":"{an_hour_ago}"}}}}}}"#),
    );
    assert!(put.starts_with("HTTP/1.1 200"), "{put}");
    std::thread::sleep(Duration::from_secs(3));
    assert!(items(&server), "the item stays while the clock is in doubt");
    let said = std::fs::read_to_string(dir.path().join("stderr")).unwrap();
    assert!(said.contains("the clock is"), "{said}");
    drop(server);
    let kept = std::fs::read_to_string(data.join("clock-seen")).unwrap();
    assert!(
        kept.trim().parse::<u128>().unwrap() < now_ms() - 9 * DAY_MS,
        "a clock in doubt is not the last one seen: a restart does not make it true"
    );

    last_used(&data, now_ms() - DAY_MS / 2);
    let server = start(dir.path(), &[]);
    for _ in 0..50 {
        if !items(&server) {
            return;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    panic!("a clock that is believed expires what is over");
}
