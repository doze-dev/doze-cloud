//! What happens after a send: the mailbox simulator, event destinations, classic notifications, the suppression list, and the
//! counts.

use serde_json::{Value, json};

use super::World;
use crate::local::LocalCall;

/// A set whose destination is a topic a queue reads; returns the queue's name.
fn set_to_queue(w: &mut World, set: &str, types: Value) -> String {
    let topic = w.topic_to_queue(set);
    w.v2(
        "CreateConfigurationSet",
        &json!({"ConfigurationSetName": set}),
    );
    w.v2("CreateConfigurationSetEventDestination", &json!({"ConfigurationSetName": set, "EventDestinationName": "to-sns",
        "EventDestination": {"Enabled": true, "MatchingEventTypes": types, "SnsDestination": {"TopicArn": topic}}}));
    set.to_owned()
}

fn send_through(w: &mut World, set: &str, to: &[&str]) -> String {
    let out = w.v2(
        "SendEmail",
        &json!({"FromEmailAddress": "o@shop.example", "Destination": {"ToAddresses": to},
        "ConfigurationSetName": set, "EmailTags": [{"Name": "campaign", "Value": "spring"}],
        "Content": {"Simple": {"Subject": {"Data": "Hi"}, "Body": {"Text": {"Data": "t"}}}}}),
    );
    out["MessageId"].as_str().unwrap().to_owned()
}

fn types(events: &[Value]) -> Vec<String> {
    let mut t: Vec<String> = events
        .iter()
        .map(|e| e["eventType"].as_str().unwrap().to_owned())
        .collect();
    t.sort();
    t
}

#[test]
fn the_simulator_s_addresses_make_ses_s_events_on_the_topic() {
    let mut w = World::new();
    w.verify("shop.example");
    let q = set_to_queue(
        &mut w,
        "events",
        json!(["SEND", "DELIVERY", "BOUNCE", "COMPLAINT"]),
    );
    let id = send_through(
        &mut w,
        &q,
        &[
            "success@simulator.amazonses.com",
            "bounce@simulator.amazonses.com",
            "complaint+x@simulator.amazonses.com",
        ],
    );
    w.deliver();
    let events = w.drain(&q);
    assert_eq!(
        types(&events),
        ["Bounce", "Complaint", "Delivery", "Delivery", "Send"]
    );
    let send = events.iter().find(|e| e["eventType"] == "Send").unwrap();
    assert_eq!(send["mail"]["messageId"], json!(id));
    assert_eq!(
        send["mail"]["sourceArn"],
        json!(format!(
            "arn:aws:ses:us-east-1:{}:identity/shop.example",
            super::ACCOUNT
        ))
    );
    assert_eq!(send["mail"]["tags"]["campaign"], json!(["spring"]));
    assert_eq!(
        send["mail"]["tags"]["ses:configuration-set"],
        json!(["events"])
    );
    assert_eq!(send["mail"]["commonHeaders"]["subject"], json!("Hi"));
    let bounce = events.iter().find(|e| e["eventType"] == "Bounce").unwrap();
    assert_eq!(bounce["bounce"]["bounceType"], json!("Permanent"));
    assert_eq!(
        bounce["bounce"]["bouncedRecipients"][0]["status"],
        json!("5.1.1")
    );
    let complaint = events
        .iter()
        .find(|e| e["eventType"] == "Complaint")
        .unwrap();
    assert_eq!(
        complaint["complaint"]["complainedRecipients"][0]["emailAddress"],
        json!("complaint+x@simulator.amazonses.com")
    );
    // The simulator's addresses never join the suppression list.
    assert!(w.core.suppressed.is_empty());
    let published = &w.core.mail.get(&id).unwrap().events[0].published;
    assert_eq!(published.len(), 1, "{published:?}");
}

#[test]
fn a_destination_takes_only_its_types_and_a_disabled_one_none() {
    let mut w = World::new();
    w.verify("shop.example");
    let q = set_to_queue(&mut w, "bounces", json!(["BOUNCE"]));
    send_through(
        &mut w,
        &q,
        &[
            "success@simulator.amazonses.com",
            "bounce@simulator.amazonses.com",
        ],
    );
    w.deliver();
    assert_eq!(types(&w.drain(&q)), ["Bounce"]);
    w.v2(
        "UpdateConfigurationSetEventDestination",
        &json!({"ConfigurationSetName": q, "EventDestinationName": "to-sns",
        "EventDestination": {"Enabled": false, "MatchingEventTypes": ["BOUNCE"]}}),
    );
    send_through(&mut w, &q, &["bounce@simulator.amazonses.com"]);
    w.deliver();
    assert!(w.drain(&q).is_empty());
}

