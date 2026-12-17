//! Email templates, both APIs over one table: create, read, update, delete, list, the test render, and the render a templated send
//! makes. The parts are rendered as Handlebars (`render.rs`).

use aws_wire::ApiError;
use aws_wire::input::In;
use serde_json::{Value, json};

use crate::answer::secs;
use crate::api::Api;
use crate::core::Core;
use crate::errors::{exists, invalid, not_found, v1_error};
use crate::ids::key;
use crate::mime::{Head, Simple};
use crate::model::Template;
use crate::page::{check_size, page};
use crate::render::{RenderError, check, render};

/// Refuses what cannot be stored as a template: a name that is not letters, digits, `_` and `-` (64 at most), no subject,
/// neither a text nor an HTML part, or a part that is not Handlebars.
fn check_stored(api: Api, t: &Template) -> Result<(), ApiError> {
    let given = |p: &Option<String>| p.as_deref().is_some_and(|p| !p.is_empty());
    let name = &t.name;
    if name.chars().count() > 64 {
        return Err(invalid(api, "Template name cannot exceed 64 characters."));
    }
    if name.is_empty()
        || !name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    {
        return Err(invalid(
            api,
            format!(
                "Template name <{name}>: only alphanumeric ASCII characters, '_', and '-' are allowed."
            ),
        ));
    }
    if !given(&t.subject) {
        return Err(invalid(api, "The subject must be specified."));
    }
    if !given(&t.text) && !given(&t.html) {
        return Err(invalid(
            api,
            "Template must specify at least one of the parts.",
        ));
    }
    for part in [&t.subject, &t.text, &t.html].into_iter().flatten() {
        if check(part).is_err() {
            let words = "Handlebars compilation failed for input Template Content";
            return Err(match api {
                Api::V1 => ApiError::modeled("InvalidTemplateException", words),
                Api::V2 => invalid(api, words),
            });
        }
    }
    Ok(())
}

pub(crate) fn no_template(api: Api, name: &str) -> ApiError {
    not_found(
        api,
        "TemplateDoesNotExistException",
        format!("Template {name} does not exist."),
    )
}

/// The parts a template renders, rendered: subject, text, HTML.
pub(crate) type Rendered = (String, Option<String>, Option<String>);

/// Renders the three parts with `data`.
pub(crate) fn render_parts(t: &Template, data: &Value) -> Result<Rendered, RenderError> {
    let part = |p: &Option<String>| p.as_deref().map(|s| render(s, data)).transpose();
    let subject = render(t.subject.as_deref().unwrap_or_default(), data)?;
    Ok((subject, part(&t.text)?, part(&t.html)?))
}

/// `TemplateData` read as JSON.
pub(crate) fn data_of(api: Api, text: &str) -> Result<Value, ApiError> {
    let v: Value =
        serde_json::from_str(if text.trim().is_empty() { "{}" } else { text }).map_err(|_| {
            match api {
                Api::V1 => ApiError::modeled(
                    "InvalidRenderingParameterException",
                    "Template data must be a valid JSON object.",
                ),
                Api::V2 => invalid(api, "Template data must be a valid JSON object."),
            }
        })?;
    Ok(v)
}

impl Core {
    pub(crate) fn template(&self, region: &str, name: &str) -> Option<&Template> {
        self.templates.get(&key(region, name))
    }

    /// Makes or replaces (`replace`) a template, after checking it is one.
    pub(crate) fn put_template(
        &mut self,
        api: Api,
        (region, account): (&str, &str),
        t: Template,
        replace: bool,
    ) -> Result<(), ApiError> {
        check_stored(api, &t)?;
        let k = key(region, &t.name);
        match (self.templates.get(&k), replace) {
            (Some(_), false) => Err(exists(
                api,
                "AlreadyExistsException",
                format!(
                    "Template {} already exists for account id {account}",
                    t.name
                ),
            )),
            (None, true) => Err(no_template(api, &t.name)),
            (Some(old), true) => {
                let t = Template {
                    created_ms: old.created_ms,
                    tags: old.tags.clone(),
                    ..t
                };
                self.templates.insert(k, t);
                Ok(())
            }
            (None, false) => {
                self.templates.insert(
                    k,
                    Template {
                        created_ms: self.now_ms(),
                        ..t
                    },
                );
                Ok(())
            }
        }
    }

    pub(crate) fn delete_template(
        &mut self,
        api: Api,
        region: &str,
        name: &str,
    ) -> Result<Value, ApiError> {
        let gone = self.templates.remove(&key(region, name));
        // v1 answers a delete of a missing template as a success; v2 refuses it.
        if gone.is_none() && api == Api::V2 {
            return Err(no_template(api, name));
        }
        Ok(json!({}))
    }

