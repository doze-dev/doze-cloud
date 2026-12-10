//! SNS's SMS sandbox in the console: a number added through the kind's create, listed with its status, its one-time password read
//! from SNS's doze-only view (`GET /api/v1/sns/sms-sandbox`), verified with a kind operation and deleted. Against real services on a
//! real bus.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod support;
#[path = "resources/world.rs"]
mod world;

use aws_peers::Mode;
use serde_json::{Value, json};
use support::{keys, ts_keys};
use world::world;

const KIND: &str = "/api/v1/resources/sns/sms-sandbox";
const CODES: &str = "/api/v1/sns/sms-sandbox";
const NUMBER: &str = "+14255550100";

fn status_of(list: &Value, number: &str) -> String {
    list["rows"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["name"] == number)
        .map(|r| r["cells"][0].as_str().unwrap().to_owned())
        .unwrap_or_default()
}

#[tokio::test]
async fn a_number_is_added_read_with_its_password_verified_and_deleted() {
    let w = world("sns-sms", Mode::Enforce, &[]);
    let (status, made) = w
        .send(
            "POST",
            KIND,
            &json!({"PhoneNumber": NUMBER, "LanguageCode": "en-GB"}),
        )
        .await;
    assert_eq!(status, 201, "{made}");
    assert_eq!(made["name"], NUMBER);
    let (status, list) = w.get(KIND).await;
    assert_eq!(status, 200, "{list}");
    assert_eq!(status_of(&list, NUMBER), "Pending");

    let (status, codes) = w.get(CODES).await;
    assert_eq!(status, 200, "{codes}");
    assert_eq!(keys(&codes), ts_keys("SmsSandbox"));
    assert_eq!(
        codes["address"],
        "/_doze/sns/DozeSmsSandbox?Region=us-east-1"
    );
    let one = &codes["numbers"][0];
    assert_eq!(keys(one), ts_keys("SandboxNumber"));
    assert_eq!(
        (one["phone_number"].as_str(), one["status"].as_str()),
        (Some(NUMBER), Some("Pending"))
    );
    assert_eq!(one["language"], "en-GB");
    let code = one["code"].as_str().unwrap().to_owned();
    assert_eq!(code.len(), 6);
    assert!(code.chars().all(|c| c.is_ascii_digit()));

    // A wrong password is SNS's refusal, passed on; the right one verifies.
    let wrong = if code == "000000" { "111111" } else { "000000" };
    let (status, refused) = w
        .send(
            "POST",
            &format!("{KIND}/op/VerifySMSSandboxPhoneNumber"),
            &json!({"PhoneNumber": NUMBER, "OneTimePassword": wrong}),
        )
        .await;
    assert_eq!(status, 400, "{refused}");
    assert_eq!(refused["code"], "VerificationException");
    let (status, done) = w
        .send(
            "POST",
            &format!("{KIND}/op/VerifySMSSandboxPhoneNumber"),
            &json!({"PhoneNumber": NUMBER, "OneTimePassword": code}),
        )
        .await;
    assert_eq!(status, 200, "{done}");
    assert_eq!(status_of(&w.get(KIND).await.1, NUMBER), "Verified");
    assert_eq!(w.get(CODES).await.1["numbers"][0]["status"], "Verified");

    w.delete(KIND, NUMBER).await;
    assert_eq!(w.get(CODES).await.1["numbers"], json!([]));
    // The password is read in this process, not called: Live shows the AWS calls alone.
    assert!(!w.live().iter().any(|c| c.contains("DozeSmsSandbox")));
}

#[tokio::test]
async fn the_account_is_in_the_sandbox_with_no_origination_numbers() {
    let w = world("sns-sms-account", Mode::Enforce, &[]);
    let (status, sandbox) = w
        .send(
            "POST",
            &format!("{KIND}/op/GetSMSSandboxAccountStatus"),
            &json!({}),
        )
        .await;
    assert_eq!(
        (status, &sandbox["IsInSandbox"]),
        (200, &json!(true)),
        "{sandbox}"
    );
    let (status, origination) = w
        .send(
            "POST",
            &format!("{KIND}/op/ListOriginationNumbers"),
            &json!({}),
        )
        .await;
    assert_eq!(status, 200, "{origination}");
    assert_eq!(origination["PhoneNumbers"], json!([]));
}

#[tokio::test]
async fn the_passwords_are_not_read_when_sns_is_not_served() {
    let w = world("sns-sms-off", Mode::Enforce, &["sqs"]);
    let (status, refused) = w.get(CODES).await;
    assert_eq!(status, 409, "{refused}");
    assert_eq!(refused["code"], "NOT_SERVED");
}
