//! IAM's local addresses (doze only, not AWS): `GET /_doze/iam/DozeAccessLog` (`?Reset=true` clears it),
//! `GET /_doze/iam/DozeGeneratePolicy?Principal=<arn>&ScopeToResources=true` (see `accesslog`) and
//! `GET /_doze/iam/DozePrincipals?AccessKeyIds=<id>,<id>` (the user each access key IAM issued belongs to: the console names a
//! caller by it) and `GET /_doze/iam/DozeDelegationRequest?DelegationRequestId=<id>` (a delegation request, where AWS's
//! `ConsoleDeepLink` would open the console: a browser is sent on to the request's page in the web console). IAM's own endpoint answers AWS's actions alone: an `Action` outside the model is AWS's `InvalidAction`.
//! Guarded by the gateway as every `/_doze/` address is.

use aws_peers::Mode;
use aws_wire::service::{BoxFuture, Web, WebReply, WebRequest};
use serde_json::{Value, json};

use crate::{Iam, Shared};

impl Shared {
    /// `/_doze/iam/DozeAccessLog` and `/_doze/iam/DozeGeneratePolicy`, with their parameters in the query string or, for a `POST`,
    /// a JSON object (`{"Principal": "...", "ScopeToResources": true}`). The gateway has already applied the local guard.
    fn doze(&self, request: &WebRequest) -> WebReply {
        let mut form = aws_wire::query::parse_form(&request.query);
        if let Ok(Value::Object(body)) = serde_json::from_slice::<Value>(&request.body) {
            form.extend(body.into_iter().map(|(k, v)| {
                let text = v.as_str().map_or_else(|| v.to_string(), str::to_owned);
                (k, text)
            }));
        }
        self.doze_action(request.path.trim_start_matches(DOZE_PATH), &form)
    }

    /// A doze-only action (`DozeAccessLog`, `DozeGeneratePolicy`), by its name and parameters. Served only at `/_doze/iam/<name>`:
    /// IAM's own endpoint answers AWS's actions alone.
    fn doze_action(
        &self,
        action: &str,
        form: &std::collections::BTreeMap<String, String>,
    ) -> WebReply {
        let yes = |k: &str| form.get(k).is_some_and(|v| v.eq_ignore_ascii_case("true"));
        let mode = match self.mode() {
            Mode::Off => "off",
            Mode::Soft => "soft",
            Mode::Enforce => "enforce",
        };
        let Ok(mut log) = self.log.lock() else {
            return web_reply(
                500,
                &json!({"Code": "InternalFailure", "Message": "The access log is unavailable."}),
            );
        };
        match action {
            "DozeAccessLog" => {
                if yes("Reset") {
                    *log = None;
                }
                let out = log.as_ref().map_or_else(
                    || json!({"Mode": mode, "Entries": [], "Evicted": 0}),
                    |l| l.entries(mode),
                );
                web_reply(200, &out)
            }
            "DozeGeneratePolicy" => {
                let principal = form.get("Principal").map(String::as_str);
                match log
                    .as_ref()
                    .and_then(|l| l.generate(principal, yes("ScopeToResources")))
                {
                    Some(out) => web_reply(200, &out),
                    None => {
                        let message = match (principal, mode) {
                            (_, "off") => "IAM is off, so nothing is recorded: run with --iam soft or enforce.".to_owned(),
                            (Some(p), _) => format!("No access has been recorded for principal {p}."),
                            (None, _) => "No access has been recorded yet.".to_owned(),
                        };
                        web_reply(404, &json!({"Code": "NoSuchEntity", "Message": message}))
                    }
                }
            }
            other => web_reply(
                404,
                &json!({"Code": "UnknownOperation", "Message": format!("doze has no IAM extension called {other:?}: there are DozeAccessLog, DozeGeneratePolicy, DozePrincipals and DozeDelegationRequest.")}),
            ),
        }
    }
}

/// The most keys one `DozePrincipals` question names: a page's worth of callers.
const MOST_KEYS: usize = 200;

