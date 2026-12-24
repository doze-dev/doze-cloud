//! Sending through both APIs: what is checked, what is built, and what is kept.

use serde_json::json;

use super::World;
use crate::api::Api;
use crate::settings::Settings;

fn b64(s: &[u8]) -> String {
    aws_core::base64::encode(s)
}

#[test]
fn a_simple_send_is_built_kept_and_named_as_ses_names_it() {
    let mut w = World::new();
    w.verify("shop.example");
    let id = w.send(
        "Shop <orders@shop.example>",
        &["ann@example.com"],
        "Your order",
    );
    assert_eq!(id.len(), 60, "{id}");
    assert!(id.starts_with("0100") && id.ends_with("-000000"), "{id}");
    let raw = w.raw(&id);
    assert!(
        raw.contains(&format!("Message-ID: <{id}@email.amazonses.com>")),
        "{raw}"
    );
    assert!(raw.contains("From: Shop <orders@shop.example>"), "{raw}");
    assert!(raw.contains("To: ann@example.com"), "{raw}");
    assert!(raw.contains("Subject: Your order"), "{raw}");
    assert!(raw.contains("\r\n\r\nHello"), "{raw}");
    let m = w.core.mail.get(&id).unwrap();
    assert_eq!(m.subject, "Your order");
    assert_eq!(
        m.events.iter().map(|e| e.kind.as_str()).collect::<Vec<_>>(),
        ["Send", "Delivery"]
    );
}

#[test]
fn the_sender_must_be_a_verified_identity() {
    let mut w = World::new();
    let send = json!({"FromEmailAddress": "me@nowhere.example", "Destination": {"ToAddresses": ["a@example.com"]},
        "Content": {"Simple": {"Subject": {"Data": "s"}, "Body": {"Text": {"Data": "t"}}}}});
    let (code, message) = w.err(Api::V2, "SendEmail", &send);
    assert_eq!(code, "MessageRejected");
    assert!(
        message.contains("Email address is not verified") && message.contains("US-EAST-1"),
        "{message}"
    );
    w.v1(
        "VerifyEmailIdentity",
        &json!({"EmailAddress": "me@nowhere.example"}),
    );
    w.v2("SendEmail", &send);
}

#[test]
fn a_raw_send_keeps_its_headers_but_not_its_bcc() {
    let mut w = World::new();
    w.verify("shop.example");
    let raw = "From: orders@shop.example\r\nTo: ann@example.com\r\nBcc: audit@example.com\r\nSubject: Raw\r\nMessage-ID: <mine@x>\r\nX-Custom: kept\r\n\r\nBody\r\n";
    let out = w.v1(
        "SendRawEmail",
        &json!({"RawMessage": {"Data": b64(raw.as_bytes())}}),
    );
    let id = out["MessageId"].as_str().unwrap();
    let sent = w.raw(id);
    assert!(sent.contains("X-Custom: kept"), "{sent}");
    assert!(
        !sent.contains("Bcc:") && !sent.contains("<mine@x>"),
        "{sent}"
    );
    assert!(
        sent.contains(&format!("<{id}@email.amazonses.com>")),
        "{sent}"
    );
    let m = w.core.mail.get(id).unwrap();
    assert_eq!(m.bcc, ["audit@example.com"]);
    assert_eq!(m.subject, "Raw");
}

#[test]
fn attachments_and_inline_parts_make_a_mixed_message() {
    let mut w = World::new();
    w.verify("shop.example");
    let out = w.v2("SendEmail", &json!({"FromEmailAddress": "orders@shop.example", "Destination": {"ToAddresses": ["a@example.com"]},
        "ReplyToAddresses": ["help@shop.example"],
        "Content": {"Simple": {"Subject": {"Data": "Receipt"}, "Body": {"Text": {"Data": "t"}, "Html": {"Data": "<img src=\"cid:logo\">"}},
            "Headers": [{"Name": "X-Order", "Value": "42"}],
            "Attachments": [
                {"RawContent": b64(b"%PDF-1.4"), "FileName": "receipt.pdf", "ContentType": "application/pdf"},
                {"RawContent": b64(b"PNG"), "FileName": "logo.png", "ContentType": "image/png", "ContentDisposition": "INLINE", "ContentId": "logo"}
            ]}}}));
    let id = out["MessageId"].as_str().unwrap();
    let view = crate::parse::view(w.raw(id).as_bytes());
    assert_eq!(view["attachments"].as_array().unwrap().len(), 2, "{view}");
    let sent = w.raw(id);
    assert!(
        sent.contains("multipart/mixed") && sent.contains("multipart/related"),
        "{sent}"
    );
    assert!(
        sent.contains("Reply-To: help@shop.example") && sent.contains("X-Order: 42"),
        "{sent}"
    );
}

