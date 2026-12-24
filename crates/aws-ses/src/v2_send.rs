//! v2's sends: `SendEmail` (simple, raw or templated content) and `SendBulkEmail`, read into one [`Outgoing`] each.

use aws_wire::ApiError;
use aws_wire::input::In;
use serde_json::{Value, json};

use crate::api::Api;
use crate::core::Core;
use crate::errors::invalid;
use crate::mime::{Attachment, Simple};
use crate::send::{Body, Outgoing};
use crate::templates::{data_of, no_template};
use crate::v1_send::{
    bulk_status, destination, merged, merged_tags, message_tags, template_name, templated_body,
};

/// The placeholder list management fills with the unsubscribe address.
const UNSUBSCRIBE: &str = "amazonSESUnsubscribeUrl";

/// `Headers` (`[{"Name": .., "Value": ..}]`) in order.
fn headers(v: Option<In<'_>>, member: &str) -> Vec<(String, String)> {
    v.map(|v| v.key_values(member, "Name", "Value"))
        .unwrap_or_default()
}

/// `Attachments`, their bytes decoded.
fn attachments(v: Option<In<'_>>) -> Vec<Attachment> {
    let list = v.map(|v| v.list("Attachments")).unwrap_or_default();
    list.iter()
        .map(|a| {
            let text = |k: &str| a.opt(k).map(str::to_owned);
            // The gateway decoded RawContent from base64.
            let data = a
                .bytes("RawContent")
                .map(<[u8]>::to_vec)
                .unwrap_or_default();
            Attachment {
                name: text("FileName").unwrap_or_default(),
                content_type: text("ContentType").unwrap_or_default(),
                data,
                inline: text("ContentDisposition").as_deref() == Some("INLINE"),
                content_id: text("ContentId"),
                description: text("ContentDescription"),
            }
        })
        .collect()
}

impl Core {
    /// The common members of both v2 sends.
    fn v2_outgoing(&self, r: &In<'_>, op: &'static str, body: Body) -> Outgoing {
        let mut out = Outgoing::new(Api::V2, op, body);
        let from = r.opt("FromEmailAddress").map(str::to_owned);
        let by_arn = r
            .opt("FromEmailAddressIdentityArn")
            .and_then(|a| a.rsplit('/').next())
            .map(str::to_owned);
        out.source = from.or(by_arn).unwrap_or_default();
        out.reply_to = r.strings("ReplyToAddresses");
        out.set = r.opt("ConfigurationSetName").map(str::to_owned);
        out.endpoint.clone_from(&r.caller().endpoint);
        out
    }

    pub(crate) fn v2_send_email(&mut self, r: &In<'_>) -> Result<Value, ApiError> {
        let content = r.get("Content");
        let list = r.get("ListManagementOptions").map(|l| {
            let s = |k: &str| l.opt(k).map(str::to_owned);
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
        out.tags = message_tags(r, "EmailTags");
        out.list.clone_from(&list);
        out.body = self.v2_body(r, content, &mut out)?;
        let id = self.send(r.caller(), out)?;
        Ok(json!({"MessageId": id}))
    }

    /// The content of a `SendEmail`: exactly one of `Simple`, `Raw` and `Template`.
    fn v2_body(
        &self,
        r: &In<'_>,
        content: Option<In<'_>>,
        out: &mut Outgoing,
    ) -> Result<Body, ApiError> {
        let unsubscribe = self.list_url(out);
        if let Some(s) = content.and_then(|c| c.get("Simple")) {
            let data = |p: &str| {
                s.pointer(p)
                    .and_then(|v| v.as_str())
                    .map(|t| fill(t, unsubscribe.as_deref()))
            };
            return Ok(Body::Simple(Simple {
                subject: data("/Subject/Data").unwrap_or_default(),
                text: data("/Body/Text/Data"),
                html: data("/Body/Html/Data"),
                headers: headers(Some(s), "Headers"),
                attachments: attachments(Some(s)),
            }));
        }
        // The gateway decoded Content.Raw.Data from base64.
        if let Some(raw) = content
            .and_then(|c| c.pointer("/Raw/Data"))
            .and_then(|d| d.as_bytes())
        {
            out.op = "SendEmail";
            return Ok(Body::Raw(raw.to_vec()));
        }
        let Some(t) = content.and_then(|c| c.get("Template")) else {
            return Err(invalid(
                Api::V2,
                "Content must hold Simple, Raw or Template.",
            ));
        };
        let mut data = data_of(Api::V2, t.s("TemplateData"))?;
        if let (Some(url), Some(o)) = (&unsubscribe, data.as_object_mut()) {
            o.insert(UNSUBSCRIBE.to_owned(), json!(url));
        }
        let mut body = self.template_content(r, Some(t), &data)?;
        if let Body::Simple(s) = &mut body {
            s.headers = headers(Some(t), "Headers");
            s.attachments = attachments(Some(t));
        }
        out.template = Some(template_name(t.s("TemplateName"), t.opt("TemplateArn")))
            .filter(|n| !n.is_empty())
            .or_else(|| Some("(inline)".to_owned()));
        Ok(body)
    }

    /// A template named, or given inline (`TemplateContent`), rendered with `data`.
    fn template_content(
        &self,
        r: &In<'_>,
        t: Option<In<'_>>,
        data: &Value,
    ) -> Result<Body, ApiError> {
        if let Some(c) = t.and_then(|t| t.get("TemplateContent")) {
            let part = |k: &str| c.opt(k).map(str::to_owned);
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
            t.map_or("", |t| t.s("TemplateName")),
            t.and_then(|t| t.opt("TemplateArn")),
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

    pub(crate) fn v2_send_bulk(&mut self, r: &In<'_>) -> Result<Value, ApiError> {
        let t = r.pointer("/DefaultContent/Template");
        let default = data_of(Api::V2, t.map_or("", |t| t.s("TemplateData")))?;
        let name = template_name(
            t.map_or("", |t| t.s("TemplateName")),
            t.and_then(|t| t.opt("TemplateArn")),
        );
        if t.and_then(|t| t.get("TemplateContent")).is_none()
            && self.template(r.region(), &name).is_none()
        {
            return Err(no_template(Api::V2, &name));
        }
        let tags = message_tags(r, "DefaultEmailTags");
        let entries = r.list("BulkEmailEntries");
        // Every entry's mail is made before the first is sent: data that is not JSON, or a template that cannot be read, fails
        // the call, and a call that fails has sent nothing. Whether AWS fails the call or the entry is not recorded, and the
        // model allows both (`BadRequestException` on the call, `INVALID_PARAMETER` on an entry).
        let mut bodies = Vec::with_capacity(entries.len());
        for e in &entries {
            let own =
                e.pointer("/ReplacementEmailContent/ReplacementTemplate/ReplacementTemplateData");
            let own = data_of(Api::V2, own.and_then(|o| o.as_str()).unwrap_or_default())?;
            bodies.push(self.template_content(r, t, &merged(&default, &own))?);
        }
        let mut results = Vec::new();
        for (e, mut body) in entries.iter().zip(bodies) {
            if let Body::Simple(s) = &mut body {
                s.headers = headers(t, "Headers");
                s.headers.extend(headers(Some(*e), "ReplacementHeaders"));
                s.attachments = attachments(t);
            }
            let mut out = self.v2_outgoing(r, "SendBulkEmail", body);
            destination(&mut out, e.get("Destination"));
            out.template = Some(name.clone()).filter(|n| !n.is_empty());
            out.tags = merged_tags(&tags, &message_tags(e, "ReplacementTags"));
            results.push(match self.send(r.caller(), out) {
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