#[test]
fn an_identity_s_topics_get_the_classic_notifications() {
    let mut w = World::new();
    w.v1("VerifyDomainIdentity", &json!({"Domain": "shop.example"}));
    let topic = w.topic_to_queue("classic");
    w.v1(
        "SetIdentityNotificationTopic",
        &json!({"Identity": "shop.example", "NotificationType": "Bounce", "SnsTopic": topic}),
    );
    w.v1(
        "SetIdentityHeadersInNotificationsEnabled",
        &json!({"Identity": "shop.example", "NotificationType": "Bounce", "Enabled": true}),
    );
    w.send(
        "o@shop.example",
        &[
            "bounce@simulator.amazonses.com",
            "success@simulator.amazonses.com",
        ],
        "Hi",
    );
    w.deliver();
    let got = w.drain("classic");
    assert_eq!(got.len(), 1, "{got:?}");
    assert_eq!(got[0]["notificationType"], json!("Bounce"));
    assert_eq!(got[0]["mail"]["sourceIp"], json!("127.0.0.1"));
    assert!(got[0]["mail"]["headers"].is_array());
    let attrs = w.v1(
        "GetIdentityNotificationAttributes",
        &json!({"Identities": ["shop.example"]}),
    );
    assert_eq!(
        attrs["NotificationAttributes"]["shop.example"]["BounceTopic"],
        json!(topic)
    );
}

#[test]
fn a_bounce_for_a_real_recipient_puts_it_on_the_list_and_the_next_send_bounces() {
    let mut w = World::new();
    w.verify("shop.example");
    let id = w.send("o@shop.example", &["Ann@Example.com"], "Hi");
    let call = LocalCall::Simulate {
        id: id.clone(),
        recipient: "ann@example.com".into(),
        bounce: Some("Permanent".into()),
    };
    let out = w.rt.block_on(w.core.local(call)).reply.unwrap();
    assert_eq!(
        out["events"].as_array().unwrap().last().unwrap()["type"],
        json!("Bounce")
    );
    let entry = w.v2(
        "GetSuppressedDestination",
        &json!({"EmailAddress": "ann@example.com"}),
    );
    assert_eq!(entry["SuppressedDestination"]["Reason"], json!("BOUNCE"));
    assert_eq!(
        entry["SuppressedDestination"]["Attributes"]["MessageId"],
        json!(id)
    );
    let next = w.send("o@shop.example", &["ann@example.com"], "Again");
    let m = w.core.mail.get(&next).unwrap();
    assert_eq!(m.events[1].kind, "Bounce");
    assert_eq!(
        m.events[1].detail["bounceSubType"],
        json!("OnAccountSuppressionList")
    );
    w.v2(
        "DeleteSuppressedDestination",
        &json!({"EmailAddress": "ann@example.com"}),
    );
    let after = w.send("o@shop.example", &["ann@example.com"], "Third");
    assert_eq!(w.core.mail.get(&after).unwrap().events[1].kind, "Delivery");
}

#[test]
fn the_account_s_reasons_decide_what_joins_the_list() {
    let mut w = World::new();
    w.verify("shop.example");
    w.v2(
        "PutAccountSuppressionAttributes",
        &json!({"SuppressedReasons": ["COMPLAINT"]}),
    );
    let id = w.send("o@shop.example", &["a@example.com", "b@example.com"], "Hi");
    let bounce = LocalCall::Simulate {
        id: id.clone(),
        recipient: "a@example.com".into(),
        bounce: Some("Permanent".into()),
    };
    w.rt.block_on(w.core.local(bounce));
    let complaint = LocalCall::Simulate {
        id,
        recipient: "b@example.com".into(),
        bounce: None,
    };
    w.rt.block_on(w.core.local(complaint));
    let list = w.v2("ListSuppressedDestinations", &json!({}));
    let listed: Vec<&str> = list["SuppressedDestinationSummaries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["EmailAddress"].as_str().unwrap())
        .collect();
    assert_eq!(listed, ["b@example.com"]);
}

#[test]
fn statistics_count_attempts_bounces_and_complaints() {
    let mut w = World::new();
    w.verify("shop.example");
    w.send(
        "o@shop.example",
        &[
            "bounce@simulator.amazonses.com",
            "complaint@simulator.amazonses.com",
            "a@example.com",
        ],
        "Hi",
    );
    let stats = w.v1("GetSendStatistics", &json!({}));
    let point = &stats["SendDataPoints"][0];
    assert_eq!(
        (
            point["DeliveryAttempts"].clone(),
            point["Bounces"].clone(),
            point["Complaints"].clone()
        ),
        (json!(3), json!(1), json!(1))
    );
    assert_eq!(
        w.v1("GetSendQuota", &json!({}))["SentLast24Hours"],
        json!(1.0)
    );
}

#[test]
fn a_virus_is_rejected_and_not_delivered() {
    let mut w = World::new();
    w.verify("shop.example");
    let eicar = r"X5O!P%@AP[4\PZX54(P^)7CC)7}$EICAR-STANDARD-ANTIVIRUS-TEST-FILE!$H+H*";
    let out = w.v2("SendEmail", &json!({"FromEmailAddress": "o@shop.example", "Destination": {"ToAddresses": ["a@example.com"]},
        "Content": {"Simple": {"Subject": {"Data": "s"}, "Body": {"Text": {"Data": "t"}},
            "Attachments": [{"RawContent": aws_core::base64::encode(eicar.as_bytes()), "FileName": "eicar.com"}]}}}));
    let m = w.core.mail.get(out["MessageId"].as_str().unwrap()).unwrap();
    assert_eq!(
        m.events.iter().map(|e| e.kind.as_str()).collect::<Vec<_>>(),
        ["Reject"]
    );
}
