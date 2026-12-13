//! What the console's mail reader asks: the one search box (`q`), the recipients grouped from the kept mail (To, Cc and Bcc),
//! their bound, the relay's last outcome in the settings, and a configuration set's sending switch as the models define it.

use aws_wire::service::WebRequest;
use serde_json::{Value, json};

use super::World;
use crate::local::LocalCall;
use crate::mail::Filter;
use crate::req::Api;
use crate::settings::{Relay, Security, Settings};

fn ask(w: &mut World, call: LocalCall) -> Value {
    w.rt.block_on(w.core.local(call)).reply.unwrap()
}

fn subjects(v: &Value) -> Vec<String> {
    v["messages"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["subject"].as_str().unwrap().to_owned())
        .collect()
}

fn q(text: &str) -> Filter {
    Filter {
        q: Some(text.into()),
        ..Filter::default()
    }
}

/// The market world: orders mailed to two customers, a verification to one with a copy to the shop, a bounce.
fn market() -> World {
    let mut w = World::new();
    w.verify("market.example");
    w.send(
        "orders@market.example",
        &["ann@example.net"],
        "Your order LD-20411 is confirmed",
    );
    w.clock.advance(60_000);
    w.v2("SendEmail", &json!({"FromEmailAddress": "hello@market.example",
        "Destination": {"ToAddresses": ["Ann <ANN@example.net>"], "CcAddresses": ["ops@market.example"], "BccAddresses": ["audit@market.example", "ann@example.net"]},
        "Content": {"Simple": {"Subject": {"Data": "Verify your email address"}, "Body": {"Text": {"Data": "Open https://web.market.doze/verify?t=7f3a"}}}}}));
    w.clock.advance(60_000);
    w.send(
        "orders@market.example",
        &["carol@example.com"],
        "Your order LD-20418 is confirmed",
    );
    w.clock.advance(60_000);
    w.send(
        "orders@market.example",
        &["bounce@simulator.amazonses.com"],
        "Reset your password",
    );
    w
}

#[test]
fn the_search_box_matches_subject_sender_or_any_recipient_and_not_the_body() {
    let mut w = market();
    let s = |w: &mut World, t: &str| subjects(&ask(w, LocalCall::List(q(t))));
    assert_eq!(
        s(&mut w, "LD-2041"),
        [
            "Your order LD-20418 is confirmed",
            "Your order LD-20411 is confirmed"
        ]
    );
    assert_eq!(s(&mut w, "HELLO@market"), ["Verify your email address"]);
    // A Bcc recipient is a recipient; the body's link is not searched.
    assert_eq!(s(&mut w, "audit@"), ["Verify your email address"]);
    assert!(s(&mut w, "web.market.doze").is_empty());
    assert_eq!(s(&mut w, "simulator").len(), 1);
    // With another filter, both must hold; and a delete takes the same question.
    let both = Filter {
        to: Some("ann@example.net".into()),
        ..q("LD-2041")
    };
    assert_eq!(
        subjects(&ask(&mut w, LocalCall::List(both.clone()))),
        ["Your order LD-20411 is confirmed"]
    );
    assert_eq!(ask(&mut w, LocalCall::Delete(both)), json!({"deleted": 1}));
    assert_eq!(
        subjects(&ask(&mut w, LocalCall::List(Filter::default()))).len(),
        3
    );
}

#[test]
fn recipients_are_grouped_once_a_message_with_cc_and_bcc_newest_first() {
    let mut w = market();
    let v = ask(&mut w, LocalCall::Recipients(Filter::default()));
    assert_eq!(v["messages"], 4);
    assert_eq!(v["more"], false);
    let rows: Vec<(String, u64)> = v["recipients"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| {
            (
                r["address"].as_str().unwrap().to_owned(),
                r["count"].as_u64().unwrap(),
            )
        })
        .collect();
    // ann is To (named, upper case) and Bcc of the same message: counted once there, twice in all.
    assert_eq!(
        rows.first().unwrap(),
        &("bounce@simulator.amazonses.com".to_owned(), 1)
    );
    assert!(
        rows.contains(&("ann@example.net".to_owned(), 2))
            || rows.contains(&("ANN@example.net".to_owned(), 2))
    );
    assert!(rows.contains(&("ops@market.example".to_owned(), 1)));
    assert!(rows.contains(&("audit@market.example".to_owned(), 1)));
    assert_eq!(rows.len(), 5);
    let ann = v["recipients"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["count"] == 2)
        .unwrap();
    assert_eq!(
        ann["latest"],
        aws_core::time::format_iso8601_ms(super::START + 60_000)
    );
    // Under a search, only the results' recipients; `limit` bounds the addresses and says there are more.
    let found = ask(&mut w, LocalCall::Recipients(q("LD-2041")));
    assert_eq!(found["messages"], 2);
    assert_eq!(found["recipients"].as_array().unwrap().len(), 2);
    let one = ask(
        &mut w,
        LocalCall::Recipients(Filter {
            limit: Some(1),
            ..Filter::default()
        }),
    );
    assert_eq!(one["recipients"].as_array().unwrap().len(), 1);
    assert_eq!(one["more"], true);
    assert_eq!(
        one["messages"], 4,
        "the limit bounds addresses, not the messages counted"
    );
}

