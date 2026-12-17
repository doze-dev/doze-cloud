//! What a sender sets up, read back through both APIs: identities, configuration sets, templates, contact lists, tags and the
//! suppression list.

use serde_json::json;

use super::World;
use crate::api::Api;

#[test]
fn an_identity_made_through_one_api_is_seen_through_the_other() {
    let mut w = World::new();
    let made = w.v2(
        "CreateEmailIdentity",
        &json!({"EmailIdentity": "shop.example"}),
    );
    assert_eq!(made["IdentityType"], json!("DOMAIN"));
    assert_eq!(made["VerifiedForSendingStatus"], json!(true));
    assert_eq!(
        made["DkimAttributes"]["Tokens"].as_array().unwrap().len(),
        3
    );
    w.v1(
        "VerifyEmailIdentity",
        &json!({"EmailAddress": "me@elsewhere.example"}),
    );
    let listed = w.v1("ListIdentities", &json!({}));
    assert_eq!(
        listed["Identities"],
        json!(["me@elsewhere.example", "shop.example"])
    );
    let attrs = w.v1(
        "GetIdentityVerificationAttributes",
        &json!({"Identities": ["shop.example", "me@elsewhere.example"]}),
    );
    assert_eq!(
        attrs["VerificationAttributes"]["shop.example"]["VerificationStatus"],
        json!("Success")
    );
    let dkim = w.v1(
        "GetIdentityDkimAttributes",
        &json!({"Identities": ["shop.example"]}),
    );
    assert_eq!(
        dkim["DkimAttributes"]["shop.example"]["DkimTokens"],
        made["DkimAttributes"]["Tokens"]
    );
    assert_eq!(
        w.err(
            Api::V2,
            "CreateEmailIdentity",
            &json!({"EmailIdentity": "shop.example"})
        )
        .0,
        "AlreadyExistsException"
    );
    w.v2(
        "DeleteEmailIdentity",
        &json!({"EmailIdentity": "shop.example"}),
    );
    assert_eq!(
        w.err(
            Api::V2,
            "GetEmailIdentity",
            &json!({"EmailIdentity": "shop.example"})
        )
        .0,
        "NotFoundException"
    );
}

#[test]
fn a_configuration_set_reads_the_same_in_both_spellings() {
    let mut w = World::new();
    w.v1(
        "CreateConfigurationSet",
        &json!({"ConfigurationSet": {"Name": "app"}}),
    );
    w.v1("CreateConfigurationSetEventDestination", &json!({"ConfigurationSetName": "app", "EventDestination": {
        "Name": "metrics", "Enabled": true, "MatchingEventTypes": ["send", "bounce"],
        "CloudWatchDestination": {"DimensionConfigurations": [{"DimensionName": "campaign", "DimensionValueSource": "messageTag",
            "DefaultDimensionValue": "none"}]}}}));
    let v2 = w.v2(
        "GetConfigurationSetEventDestinations",
        &json!({"ConfigurationSetName": "app"}),
    );
    let d = &v2["EventDestinations"][0];
    assert_eq!(d["MatchingEventTypes"], json!(["BOUNCE", "SEND"]));
    assert_eq!(
        d["CloudWatchDestination"]["DimensionConfigurations"][0]["DimensionValueSource"],
        json!("MESSAGE_TAG")
    );
    w.v2(
        "PutConfigurationSetSuppressionOptions",
        &json!({"ConfigurationSetName": "app", "SuppressedReasons": ["BOUNCE"]}),
    );
    w.v1(
        "UpdateConfigurationSetSendingEnabled",
        &json!({"ConfigurationSetName": "app", "Enabled": false}),
    );
    let got = w.v2(
        "GetConfigurationSet",
        &json!({"ConfigurationSetName": "app"}),
    );
    assert_eq!(got["SendingOptions"]["SendingEnabled"], json!(false));
    assert_eq!(
        got["SuppressionOptions"]["SuppressedReasons"],
        json!(["BOUNCE"])
    );
    let described = w.v1(
        "DescribeConfigurationSet",
        &json!({"ConfigurationSetName": "app",
        "ConfigurationSetAttributeNames": ["eventDestinations", "reputationOptions"]}),
    );
    assert_eq!(
        described["EventDestinations"][0]["MatchingEventTypes"],
        json!(["bounce", "send"])
    );
    assert_eq!(
        described["ReputationOptions"]["SendingEnabled"],
        json!(false)
    );
    assert_eq!(
        w.err(
            Api::V1,
            "CreateConfigurationSet",
            &json!({"ConfigurationSet": {"Name": "app"}})
        )
        .0,
        "ConfigurationSetAlreadyExistsException"
    );
    w.v2(
        "DeleteConfigurationSet",
        &json!({"ConfigurationSetName": "app"}),
    );
    assert_eq!(
        w.v1("ListConfigurationSets", &json!({}))["ConfigurationSets"],
        json!([])
    );
}

