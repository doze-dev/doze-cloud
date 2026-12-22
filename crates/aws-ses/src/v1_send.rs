//! v1's four sends, read into one [`Outgoing`] each: `SendEmail`, `SendRawEmail`, `SendTemplatedEmail`,
//! `SendBulkTemplatedEmail`.

use aws_wire::ApiError;
use aws_wire::input::In;
use serde_json::{Value, json};

use crate::api::Api;
use crate::core::Core;
use crate::mime::Simple;
use crate::send::{Body, Outgoing};
use crate::templates::{data_of, no_template, render_parts};

/// `{"ToAddresses": [...], "CcAddresses": [...], "BccAddresses": [...]}` into the send.
pub(crate) fn destination(out: &mut Outgoing, d: Option<In<'_>>) {
    let list = |k: &str| d.map(|d| d.strings(k)).unwrap_or_default();
    out.to = list("ToAddresses");
    out.cc = list("CcAddresses");
    out.bcc = list("BccAddresses");
}

/// Message tags (`[{"Name": .., "Value": ..}]`) in order.
pub(crate) fn message_tags(r: &In<'_>, member: &str) -> Vec<(String, String)> {
    r.key_values(member, "Name", "Value")
        .into_iter()
        .collect::<std::collections::BTreeMap<_, _>>()
        .into_iter()
        .collect()
}

/// `TemplateData` laid over `DefaultTemplateData` (a bulk entry's own values win).
pub(crate) fn merged(default: &Value, own: &Value) -> Value {
    match (default, own) {
        (Value::Object(d), Value::Object(o)) => {
            let mut m = d.clone();
            for (k, v) in o {
                m.insert(k.clone(), v.clone());
            }
            Value::Object(m)
        }
        (d, Value::Null) => d.clone(),
        (_, o) => o.clone(),
    }
}

impl Core {
    /// The common members of every v1 send.
    fn v1_outgoing(r: &In<'_>, op: &'static str, body: Body) -> Outgoing {
        let mut out = Outgoing::new(Api::V1, op, body);
        out.source = r.s("Source").to_owned();
        out.reply_to = r.strings("ReplyToAddresses");
        out.set = r.opt("ConfigurationSetName").map(str::to_owned);
        out.tags = message_tags(r, "Tags");
        destination(&mut out, r.get("Destination"));
        out
    }

    pub(crate) fn v1_send_email(&mut self, r: &In<'_>) -> Result<Value, ApiError> {
        let m = r.get("Message");
        let data = |p: &str| {
            m.and_then(|m| m.pointer(p))
                .and_then(|v| v.as_str())
                .map(str::to_owned)
        };
        let simple = Simple {
            subject: data("/Subject/Data").unwrap_or_default(),
            text: data("/Body/Text/Data"),
            html: data("/Body/Html/Data"),
            ..Simple::default()
        };
        let out = Self::v1_outgoing(r, "SendEmail", Body::Simple(simple));
        let id = self.send(r.caller(), out)?;
        Ok(json!({"MessageId": id}))
    }

    pub(crate) fn v1_send_raw(&mut self, r: &In<'_>) -> Result<Value, ApiError> {
        // The gateway decoded RawMessage.Data from base64.
        let raw = r
            .pointer("/RawMessage/Data")
            .and_then(|d| d.as_bytes())
            .map(<[u8]>::to_vec)
            .unwrap_or_default();
        let mut out = Self::v1_outgoing(r, "SendRawEmail", Body::Raw(raw));
        out.to = r.strings("Destinations");
        let id = self.send(r.caller(), out)?;
        Ok(json!({"MessageId": id}))
    }

    /// A templated send's body: the rendered parts, or the failure SES reports by event rather than by error.
    pub(crate) fn templated(
        &self,
        api: Api,
        region: &str,
        name: &str,
        data: &str,
    ) -> Result<Body, ApiError> {
        let t = self
            .template(region, name)
            .ok_or_else(|| no_template(api, name))?;
        let data = data_of(api, data)?;
        Ok(templated_body(t, &data))
    }

