//! A store that is closed and opened again, as a service that went to sleep and woke does: what holds a JSON value (event
//! destinations, topics, contact preferences, account details, a sent message's events) must read back, not stop the service
//! from opening.

use serde_json::json;

use super::World;

/// A store with one of everything that holds a JSON value; returns the id of the message sent.
fn filled(w: &mut World) -> String {
    w.verify("shop.example");
    w.v2(
        "CreateConfigurationSet",
        &json!({"ConfigurationSetName": "app"}),
    );
    w.v2(
        "CreateConfigurationSetEventDestination",
        &json!({"ConfigurationSetName": "app", "EventDestinationName": "metrics",
        "EventDestination": {"Enabled": true, "MatchingEventTypes": ["SEND", "DELIVERY"],
        "CloudWatchDestination": {"DimensionConfigurations": [{"DimensionName": "campaign",
        "DimensionValueSource": "MESSAGE_TAG", "DefaultDimensionValue": "none"}]}}}),
    );
    w.v2(
        "CreateContactList",
        &json!({"ContactListName": "news", "Topics": [
        {"TopicName": "tips", "DisplayName": "Tips", "DefaultSubscriptionStatus": "OPT_OUT"}]}),
    );
    w.v2(
        "CreateContact",
        &json!({"ContactListName": "news", "EmailAddress": "ann@example.com",
        "TopicPreferences": [{"TopicName": "tips", "SubscriptionStatus": "OPT_IN"}]}),
    );
    w.v2(
        "PutAccountDetails",
        &json!({"MailType": "TRANSACTIONAL", "WebsiteURL": "https://shop.example",
        "UseCaseDescription": "orders", "ProductionAccessEnabled": false}),
    );
    let sent = w.v2(
        "SendEmail",
        &json!({"FromEmailAddress": "o@shop.example",
        "Destination": {"ToAddresses": ["success@simulator.amazonses.com"]},
        "ConfigurationSetName": "app",
        "Content": {"Simple": {"Subject": {"Data": "Hi"}, "Body": {"Text": {"Data": "t"}}}}}),
    );
    sent["MessageId"].as_str().unwrap().to_owned()
}

#[test]
fn everything_that_holds_a_json_value_opens_again() {
    let mut w = World::new();
    let id = filled(&mut w);
    w.reopen();

    let set = w.v2(
        "GetConfigurationSet",
        &json!({"ConfigurationSetName": "app"}),
    );
    assert_eq!(set["ConfigurationSetName"], json!("app"));
    let destinations = w.v2(
        "GetConfigurationSetEventDestinations",
        &json!({"ConfigurationSetName": "app"}),
    );
    assert_eq!(
        destinations["EventDestinations"][0]["Name"],
        json!("metrics")
    );
    let list = w.v2("GetContactList", &json!({"ContactListName": "news"}));
    assert_eq!(list["Topics"][0]["TopicName"], json!("tips"));
    let contact = w.v2(
        "GetContact",
        &json!({"ContactListName": "news", "EmailAddress": "ann@example.com"}),
    );
    assert_eq!(
        contact["TopicPreferences"][0]["SubscriptionStatus"],
        json!("OPT_IN")
    );
    let account = w.v2("GetAccount", &json!({}));
    assert_eq!(account["Details"]["MailType"], json!("TRANSACTIONAL"));
    let mail = w
        .core
        .sent(&crate::mail::Filter::default())
        .into_iter()
        .find(|m| m.id == id)
        .map(|m| m.events.len());
    assert!(
        mail.is_some_and(|n| n > 0),
        "the message and its events came back"
    );
}