impl Shared {
    /// `DozePrincipals`: of the comma-separated access key ids in `asked`, those IAM issued, each with its user. A key that does
    /// not look issued by IAM (`AKIA...`) is not looked up, so asking about `test` or the console's own key wakes nothing. A
    /// read: no last use is noted, nothing is logged or written.
    async fn principals(&self, asked: &str) -> Value {
        let keys: Vec<String> = asked
            .split(',')
            .map(str::trim)
            .filter(|k| k.starts_with("AKIA"))
            .take(MOST_KEYS)
            .map(str::to_owned)
            .collect();
        if keys.is_empty() {
            return json!({"Principals": []});
        }
        let owners = match self
            .driver
            .ask("", crate::core::Ask::Owners(keys.clone()))
            .await
            .map(|(_, a)| a)
        {
            Ok(crate::core::Answer::Owners(found)) => found,
            _ => Vec::new(),
        };
        let principals: Vec<Value> = keys
            .iter()
            .zip(owners)
            .filter_map(|(key, owner)| {
                let (name, arn) = owner?;
                Some(json!({"AccessKeyId": key, "UserName": name, "Arn": arn}))
            })
            .collect();
        json!({"Principals": principals})
    }
}

impl Shared {
    /// A browser that opens a delegation request's `ConsoleDeepLink` is sent to the request's page in the web console, as AWS's
    /// link opens AWS's console; a program (no `text/html` in its `Accept`) is answered the request as JSON. Without a console
    /// (`--no-console`, or a test) there is nowhere to send it, and the JSON is the answer.
    fn console_page(&self, request: &WebRequest, id: &str) -> Option<WebReply> {
        let browser = request
            .headers
            .iter()
            .any(|(k, v)| k == "accept" && v.contains("text/html"));
        let plain = !id.is_empty()
            && id
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
        if !browser || !plain {
            return None;
        }
        let console = self.peers.as_ref()?.console()?;
        Some(WebReply {
            status: 302,
            headers: vec![(
                "location".to_owned(),
                format!("{console}/resources/iam/delegation-requests/{id}"),
            )],
            body: Vec::<u8>::new().into(),
        })
    }
}

/// Where IAM's doze-only addresses live. `_` cannot begin a bucket name, so no S3 path-style address is taken.
const DOZE_PATH: &str = "/_doze/iam/";

fn web_reply(status: u16, body: &Value) -> WebReply {
    WebReply {
        status,
        headers: vec![("content-type".to_owned(), "application/json".to_owned())],
        body: body.to_string().into(),
    }
}

impl Web for Iam {
    fn owns(&self, _host: &str, path: &str) -> bool {
        path.starts_with(DOZE_PATH)
    }

    /// The access log names every principal and action seen: guarded as `/_doze/data` is.
    fn local(&self) -> bool {
        true
    }

    fn serve(&self, request: WebRequest) -> BoxFuture<'_, WebReply> {
        Box::pin(async move {
            if request.path.trim_start_matches(DOZE_PATH) == "DozePrincipals" {
                let form = aws_wire::query::parse_form(&request.query);
                let asked = form.get("AccessKeyIds").map_or("", String::as_str);
                return web_reply(200, &self.0.principals(asked).await);
            }
            if request.path.trim_start_matches(DOZE_PATH) == "DozeDelegationRequest" {
                let form = aws_wire::query::parse_form(&request.query);
                let id = form.get("DelegationRequestId").cloned().unwrap_or_default();
                if let Some(to) = self.0.console_page(&request, &id) {
                    return to;
                }
                return match self
                    .0
                    .driver
                    .ask("", crate::core::Ask::Delegation(id))
                    .await
                    .map(|(_, a)| a)
                {
                    Ok(crate::core::Answer::Json(Some(found))) => web_reply(200, &found),
                    _ => web_reply(
                        404,
                        &json!({"Code": "NoSuchEntity", "Message": "There is no such delegation request."}),
                    ),
                };
            }
            self.0.doze(&request)
        })
    }
}
