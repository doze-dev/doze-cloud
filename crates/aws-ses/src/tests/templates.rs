//! Templates as real SES answered them (recorded 2026-12-17): what is refused and in which words, and the message a test render
//! makes, byte for byte with the clock held still.

use serde_json::{Value, json};

use super::World;
use crate::api::Api;

fn v2_template(name: &str, content: Value) -> Value {
    json!({"TemplateName": name, "TemplateContent": content})
}

#[test]
fn a_template_needs_a_name_a_subject_a_part_and_handlebars_that_compile() {
    let mut w = World::new();
    let whole = json!({"Subject": "Hi", "Text": "x"});
    let refused = [
        (
            "with space",
            whole.clone(),
            "Template name <with space>: only alphanumeric ASCII characters, '_', and '-' are allowed.",
        ),
        (
            &"x".repeat(65),
            whole,
            "Template name cannot exceed 64 characters.",
        ),
        ("t", json!({"Text": "x"}), "The subject must be specified."),
        (
            "t",
            json!({"Subject": "x"}),
            "Template must specify at least one of the parts.",
        ),
        (
            "t",
            json!({"Subject": "{{name", "Text": "x"}),
            "Handlebars compilation failed for input Template Content",
        ),
    ];
    for (name, content, words) in refused {
        let got = w.err(Api::V2, "CreateEmailTemplate", &v2_template(name, content));
        assert_eq!(got, ("BadRequestException".to_owned(), words.to_owned()));
    }
    let v1 = |t: Value| json!({"Template": t});
    assert_eq!(
        w.err(
            Api::V1,
            "CreateTemplate",
            &v1(json!({"TemplateName": "t", "TextPart": "x"}))
        ),
        (
            "InvalidParameterValue".to_owned(),
            "The subject must be specified.".to_owned()
        )
    );
    assert_eq!(
        w.err(
            Api::V1,
            "CreateTemplate",
            &v1(json!({"TemplateName": "t", "SubjectPart": "{{n", "TextPart": "x"}))
        ),
        (
            "InvalidTemplateException".to_owned(),
            "Handlebars compilation failed for input Template Content".to_owned()
        )
    );
}

#[test]
fn an_update_is_held_to_the_same_rules_and_changes_nothing_when_refused() {
    let mut w = World::new();
    w.v2(
        "CreateEmailTemplate",
        &v2_template("t", json!({"Subject": "Hi", "Html": "<p>x</p>"})),
    );
    let got = w.err(
        Api::V2,
        "UpdateEmailTemplate",
        &v2_template("t", json!({"Subject": "Hello"})),
    );
    assert_eq!(got.1, "Template must specify at least one of the parts.");
    let kept = w.v2("GetEmailTemplate", &json!({"TemplateName": "t"}));
    assert_eq!(kept["TemplateContent"]["Subject"], json!("Hi"));
}

#[test]
fn a_name_already_taken_names_the_account() {
    let mut w = World::new();
    let t = v2_template("t", json!({"Subject": "Hi", "Text": "x"}));
    w.v2("CreateEmailTemplate", &t);
    let (code, words) = w.err(Api::V2, "CreateEmailTemplate", &t);
    assert_eq!(code, "AlreadyExistsException");
    assert_eq!(
        words,
        format!(
            "Template t already exists for account id {}",
            super::ACCOUNT
        )
    );
}

#[test]
fn a_test_render_of_one_part_is_the_recorded_message() {
    let mut w = World::new();
    let t = json!({"TemplateName": "t", "SubjectPart": "Hi", "TextPart": "x"});
    w.v1("CreateTemplate", &json!({"Template": t}));
    let out = w.v1(
        "TestRenderTemplate",
        &json!({"TemplateName": "t", "TemplateData": "{}"}),
    );
    assert_eq!(
        out["RenderedTemplate"],
        json!(
            "Date: 2023-11-14T22:13:20.000Z\r\nSubject: Hi\r\nMIME-Version: 1.0\r\nContent-Type: text/plain; charset=UTF-8\r\nContent-Transfer-Encoding: 7bit\r\n\r\nx"
        )
    );
}

#[test]
fn a_test_render_of_two_parts_is_the_recorded_message_but_for_its_boundary() {
    // As SES answered it, with its own boundary and time.
    let recorded = "Date: 2026-12-17T08:29:10.721Z\r\nSubject: Hi Ann\r\nMIME-Version: 1.0\r\nContent-Type: multipart/alternative; \r\n\tboundary=\"----=_Part_753_922556421.1797496150721\"\r\n\r\n------=_Part_753_922556421.1797496150721\r\nContent-Type: text/plain; charset=UTF-8\r\nContent-Transfer-Encoding: 7bit\r\n\r\nDear Ann, welcome back.\r\n------=_Part_753_922556421.1797496150721\r\nContent-Type: text/html; charset=UTF-8\r\nContent-Transfer-Encoding: 7bit\r\n\r\n<p><b>a</b><b>b</b></p>\r\n------=_Part_753_922556421.1797496150721--\r\n";
    let mut w = World::new();
    let content = json!({"Subject": "Hi {{name}}", "Text": "Dear {{name}}, {{#if vip}}welcome back{{else}}welcome{{/if}}.",
        "Html": "<p>{{#each items}}<b>{{this}}</b>{{/each}}</p>"});
    w.v2("CreateEmailTemplate", &v2_template("t", content));
    let data = json!({"name": "Ann", "vip": true, "items": ["a", "b"]}).to_string();
    let out = w.v2(
        "TestRenderEmailTemplate",
        &json!({"TemplateName": "t", "TemplateData": data}),
    );
    let expected = recorded
        .replace("2026-12-17T08:29:10.721Z", "2023-11-14T22:13:20.000Z")
        .replace(
            "----=_Part_753_922556421.1797496150721",
            "----=_Part_1_render",
        );
    assert_eq!(out["RenderedTemplate"], json!(expected));
}

#[test]
fn a_test_render_refuses_what_it_cannot_read() {
    let mut w = World::new();
    w.v2(
        "CreateEmailTemplate",
        &v2_template("t", json!({"Subject": "Hi", "Text": "x"})),
    );
    let not_json = json!({"TemplateName": "t", "TemplateData": "not json"});
    assert_eq!(
        w.err(Api::V2, "TestRenderEmailTemplate", &not_json),
        (
            "BadRequestException".to_owned(),
            "Template rendering data is invalid".to_owned()
        )
    );
    assert_eq!(
        w.err(Api::V1, "TestRenderTemplate", &not_json),
        (
            "InvalidRenderingParameterException".to_owned(),
            "Template rendering data is invalid".to_owned()
        )
    );
    assert_eq!(
        w.err(
            Api::V2,
            "TestRenderEmailTemplate",
            &json!({"TemplateName": "none", "TemplateData": "{}"})
        ),
        (
            "NotFoundException".to_owned(),
            format!("Unable to find <none> for <{}>", super::ACCOUNT)
        )
    );
}

#[test]
fn a_template_page_holds_a_hundred_at_most() {
    let mut w = World::new();
    assert_eq!(
        w.err(Api::V2, "ListEmailTemplates", &json!({"PageSize": 101}))
            .1,
        "The page size must be between 1 and 100"
    );
    w.v2("ListEmailTemplates", &json!({"PageSize": 100}));
}