    pub(crate) fn v1_send_templated(&mut self, r: &In<'_>) -> Result<Value, ApiError> {
        let name = template_name(r.s("Template"), r.opt("TemplateArn"));
        let body = self.templated(Api::V1, r.region(), &name, r.s("TemplateData"))?;
        let mut out = Self::v1_outgoing(r, "SendTemplatedEmail", body);
        out.template = Some(name);
        let id = self.send(r.caller(), out)?;
        Ok(json!({"MessageId": id}))
    }

    pub(crate) fn v1_send_bulk(&mut self, r: &In<'_>) -> Result<Value, ApiError> {
        let name = template_name(r.s("Template"), r.opt("TemplateArn"));
        let t = self
            .template(r.region(), &name)
            .cloned()
            .ok_or_else(|| no_template(Api::V1, &name))?;
        // Data that is not JSON fails the destination it is for (every one, when it is the default data), not the call: the
        // model gives this operation no rendering error, and each destination a status of its own. No recording holds the
        // case; the status is the one of the model's list that fits.
        let default = data_of(Api::V1, r.s("DefaultTemplateData"));
        let defaults = message_tags(r, "DefaultTags");
        let mut status = Vec::new();
        for e in &r.list("Destinations") {
            let data = default.clone().and_then(|default| {
                let own = data_of(Api::V1, e.s("ReplacementTemplateData"))?;
                Ok(merged(&default, &own))
            });
            let sent = data.and_then(|data| {
                let mut out =
                    Self::v1_outgoing(r, "SendBulkTemplatedEmail", templated_body(&t, &data));
                destination(&mut out, e.get("Destination"));
                out.template = Some(name.clone());
                out.tags = merged_tags(&defaults, &message_tags(e, "ReplacementTags"));
                self.send(r.caller(), out)
            });
            status.push(match sent {
                Ok(id) => json!({"Status": "Success", "MessageId": id}),
                Err(err) => json!({"Status": bulk_status(&err, Api::V1), "Error": err.message}),
            });
        }
        Ok(json!({"Status": status}))
    }
}

/// A rendered template as a send's body.
pub(crate) fn templated_body(t: &crate::model::Template, data: &Value) -> Body {
    match render_parts(t, data) {
        Ok((subject, text, html)) => Body::Simple(Simple {
            subject,
            text,
            html,
            ..Simple::default()
        }),
        Err(e) => Body::Failed {
            template: t.name.clone(),
            error: e.to_string(),
        },
    }
}

/// The template a send names, by name or by the last part of its ARN.
pub(crate) fn template_name(name: &str, arn: Option<&str>) -> String {
    if !name.is_empty() {
        return name.to_owned();
    }
    arn.and_then(|a| a.rsplit('/').next())
        .unwrap_or_default()
        .to_owned()
}

/// Default tags with an entry's own laid over them.
pub(crate) fn merged_tags(
    defaults: &[(String, String)],
    own: &[(String, String)],
) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = defaults
        .iter()
        .filter(|(k, _)| !own.iter().any(|(o, _)| o == k))
        .cloned()
        .collect();
    out.extend(own.iter().cloned());
    out
}

/// A bulk entry's status for the error it met, in the API's spelling.
pub(crate) fn bulk_status(err: &ApiError, api: Api) -> &'static str {
    let code = err.shape.as_deref().unwrap_or(&err.code);
    let (v1, v2) = match code {
        "MessageRejected" => ("MessageRejected", "MESSAGE_REJECTED"),
        "ConfigurationSetDoesNotExistException" | "NotFoundException" => (
            "ConfigurationSetDoesNotExist",
            "CONFIGURATION_SET_NOT_FOUND",
        ),
        "AccountSendingPausedException" => ("AccountSendingPaused", "ACCOUNT_SENDING_PAUSED"),
        "ConfigurationSetSendingPausedException" | "SendingPausedException" => (
            "ConfigurationSetSendingPaused",
            "CONFIGURATION_SET_SENDING_PAUSED",
        ),
        "Throttling" | "LimitExceededException" => {
            ("AccountDailyQuotaExceeded", "ACCOUNT_DAILY_QUOTA_EXCEEDED")
        }
        "InvalidParameterValue" | "BadRequestException" | "InvalidRenderingParameterException" => {
            ("InvalidParameterValue", "INVALID_PARAMETER")
        }
        _ => ("Failed", "FAILED"),
    };
    if api == Api::V1 { v1 } else { v2 }
}
