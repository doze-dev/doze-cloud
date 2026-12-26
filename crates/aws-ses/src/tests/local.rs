//! Sent mail read back: the list and its filters, one message parsed, removal, the bounds, the HTTP routes, and what the relay is
//! asked to do.

use serde_json::{Value, json};

use super::World;
use crate::deliver::Outbound;
use crate::local::LocalCall;
use crate::mail::Filter;
use crate::settings::{Relay, Security, Settings};

fn ask(w: &mut World, call: LocalCall) -> Value {
    w.rt.block_on(w.core.local(call)).reply.unwrap()
}

fn ids(v: &Value) -> Vec<String> {
    v["messages"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["subject"].as_str().unwrap().to_owned())
        .collect()
}

#[test]
fn the_list_is_newest_first_and_filters_hold_together() {
    let mut w = World::new();
    w.verify("shop.example");
    w.send("o@shop.example", &["ann@example.com"], "Welcome Ann");
    w.clock.advance(60_000);
    w.send("o@shop.example", &["bob@example.com"], "Welcome Bob");
    w.clock.advance(60_000);
    w.send("o@shop.example", &["ann@example.com"], "Your receipt");
    assert_eq!(
        ids(&ask(&mut w, LocalCall::List(Filter::default()))),
        ["Your receipt", "Welcome Bob", "Welcome Ann"]
    );
    let ann = Filter {
        to: Some("ANN@example.com".into()),
        ..Filter::default()
    };
    assert_eq!(
        ids(&ask(&mut w, LocalCall::List(ann))),
        ["Your receipt", "Welcome Ann"]
    );
    let welcome = Filter {
        to: Some("*@example.com".into()),
        subject: Some("welcome".into()),
        ..Filter::default()
    };
    assert_eq!(
        ids(&ask(&mut w, LocalCall::List(welcome))),
        ["Welcome Bob", "Welcome Ann"]
    );
    let since = Filter {
        since_ms: Some(super::START + 30_000),
        limit: Some(1),
        ..Filter::default()
    };
    assert_eq!(ids(&ask(&mut w, LocalCall::List(since))), ["Your receipt"]);
    let gone = ask(
        &mut w,
        LocalCall::Delete(Filter {
            subject: Some("Welcome".into()),
            ..Filter::default()
        }),
    );
    assert_eq!(gone, json!({"deleted": 2}));
    assert_eq!(
        ids(&ask(&mut w, LocalCall::List(Filter::default()))),
        ["Your receipt"]
    );
}

#[test]
fn one_message_is_read_parsed_with_its_link() {
    let mut w = World::new();
    w.verify("shop.example");
    let out = w.v2("SendEmail", &json!({"FromEmailAddress": "o@shop.example", "Destination": {"ToAddresses": ["a@example.com"]},
        "Content": {"Simple": {"Subject": {"Data": "Verify"}, "Body": {"Text": {"Data": "Open https://app.example/verify?t=abc"},
            "Html": {"Data": "<a href=\"https://app.example/verify?t=abc\">Verify</a>"}}}}}));
    let id = out["MessageId"].as_str().unwrap().to_owned();
    let got = ask(&mut w, LocalCall::Get(id.clone()));
    assert_eq!(got["id"], json!(id));
    assert_eq!(
        got["message"]["text"],
        json!("Open https://app.example/verify?t=abc")
    );
    assert!(got["message"]["html"].as_str().unwrap().contains("href"));
    assert!(
        got["raw"].as_str().unwrap().starts_with("Message-ID:")
            || got["raw"].as_str().unwrap().contains("Message-ID:")
    );
    assert_eq!(got["events"][0]["type"], json!("Send"));
    let missing = ask(&mut w, LocalCall::Get("nope".into()));
    assert_eq!(missing["status"], json!(404));
    let answer = w.rt.block_on(w.core.local(LocalCall::Raw(id)));
    assert_eq!(answer.file.unwrap().0, "message/rfc822");
}

#[test]
fn the_oldest_go_first_past_the_bounds() {
    let mut w = World::with(Settings {
        max_messages: 2,
        ..Settings::default()
    });
    w.verify("shop.example");
    let first = w.send("o@shop.example", &["a@example.com"], "one");
    w.clock.advance(5);
    w.send("o@shop.example", &["a@example.com"], "two");
    w.clock.advance(5);
    w.send("o@shop.example", &["a@example.com"], "three");
    assert_eq!(
        ids(&ask(&mut w, LocalCall::List(Filter::default()))),
        ["three", "two"]
    );
    assert!(w.core.sent_raw(&first).is_none());
    let mut small = World::with(Settings {
        max_bytes: 1,
        ..Settings::default()
    });
    small.verify("shop.example");
    small.send("o@shop.example", &["a@example.com"], "big one");
    small.clock.advance(5);
    small.send("o@shop.example", &["a@example.com"], "big two");
    // The newest is kept whatever its size.
    assert_eq!(
        ids(&ask(&mut small, LocalCall::List(Filter::default()))),
        ["big two"]
    );
}