#[test]
fn templates_are_one_table_for_both_apis() {
    let mut w = World::new();
    w.v1("CreateTemplate", &json!({"Template": {"TemplateName": "welcome", "SubjectPart": "Hi {{name}}", "TextPart": "t"}}));
    let got = w.v2("GetEmailTemplate", &json!({"TemplateName": "welcome"}));
    assert_eq!(got["TemplateContent"]["Subject"], json!("Hi {{name}}"));
    w.v2(
        "UpdateEmailTemplate",
        &json!({"TemplateName": "welcome", "TemplateContent": {"Subject": "Hello {{name}}", "Text": "t"}}),
    );
    assert_eq!(
        w.v1("GetTemplate", &json!({"TemplateName": "welcome"}))["Template"]["SubjectPart"],
        json!("Hello {{name}}")
    );
    let listed = w.v2("ListEmailTemplates", &json!({}));
    assert_eq!(
        listed["TemplatesMetadata"][0]["TemplateName"],
        json!("welcome")
    );
    let (code, _) = w.err(
        Api::V1,
        "CreateTemplate",
        &json!({"Template": {"TemplateName": "bad", "SubjectPart": "{{#if x}}open", "TextPart": "t"}}),
    );
    assert_eq!(code, "InvalidTemplateException");
    assert_eq!(
        w.err(
            Api::V2,
            "DeleteEmailTemplate",
            &json!({"TemplateName": "none"})
        )
        .0,
        "NotFoundException"
    );
    w.v1("DeleteTemplate", &json!({"TemplateName": "none"}));
}

#[test]
fn a_contact_list_holds_contacts_and_their_topics() {
    let mut w = World::new();
    w.v2(
        "CreateContactList",
        &json!({"ContactListName": "news", "Topics": [
        {"TopicName": "deals", "DisplayName": "Deals", "DefaultSubscriptionStatus": "OPT_IN"},
        {"TopicName": "tips", "DisplayName": "Tips", "DefaultSubscriptionStatus": "OPT_OUT"}]}),
    );
    assert_eq!(
        w.err(
            Api::V2,
            "CreateContactList",
            &json!({"ContactListName": "other"})
        )
        .0,
        "BadRequestException"
    );
    w.v2(
        "CreateContact",
        &json!({"ContactListName": "news", "EmailAddress": "ann@example.com",
        "TopicPreferences": [{"TopicName": "tips", "SubscriptionStatus": "OPT_IN"}]}),
    );
    w.v2(
        "CreateContact",
        &json!({"ContactListName": "news", "EmailAddress": "bob@example.com"}),
    );
    let tips = w.v2(
        "ListContacts",
        &json!({"ContactListName": "news", "Filter": {"FilteredStatus": "OPT_IN",
        "TopicFilter": {"TopicName": "tips"}}}),
    );
    let who: Vec<&str> = tips["Contacts"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["EmailAddress"].as_str().unwrap())
        .collect();
    assert_eq!(who, ["ann@example.com"]);
    let bob = w.v2(
        "GetContact",
        &json!({"ContactListName": "news", "EmailAddress": "bob@example.com"}),
    );
    assert_eq!(
        bob["TopicDefaultPreferences"][0],
        json!({"TopicName": "deals", "SubscriptionStatus": "OPT_IN"})
    );
    w.v2("DeleteContactList", &json!({"ContactListName": "news"}));
    assert!(w.core.contacts.is_empty());
}

#[test]
fn tags_are_kept_on_what_carries_them() {
    let mut w = World::new();
    w.v2(
        "CreateConfigurationSet",
        &json!({"ConfigurationSetName": "app", "Tags": [{"Key": "team", "Value": "web"}]}),
    );
    let arn = format!(
        "arn:aws:ses:us-east-1:{}:configuration-set/app",
        super::ACCOUNT
    );
    w.v2(
        "TagResource",
        &json!({"ResourceArn": arn, "Tags": [{"Key": "env", "Value": "dev"}]}),
    );
    w.v2(
        "UntagResource",
        &json!({"ResourceArn": arn, "TagKeys": ["team"]}),
    );
    assert_eq!(
        w.v2("ListTagsForResource", &json!({"ResourceArn": arn}))["Tags"],
        json!([{"Key": "env", "Value": "dev"}])
    );
    let missing = format!("arn:aws:ses:us-east-1:{}:template/none", super::ACCOUNT);
    assert_eq!(
        w.err(
            Api::V2,
            "ListTagsForResource",
            &json!({"ResourceArn": missing})
        )
        .0,
        "NotFoundException"
    );
}

#[test]
fn the_account_reads_back_what_was_put() {
    let mut w = World::new();
    let account = w.v2("GetAccount", &json!({}));
    assert_eq!(account["ProductionAccessEnabled"], json!(true));
    assert_eq!(account["SendingEnabled"], json!(true));
    assert_eq!(
        account["SuppressionAttributes"]["SuppressedReasons"],
        json!(["BOUNCE", "COMPLAINT"])
    );
    w.v2(
        "PutAccountDetails",
        &json!({"MailType": "TRANSACTIONAL", "WebsiteURL": "https://shop.example",
        "UseCaseDescription": "receipts"}),
    );
    w.v2(
        "PutAccountSendingAttributes",
        &json!({"SendingEnabled": false}),
    );
    let account = w.v2("GetAccount", &json!({}));
    assert_eq!(account["Details"]["MailType"], json!("TRANSACTIONAL"));
    assert_eq!(account["SendingEnabled"], json!(false));
    assert_eq!(
        w.v1("GetAccountSendingEnabled", &json!({}))["Enabled"],
        json!(false)
    );
}
