//! v2's sends: `SendEmail` (simple, raw or templated content) and `SendBulkEmail`, read into one [`Outgoing`] each.

use aws_wire::ApiError;
use serde_json::{Value, json};

use crate::core::Core;
use crate::mime::{Attachment, Simple};
use crate::req::{Api, Req, invalid};
use crate::send::{Body, Outgoing};
use crate::templates::{data_of, no_template};
use crate::v1_send::{
    bulk_status, destination, merged, merged_tags, message_tags, template_name, templated_body,
};

/// The placeholder list management fills with the unsubscribe address.
const UNSUBSCRIBE: &str = "amazonSESUnsubscribeUrl";

/// `Headers` (`[{"Name": .., "Value": ..}]`) in order.
fn headers(v: Option<&Value>) -> Vec<(String, String)> {
    let list = v.and_then(Value::as_array).map_or(&[][..], Vec::as_slice);
    list.iter()
        .map(|h| {
            let get = |k: &str| {
                h.get(k)
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned()
            };
            (get("Name"), get("Value"))
        })
        .collect()
}

/// `Attachments`, their bytes decoded.
fn attachments(v: Option<&Value>) -> Result<Vec<Attachment>, ApiError> {
    let list = v.and_then(Value::as_array).map_or(&[][..], Vec::as_slice);
    list.iter()
        .map(|a| {
            let text = |k: &str| a.get(k).and_then(Value::as_str).map(str::to_owned);
            let data = aws_core::base64::decode(&text("RawContent").unwrap_or_default())
                .ok_or_else(|| invalid(Api::V2, "An attachment's RawContent is not base64."))?;
            Ok(Attachment {
                name: text("FileName").unwrap_or_default(),
                content_type: text("ContentType").unwrap_or_default(),
                data,
                inline: text("ContentDisposition").as_deref() == Some("INLINE"),
                content_id: text("ContentId"),
                description: text("ContentDescription"),
            })
        })
        .collect()
}

impl Core {
    /// The common members of both v2 sends.
    fn v2_outgoing(&self, r: &Req<'_>, op: &'static str, body: Body) -> Outgoing {
        let mut out = Outgoing::new(Api::V2, op, body);
        let from = r.opt("FromEmailAddress").map(str::to_owned);
        let by_arn = r
            .opt("FromEmailAddressIdentityArn")
            .and_then(|a| a.rsplit('/').next())
            .map(str::to_owned);
        out.source = from.or(by_arn).unwrap_or_default();
        out.reply_to = r.strings("ReplyToAddresses");
        out.set = r.opt("ConfigurationSetName").map(str::to_owned);
        out.endpoint.clone_from(&r.call.caller.endpoint);
        out
    }

    pub(crate) fn v2_send_email(&mut self, r: &Req<'_>) -> Result<Value, ApiError> {
        let content = r.get("Content").cloned().unwrap_or(Value::Null);
        let list = r.get("ListManagementOptions").map(|l| {
            let s = |k: &str| l.get(k).and_then(Value::as_str).map(str::to_owned);
            (s("ContactListName").unwrap_or_default(), s("TopicName"))
        });
        let mut out = self.v2_outgoing(
            r,
            "SendEmail",
            Body::Failed {
                template: String::new(),
                error: String::new(),
            },
        );
        destination(&mut out, r.get("Destination"));
        out.tags = message_tags(r.get("EmailTags"));
        out.list.clone_from(&list);
        out.body = self.v2_body(r, &content, &mut out)?;
        let id = self.send(&r.call.caller, out)?;
        Ok(json!({"MessageId": id}))
    }

    /// The content of a `SendEmail`: exactly one of `Simple`, `Raw` and `Template`.
    fn v2_body(&self, r: &Req<'_>, content: &Value, out: &mut Outgoing) -> Result<Body, ApiError> {
        let unsubscribe = self.list_url(out);
        if let Some(s) = content.get("Simple") {
            let data = |p: &str| {
                s.pointer(p)
                    .and_then(Value::as_str)
                    .map(|t| fill(t, unsubscribe.as_deref()))
            };
            return Ok(Body::Simple(Simple {
                subject: data("/Subject/Data").unwrap_or_default(),
                text: data("/Body/Text/Data"),
                html: data("/Body/Html/Data"),
                headers: headers(s.get("Headers")),
                attachments: attachments(s.get("Attachments"))?,
            }));
        }
        if let Some(raw) = content.pointer("/Raw/Data").and_then(Value::as_str) {
            let bytes = aws_core::base64::decode(raw)
                .ok_or_else(|| invalid(Api::V2, "Content.Raw.Data is not base64."))?;
            out.op = "SendEmail";
            return Ok(Body::Raw(bytes));
        }
        let Some(t) = content.get("Template") else {
            return Err(invalid(
                Api::V2,
                "Content must hold Simple, Raw or Template.",
            ));
        };
        let text = |k: &str| t.get(k).and_then(Value::as_str).unwrap_or_default();
        let mut data = data_of(Api::V2, text("TemplateData"))?;
        if let (Some(url), Some(o)) = (&unsubscribe, data.as_object_mut()) {
            o.insert(UNSUBSCRIBE.to_owned(), json!(url));
        }
        let mut body = self.template_content(r, t, &data)?;
        if let Body::Simple(s) = &mut body {
            s.headers = headers(t.get("Headers"));
            s.attachments = attachments(t.get("Attachments"))?;
        }
        out.template = Some(template_name(
            text("TemplateName"),
            t.get("TemplateArn").and_then(Value::as_str),
        ))
        .filter(|n| !n.is_empty())
        .or_else(|| Some("(inline)".to_owned()));
        Ok(body)
    }