    fn list_templates(&self, api: Api, r: &In<'_>, size: Option<i64>) -> Result<Value, ApiError> {
        let prefix = format!("{}/", r.region());
        let names: Vec<Value> = self
            .templates
            .with_prefix(&prefix)
            .map(|(_, t)| match api {
                Api::V1 => json!({"Name": t.name, "CreatedTimestamp": secs(t.created_ms)}),
                Api::V2 => json!({"TemplateName": t.name, "CreatedTimestamp": secs(t.created_ms)}),
            })
            .collect();
        let (shown, next) = page(api, &names, r.opt("NextToken"), size)?;
        Ok(json!({"TemplatesMetadata": shown, "NextToken": next}))
    }

    /// The test render: the whole MIME message the template makes with the data, or why it does not render.
    fn test_render(&self, api: Api, r: &In<'_>) -> Result<Value, ApiError> {
        let name = r.s("TemplateName");
        let t = self.template(r.region(), name).ok_or_else(|| match api {
            Api::V1 => no_template(api, name),
            Api::V2 => not_found(
                api,
                "",
                format!("Unable to find <{name}> for <{}>", r.account()),
            ),
        })?;
        let data = data_of(api, r.s("TemplateData")).map_err(|e| ApiError {
            message: "Template rendering data is invalid".to_owned(),
            ..e
        })?;
        let (subject, text, html) = render_parts(t, &data).map_err(|e| match (api, &e) {
            (Api::V1, RenderError::Missing(_)) => {
                v1_error("MissingRenderingAttributeException", e.to_string())
            }
            (Api::V1, RenderError::Syntax(_)) => {
                v1_error("InvalidRenderingParameterException", e.to_string())
            }
            (Api::V2, _) => invalid(api, e.to_string()),
        })?;
        let simple = Simple {
            subject,
            text,
            html,
            ..Simple::default()
        };
        // A test render has no envelope: SES puts the time first, in ISO 8601, and the subject and parts follow.
        let raw = crate::mime::build(&Head::default(), &simple, "render");
        let date = aws_core::time::format_iso8601_ms(self.now_ms());
        let rendered = format!("Date: {date}\r\n{}", String::from_utf8_lossy(&raw));
        Ok(json!({"RenderedTemplate": rendered}))
    }

    pub(crate) fn v1_put_template(&mut self, r: &In<'_>, replace: bool) -> Result<Value, ApiError> {
        let t = r.json("Template").unwrap_or(Value::Null);
        let text = |k: &str| t.get(k).and_then(Value::as_str).map(str::to_owned);
        let template = Template {
            name: text("TemplateName").unwrap_or_default(),
            subject: text("SubjectPart"),
            text: text("TextPart"),
            html: text("HtmlPart"),
            ..Template::default()
        };
        self.put_template(Api::V1, (r.region(), r.account()), template, replace)?;
        Ok(json!({}))
    }

    pub(crate) fn v1_get_template(&mut self, r: &In<'_>) -> Result<Value, ApiError> {
        let name = r.s("TemplateName");
        let t = self
            .template(r.region(), name)
            .ok_or_else(|| no_template(Api::V1, name))?;
        Ok(
            json!({"Template": {"TemplateName": t.name, "SubjectPart": t.subject, "TextPart": t.text, "HtmlPart": t.html}}),
        )
    }

    pub(crate) fn v1_list_templates(&mut self, r: &In<'_>) -> Result<Value, ApiError> {
        self.list_templates(Api::V1, r, r.int("MaxItems"))
    }

    pub(crate) fn v1_test_render(&mut self, r: &In<'_>) -> Result<Value, ApiError> {
        self.test_render(Api::V1, r)
    }

    pub(crate) fn v2_put_template(&mut self, r: &In<'_>, replace: bool) -> Result<Value, ApiError> {
        let c = r.json("TemplateContent").unwrap_or(Value::Null);
        let text = |k: &str| c.get(k).and_then(Value::as_str).map(str::to_owned);
        let template = Template {
            name: r.s("TemplateName").to_owned(),
            subject: text("Subject"),
            text: text("Text"),
            html: text("Html"),
            tags: r.key_values("Tags", "Key", "Value").into_iter().collect(),
            ..Template::default()
        };
        self.put_template(Api::V2, (r.region(), r.account()), template, replace)?;
        Ok(json!({}))
    }

    pub(crate) fn v2_get_template(&mut self, r: &In<'_>) -> Result<Value, ApiError> {
        let name = r.s("TemplateName");
        let t = self
            .template(r.region(), name)
            .ok_or_else(|| no_template(Api::V2, name))?;
        Ok(json!({
            "TemplateName": t.name,
            "TemplateContent": {"Subject": t.subject, "Text": t.text, "Html": t.html},
            "Tags": aws_wire::tags::list(&t.tags),
        }))
    }

    pub(crate) fn v2_list_templates(&mut self, r: &In<'_>) -> Result<Value, ApiError> {
        check_size(r.int("PageSize"), 100, |_| {
            "The page size must be between 1 and 100".to_owned()
        })?;
        self.list_templates(Api::V2, r, r.int("PageSize"))
    }

    pub(crate) fn v2_test_render(&mut self, r: &In<'_>) -> Result<Value, ApiError> {
        self.test_render(Api::V2, r)
    }
}