#[test]
fn the_relay_is_asked_only_for_allowlisted_recipients() {
    let relay = Relay {
        host: "smtp.example".into(),
        port: 587,
        security: Security::StartTls,
        username: Some("me".into()),
        password: Some("secret".into()),
        allow: vec!["*@example.com".into()],
        password_from: None,
    };
    let mut w = World::with(Settings {
        relay: Some(relay),
        ..Settings::default()
    });
    w.verify("shop.example");
    let id = w.send(
        "o@shop.example",
        &[
            "a@example.com",
            "b@other.example",
            "success@simulator.amazonses.com",
        ],
        "Hi",
    );
    let copies: Vec<_> = w
        .core
        .outbound
        .iter()
        .filter_map(|o| {
            if let Outbound::Relay(c) = o {
                Some(c.clone())
            } else {
                None
            }
        })
        .collect();
    assert_eq!(copies.len(), 1);
    assert_eq!(copies[0].to, ["a@example.com"]);
    let r = w.core.mail.get(&id).unwrap().relay.clone().unwrap();
    assert_eq!((r.state.as_str(), r.skipped.len()), ("sending", 2));
    assert!(!format!("{copies:?}").contains("secret"));
    w.core.relayed(&id, Some("refused".into()));
    assert_eq!(
        w.core.mail.get(&id).unwrap().relay.clone().unwrap().state,
        "failed"
    );
    let settings = ask(&mut w, LocalCall::Settings);
    assert_eq!(settings["relay"]["password"], json!(true));
    assert!(!settings.to_string().contains("secret"));
    let none = w.send("o@shop.example", &["b@other.example"], "Hi");
    assert_eq!(
        w.core.mail.get(&none).unwrap().relay.clone().unwrap().state,
        "skipped"
    );
}

#[test]
fn an_unsubscribe_link_opts_the_contact_out() {
    let mut w = World::new();
    w.v2(
        "CreateContactList",
        &json!({"ContactListName": "news", "Topics": [{"TopicName": "deals", "DisplayName": "Deals",
        "DefaultSubscriptionStatus": "OPT_IN"}]}),
    );
    w.v2(
        "CreateContact",
        &json!({"ContactListName": "news", "EmailAddress": "ann@example.com"}),
    );
    let out = ask(
        &mut w,
        LocalCall::Unsubscribe {
            list: "news".into(),
            topic: Some("deals".into()),
            address: "ann@example.com".into(),
        },
    );
    assert_eq!(out["unsubscribed"], json!(true));
    let c = w.v2(
        "GetContact",
        &json!({"ContactListName": "news", "EmailAddress": "ann@example.com"}),
    );
    assert_eq!(
        c["TopicPreferences"],
        json!([{"TopicName": "deals", "SubscriptionStatus": "OPT_OUT"}])
    );
    let all = ask(
        &mut w,
        LocalCall::Unsubscribe {
            list: "news".into(),
            topic: None,
            address: "ann@example.com".into(),
        },
    );
    assert_eq!(all["unsubscribed"], json!(true));
    assert_eq!(
        w.v2(
            "GetContact",
            &json!({"ContactListName": "news", "EmailAddress": "ann@example.com"})
        )["UnsubscribeAll"],
        json!(true)
    );
}

#[test]
fn the_http_routes_read_the_question() {
    use aws_wire::service::WebRequest;
    let req = |method: &str, path: &str, query: &str, body: &str| WebRequest {
        method: method.into(),
        host: "localhost:4566".into(),
        path: path.into(),
        query: query.into(),
        headers: Vec::new(),
        body: bytes::Bytes::from(body.to_owned()),
        endpoint: "http://localhost:4566".into(),
        signature: aws_wire::service::WebSignature::default(),
    };
    let route = |r: &WebRequest| format!("{:?}", crate::web::route(r));
    assert!(
        route(&req(
            "GET",
            "/_doze/ses/messages",
            "to=a%40example.com&since=2023-11-14T22:13:20Z",
            ""
        ))
        .contains("1700000000000")
    );
    assert!(route(&req("GET", "/_doze/ses/messages", "limit=0", "")).contains("limit must be"));
    assert!(
        route(&req("GET", "/_doze/ses/messages/abc/attachments/1", "", ""))
            .contains("Attachment(\"abc\", 1)")
    );
    assert!(
        route(&req(
            "POST",
            "/_doze/ses/messages/abc/bounce",
            "",
            r#"{"recipient":"a@example.com"}"#
        ))
        .contains("Permanent")
    );
    assert!(
        route(&req("POST", "/_doze/ses/messages/abc/complaint", "", "{}"))
            .contains("MissingParameter")
    );
    assert!(route(&req("PUT", "/_doze/ses/elsewhere", "", "")).contains("UnknownOperation"));
}

#[test]
fn doze_cloud_data_sees_and_empties_the_sent_mail() {
    use aws_actor::{DataAsk, DataReply};
    use aws_wire::storage::Prune;
    let mut w = World::new();
    w.verify("shop.example");
    w.send("o@shop.example", &["a@example.com"], "old");
    w.clock.advance(60_000);
    w.send("o@shop.example", &["a@example.com"], "new");
    let DataReply::Usage(Ok((resources, _))) = w.rt.block_on(w.core.data("", DataAsk::Usage))
    else {
        panic!("usage")
    };
    assert_eq!((resources.len(), resources[0].items), (1, 2));
    let empty = DataAsk::Empty {
        name: "sent mail".into(),
        prune: Prune {
            before_ms: Some(super::START + 1),
            ..Prune::default()
        },
    };
    let DataReply::Emptied(Ok(done)) = w.rt.block_on(w.core.data("us-east-1", empty)) else {
        panic!("empty")
    };
    assert_eq!(done.items, 1);
    assert_eq!(
        ids(&ask(&mut w, LocalCall::List(Filter::default()))),
        ["new"]
    );
    let DataReply::Emptied(Ok(all)) =
        w.rt.block_on(w.core.data("", DataAsk::Reset { dry_run: false }))
    else {
        panic!("reset")
    };
    assert!(all.items >= 2, "{all:?}");
    assert!(w.core.mail.is_empty() && w.core.identities.is_empty());
}