#[test]
fn a_missing_configuration_set_or_paused_sending_refuses_the_send() {
    let mut w = World::new();
    w.verify("shop.example");
    let send = |set: &str| {
        json!({"FromEmailAddress": "o@shop.example", "Destination": {"ToAddresses": ["a@example.com"]},
        "ConfigurationSetName": set, "Content": {"Simple": {"Subject": {"Data": "s"}, "Body": {"Text": {"Data": "t"}}}}})
    };
    assert_eq!(
        w.err(Api::V2, "SendEmail", &send("nope")).0,
        "NotFoundException"
    );
    w.v2(
        "CreateConfigurationSet",
        &json!({"ConfigurationSetName": "paused", "SendingOptions": {"SendingEnabled": false}}),
    );
    assert_eq!(
        w.err(Api::V2, "SendEmail", &send("paused")).0,
        "SendingPausedException"
    );
    w.v1("UpdateAccountSendingEnabled", &json!({"Enabled": false}));
    let v1 = json!({"Source": "o@shop.example", "Destination": {"ToAddresses": ["a@example.com"]},
        "Message": {"Subject": {"Data": "s"}, "Body": {"Text": {"Data": "t"}}}});
    assert_eq!(
        w.err(Api::V1, "SendEmail", &v1).0,
        "AccountSendingPausedException"
    );
}

#[test]
fn the_sandbox_holds_recipients_and_the_quota_when_it_is_on() {
    let mut w = World::with(Settings {
        sandbox: true,
        ..Settings::default()
    });
    w.verify("shop.example");
    let send = |to: &str| {
        json!({"FromEmailAddress": "o@shop.example", "Destination": {"ToAddresses": [to]},
        "Content": {"Simple": {"Subject": {"Data": "s"}, "Body": {"Text": {"Data": "t"}}}}})
    };
    let (code, message) = w.err(Api::V2, "SendEmail", &send("stranger@example.com"));
    assert_eq!(code, "MessageRejected");
    assert!(message.contains("stranger@example.com"), "{message}");
    w.v2("SendEmail", &send("success+1@simulator.amazonses.com"));
    w.verify("friend@example.com");
    w.v2("SendEmail", &send("friend@example.com"));
    let quota = w.v1("GetSendQuota", &json!({}));
    assert_eq!(
        quota,
        json!({"Max24HourSend": 200.0, "MaxSendRate": 1.0, "SentLast24Hours": 1.0})
    );
    assert_eq!(
        w.v2("GetAccount", &json!({}))["ProductionAccessEnabled"],
        json!(false)
    );
}

