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

#[test]
fn a_key_length_is_still_there_after_a_reopen() {
    let mut w = World::new();
    w.v2(
        "CreateEmailIdentity",
        &json!({"EmailIdentity": "shop.example",
        "DkimSigningAttributes": {"NextSigningKeyLength": "RSA_1024_BIT"}}),
    );
    w.reopen();
    let got = w.v2(
        "GetEmailIdentity",
        &json!({"EmailIdentity": "shop.example"}),
    );
    assert_eq!(
        got["DkimAttributes"]["CurrentSigningKeyLength"],
        json!("RSA_1024_BIT")
    );
}

/// A file from before key lengths were kept has no table for them: it opens, and its identities sign with 2048 bits.
#[test]
fn a_store_from_before_key_lengths_opens() {
    let dir = aws_testkit::TempDir::new("ses-before-dkim-keys");
    let before = [
        "identities",
        "templates",
        "configuration_sets",
        "suppressed",
        "contact_lists",
        "contacts",
        "accounts",
        "mail",
        "raw",
    ];
    let db = doze_store::Db::open(dir.path(), crate::core::FILE, &before).unwrap();
    let mut identities =
        doze_store::records::Records::<crate::model::Identity>::new("identities", "identity", 1);
    identities.insert(
        "us-east-1/shop.example".to_owned(),
        crate::model::Identity {
            name: "shop.example".to_owned(),
            domain: true,
            status: "SUCCESS".to_owned(),
            dkim_tokens: vec!["a".to_owned(), "b".to_owned(), "c".to_owned()],
            ..crate::model::Identity::default()
        },
    );
    let saved = db.submit_with_rows(vec![identities.stage().unwrap()], Vec::new());
    saved.unwrap().wait().unwrap();
    db.close();

    let clock = std::sync::Arc::new(doze_runtime::ManualClock::at(super::START));
    let settings = std::sync::Arc::new(crate::settings::Settings::default());
    let core = crate::core::Core::open_in(dir.path(), clock, None, settings).unwrap();
    assert!(core.identity("us-east-1", "shop.example").is_some());
    assert!(core.dkim_keys.is_empty());
}