#[test]
fn the_routes_read_q_and_recipients() {
    let req = |path: &str, query: &str| WebRequest {
        method: "GET".into(),
        host: "localhost:4566".into(),
        path: path.into(),
        query: query.into(),
        headers: Vec::new(),
        body: bytes::Bytes::new(),
        endpoint: "http://localhost:4566".into(),
        signature: aws_wire::service::WebSignature::default(),
    };
    let route = |r: &WebRequest| format!("{:?}", crate::web::route(r));
    assert!(route(&req("/_doze/ses/messages", "q=LD-2041")).contains(r#"q: Some("LD-2041")"#));
    assert!(route(&req("/_doze/ses/messages", "q=%20")).contains("q: None"));
    let r = route(&req("/_doze/ses/recipients", "q=ann&limit=5"));
    assert!(r.starts_with("Ok(Recipients("), "{r}");
    assert!(r.contains("limit: Some(5)"), "{r}");
    assert!(route(&req("/_doze/ses/recipients", "limit=5000")).contains("limit must be"));
}

#[test]
fn the_settings_say_the_relay_last_outcome_and_where_they_are_set() {
    let relay = Relay {
        host: "127.0.0.1".into(),
        port: 2525,
        security: Security::None,
        username: None,
        password: None,
        allow: vec!["me+*@gmail.com".into()],
        password_from: None,
    };
    let mut w = World::with(Settings {
        relay: Some(relay),
        set_in: Some("/work/market/doze.hcl".into()),
        ..Settings::default()
    });
    let none = ask(&mut w, LocalCall::Settings);
    assert_eq!(none["lastRelay"], Value::Null);
    assert_eq!(none["setIn"], "/work/market/doze.hcl");
    w.verify("market.example");
    w.send(
        "hello@market.example",
        &["ann@example.net"],
        "Verify your email address",
    );
    let v = ask(&mut w, LocalCall::Settings);
    assert_eq!(v["lastRelay"]["state"], "skipped");
    assert_eq!(v["lastRelay"]["subject"], "Verify your email address");
    assert_eq!(v["lastRelay"]["skipped"], json!(["ann@example.net"]));
    assert_eq!(v["relay"]["password"], false);
    assert_eq!(
        ask(&mut World::new(), LocalCall::Settings)["setIn"],
        Value::Null
    );
}

#[test]
fn a_set_sends_unless_paused_and_says_so() {
    let mut w = World::new();
    w.v2(
        "CreateConfigurationSet",
        &json!({"ConfigurationSetName": "plain"}),
    );
    let got = w.v2(
        "GetConfigurationSet",
        &json!({"ConfigurationSetName": "plain"}),
    );
    assert_eq!(got["SendingOptions"], json!({"SendingEnabled": true}));
    // An SDK that leaves a false boolean out (Go's v2) pauses a set with `{}`: the member's model default is false.
    w.v2(
        "PutConfigurationSetSendingOptions",
        &json!({"ConfigurationSetName": "plain"}),
    );
    let got = w.v2(
        "GetConfigurationSet",
        &json!({"ConfigurationSetName": "plain"}),
    );
    assert_eq!(got["SendingOptions"], json!({"SendingEnabled": false}));
    w.verify("market.example");
    let (code, _) = w.err(Api::V2, "SendEmail", &json!({"FromEmailAddress": "o@market.example", "ConfigurationSetName": "plain",
        "Destination": {"ToAddresses": ["ann@example.net"]}, "Content": {"Simple": {"Subject": {"Data": "x"}, "Body": {"Text": {"Data": "y"}}}}}));
    assert_eq!(code, "SendingPausedException");
    w.v2(
        "PutConfigurationSetSendingOptions",
        &json!({"ConfigurationSetName": "plain", "SendingEnabled": true}),
    );
    let got = w.v2(
        "GetConfigurationSet",
        &json!({"ConfigurationSetName": "plain"}),
    );
    assert_eq!(got["SendingOptions"], json!({"SendingEnabled": true}));
}