#[test]
fn a_templated_send_renders_and_a_missing_value_fails_by_event() {
    let mut w = World::new();
    w.verify("shop.example");
    w.v1("CreateTemplate", &json!({"Template": {"TemplateName": "welcome", "SubjectPart": "Hi {{name}}",
        "HtmlPart": "<p>{{#each items}}{{this}} {{/each}}</p>", "TextPart": "{{#if vip}}VIP{{else}}Hello{{/if}} {{name}}"}}));
    let base = json!({"Source": "o@shop.example", "Destination": {"ToAddresses": ["a@example.com"]}, "Template": "welcome"});
    let mut ok = base.clone();
    ok["TemplateData"] = json!(r#"{"name":"Ann","items":["tea","jam"],"vip":true}"#);
    let id = w.v1("SendTemplatedEmail", &ok)["MessageId"]
        .as_str()
        .unwrap()
        .to_owned();
    let view = crate::parse::view(w.raw(&id).as_bytes());
    assert_eq!(view["text"], json!("VIP Ann"));
    assert_eq!(view["html"], json!("<p>tea jam </p>"));
    assert_eq!(w.core.mail.get(&id).unwrap().subject, "Hi Ann");
    let mut missing = base;
    missing["TemplateData"] = json!(r#"{"items":[]}"#);
    let failed = w.v1("SendTemplatedEmail", &missing)["MessageId"]
        .as_str()
        .unwrap()
        .to_owned();
    let m = w.core.mail.get(&failed).unwrap();
    assert_eq!(m.events.len(), 1);
    assert_eq!(m.events[0].kind, "Rendering Failure");
    assert_eq!(
        m.events[0].detail["errorMessage"],
        json!("Attribute 'name' is not present in the rendering data.")
    );
}

#[test]
fn test_render_says_what_is_missing() {
    let mut w = World::new();
    w.v2("CreateEmailTemplate", &json!({"TemplateName": "t", "TemplateContent": {"Subject": "Hi {{name}}", "Text": "{{a.b}}"}}));
    let out = w.v2(
        "TestRenderEmailTemplate",
        &json!({"TemplateName": "t", "TemplateData": r#"{"name":"Ann","a":{"b":"x"}}"#}),
    );
    let rendered = out["RenderedTemplate"].as_str().unwrap();
    assert!(
        rendered.contains("Subject: Hi Ann") && rendered.contains("\r\n\r\nx"),
        "{rendered}"
    );
    w.v1(
        "CreateTemplate",
        &json!({"Template": {"TemplateName": "u", "SubjectPart": "{{who}}", "TextPart": "t"}}),
    );
    let (code, _) = w.err(
        Api::V1,
        "TestRenderTemplate",
        &json!({"TemplateName": "u", "TemplateData": "{}"}),
    );
    assert_eq!(code, "MissingRenderingAttributeException");
    let (code, _) = w.err(
        Api::V1,
        "TestRenderTemplate",
        &json!({"TemplateName": "none", "TemplateData": "{}"}),
    );
    assert_eq!(code, "TemplateDoesNotExistException");
}

#[test]
fn a_bulk_send_answers_each_entry() {
    let mut w = World::new();
    w.verify("shop.example");
    w.v2("CreateEmailTemplate", &json!({"TemplateName": "t", "TemplateContent": {"Subject": "{{greeting}} {{name}}", "Text": "x"}}));
    let out = w.v2("SendBulkEmail", &json!({"FromEmailAddress": "o@shop.example",
        "DefaultContent": {"Template": {"TemplateName": "t", "TemplateData": r#"{"greeting":"Hi","name":"you"}"#}},
        "BulkEmailEntries": [
            {"Destination": {"ToAddresses": ["a@example.com"]}, "ReplacementEmailContent": {"ReplacementTemplate": {"ReplacementTemplateData": r#"{"name":"Ann"}"#}}},
            {"Destination": {"ToAddresses": ["not an address"]}}
        ]}));
    let results = out["BulkEmailEntryResults"].as_array().unwrap();
    assert_eq!(results[0]["Status"], json!("SUCCESS"));
    assert_eq!(results[1]["Status"], json!("INVALID_PARAMETER"));
    let id = results[0]["MessageId"].as_str().unwrap();
    assert_eq!(w.core.mail.get(id).unwrap().subject, "Hi Ann");
}

#[test]
fn list_management_adds_the_unsubscribe_headers_for_one_recipient() {
    let mut w = World::new();
    w.verify("shop.example");
    w.v2(
        "CreateContactList",
        &json!({"ContactListName": "news", "Topics": [{"TopicName": "deals", "DisplayName": "Deals",
        "DefaultSubscriptionStatus": "OPT_IN"}]}),
    );
    let out = w.v2("SendEmail", &json!({"FromEmailAddress": "o@shop.example", "Destination": {"ToAddresses": ["ann@example.com"]},
        "ListManagementOptions": {"ContactListName": "news", "TopicName": "deals"},
        "Content": {"Simple": {"Subject": {"Data": "s"}, "Body": {"Text": {"Data": "Leave: {{amazonSESUnsubscribeUrl}}"}}}}}));
    let raw = w.raw(out["MessageId"].as_str().unwrap());
    let url = "http://localhost:4566/_doze/ses/unsubscribe?list=news&address=ann%40example.com&topic=deals";
    assert!(raw.contains(&format!("List-Unsubscribe: <{url}>")), "{raw}");
    assert!(
        raw.contains("List-Unsubscribe-Post: List-Unsubscribe=One-Click"),
        "{raw}"
    );
    let view = crate::parse::view(raw.as_bytes());
    assert_eq!(view["text"], json!(format!("Leave: {url}")));
}

#[test]
fn a_bulk_send_with_bad_data_on_a_later_entry_sends_nothing() {
    let mut w = World::new();
    w.verify("shop.example");
    w.v2(
        "CreateEmailTemplate",
        &json!({"TemplateName": "t", "TemplateContent": {"Subject": "Hi {{name}}", "Text": "x"}}),
    );
    let before = w.core.mail.len();
    let (code, _) = w.err(Api::V2, "SendBulkEmail", &json!({"FromEmailAddress": "o@shop.example",
        "DefaultContent": {"Template": {"TemplateName": "t", "TemplateData": r#"{"name":"you"}"#}},
        "BulkEmailEntries": [
            {"Destination": {"ToAddresses": ["a@example.com"]}},
            {"Destination": {"ToAddresses": ["b@example.com"]}, "ReplacementEmailContent": {"ReplacementTemplate": {"ReplacementTemplateData": "not json"}}}
        ]}));
    assert_eq!(code, "BadRequestException");
    assert_eq!(
        w.core.mail.len(),
        before,
        "v2: the call failed, so no mail was stored"
    );
}

#[test]
fn a_v1_bulk_destination_with_bad_data_fails_alone() {
    let mut w = World::new();
    w.verify("shop.example");
    w.v2(
        "CreateEmailTemplate",
        &json!({"TemplateName": "t", "TemplateContent": {"Subject": "Hi {{name}}", "Text": "x"}}),
    );
    let before = w.core.mail.len();
    let got = w.v1("SendBulkTemplatedEmail", &json!({"Source": "o@shop.example", "Template": "t",
        "DefaultTemplateData": r#"{"name":"you"}"#,
        "Destinations": [
            {"Destination": {"ToAddresses": ["a@example.com"]}},
            {"Destination": {"ToAddresses": ["b@example.com"]}, "ReplacementTemplateData": "not json"},
            {"Destination": {"ToAddresses": ["c@example.com"]}}
        ]}));
    let status: Vec<&str> = got["Status"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["Status"].as_str().unwrap())
        .collect();
    assert_eq!(status, ["Success", "InvalidParameterValue", "Success"]);
    assert_eq!(
        w.core.mail.len(),
        before + 2,
        "the two good mails were sent"
    );
}