    /// A template named, or given inline (`TemplateContent`), rendered with `data`.
    fn template_content(&self, r: &Req<'_>, t: &Value, data: &Value) -> Result<Body, ApiError> {
        if let Some(c) = t.get("TemplateContent") {
            let part = |k: &str| c.get(k).and_then(Value::as_str).map(str::to_owned);
            let inline = crate::model::Template {
                name: "(inline)".to_owned(),
                subject: part("Subject"),
                text: part("Text"),
                html: part("Html"),
                ..crate::model::Template::default()
            };
            return Ok(templated_body(&inline, data));
        }
        let name = template_name(
            t.get("TemplateName")
                .and_then(Value::as_str)
                .unwrap_or_default(),
            t.get("TemplateArn").and_then(Value::as_str),
        );
        let tpl = self
            .template(r.region(), &name)
            .ok_or_else(|| no_template(Api::V2, &name))?;
        Ok(templated_body(tpl, data))
    }

    /// The unsubscribe address of a send with list management and one recipient.
    fn list_url(&self, out: &Outgoing) -> Option<String> {
        let (list, topic) = out.list.as_ref()?;
        let all = [out.to.as_slice(), &out.cc, &out.bcc].concat();
        let [one] = all.as_slice() else { return None };
        Some(crate::contacts::unsubscribe_url(
            &out.endpoint,
            list,
            topic.as_deref(),
            one,
        ))
    }

    pub(crate) fn v2_send_bulk(&mut self, r: &Req<'_>) -> Result<Value, ApiError> {
        let t =
            r.v.pointer("/DefaultContent/Template")
                .cloned()
                .unwrap_or(Value::Null);
        let default = data_of(
            Api::V2,
            t.get("TemplateData")
                .and_then(Value::as_str)
                .unwrap_or_default(),
        )?;
        let name = template_name(
            t.get("TemplateName")
                .and_then(Value::as_str)
                .unwrap_or_default(),
            t.get("TemplateArn").and_then(Value::as_str),
        );
        if t.get("TemplateContent").is_none() && self.template(r.region(), &name).is_none() {
            return Err(no_template(Api::V2, &name));
        }
        let tags = message_tags(r.get("DefaultEmailTags"));
        let entries = r
            .get("BulkEmailEntries")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let mut results = Vec::new();
        for e in &entries {
            let own =
                e.pointer("/ReplacementEmailContent/ReplacementTemplate/ReplacementTemplateData");
            let own = data_of(Api::V2, own.and_then(Value::as_str).unwrap_or_default())?;
            let mut body = self.template_content(r, &t, &merged(&default, &own))?;
            if let Body::Simple(s) = &mut body {
                s.headers = headers(t.get("Headers"));
                s.headers.extend(headers(e.get("ReplacementHeaders")));
                s.attachments = attachments(t.get("Attachments"))?;
            }
            let mut out = self.v2_outgoing(r, "SendBulkEmail", body);
            destination(&mut out, e.get("Destination"));
            out.template = Some(name.clone()).filter(|n| !n.is_empty());
            out.tags = merged_tags(&tags, &message_tags(e.get("ReplacementTags")));
            results.push(match self.send(&r.call.caller, out) {
                Ok(id) => json!({"Status": "SUCCESS", "MessageId": id}),
                Err(err) => json!({"Status": bulk_status(&err, Api::V2), "Error": err.message}),
            });
        }
        Ok(json!({"BulkEmailEntryResults": results}))
    }
}

/// `text` with the unsubscribe placeholder filled, when there is an address for it.
fn fill(text: &str, url: Option<&str>) -> String {
    match url {
        Some(u) => text.replace(&format!("{{{{{UNSUBSCRIBE}}}}}"), u),
        None => text.to_owned(),
    }
}
