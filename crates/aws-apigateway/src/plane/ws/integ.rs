//! A WebSocket route's `HTTP_PROXY`, `HTTP` and `AWS` integrations, as AWS's WebSocket APIs run them.
//!
//! - `HTTP_PROXY`: the message is the body of a request to `integrationUri` with `integrationMethod`, and the answer's body is what
//!   the route sends back.
//! - `HTTP` and `AWS`: the message is first mapped by the request template that the integration's `templateSelectionExpression`
//!   picks (`$default` when nothing else fits), or passed through as `passthroughBehavior` says. Then the endpoint or the service
//!   (`aws::by_uri`: an action, SQS's path, or a REST service's path) is called. Its answer is mapped by the integration response
//!   whose `integrationResponseKey` matches the status (`/4\d\d/`, or `$default`), through the template its own
//!   `templateSelectionExpression` picks.
//!
//! `requestParameters` map `integration.request.header.<name>` and `integration.request.querystring.<name>` from
//! `route.request.header.<name>`, `route.request.querystring.<name>`, `route.request.body.<path>`, `context.<name>`,
//! `stageVariables.<name>` or a quoted literal.

use std::time::Duration;

use bytes::Bytes;
use serde_json::{Map, Value, json};

use crate::Inner;
use crate::doc::{obj, plain, text};
use crate::plane::{Found, Route, client, lambda, mapping, vtl};

/// What a selection expression picks: a value of the message for `$request.body.<path>`, otherwise the expression itself
/// (`\$default` is `$default`).
fn selected(expr: &str, body: &str) -> String {
    let e = expr.trim().trim_start_matches('\\');
    let inner = e.strip_prefix("${").and_then(|x| x.strip_suffix('}'));
    let path = inner
        .map(|x| format!("${x}"))
        .unwrap_or_else(|| e.to_owned());
    match path.strip_prefix("$request.body") {
        Some(rest) => serde_json::from_str::<Value>(body)
            .ok()
            .and_then(|doc| mapping::jsonpath(&doc, &format!("${rest}")))
            .map(|v| plain(&v))
            .unwrap_or_default(),
        None => path,
    }
}

/// The template environment of a message: `$input` reads it, `$context` is the event's request context.
fn env(found: &Found, ev: &Value, body: &str) -> vtl::Env {
    let mut e = vtl::Env {
        input: vtl::Input {
            body: body.to_owned(),
            params: json!({
                "path": {},
                "querystring": ev.get("queryStringParameters").cloned().unwrap_or_else(|| json!({})),
                "header": ev.get("headers").cloned().unwrap_or_else(|| json!({})),
            }),
        },
        ..vtl::Env::default()
    };
    e.vars.insert(
        "context".into(),
        ev.get("requestContext").cloned().unwrap_or(Value::Null),
    );
    let vars = found
        .variables()
        .map_or(Value::Object(Map::new()), |m| Value::Object(m.clone()));
    e.vars.insert("stageVariables".into(), vars);
    e
}

/// A `requestParameters` source's value.
fn source(src: &str, found: &Found, ev: &Value, body: &str) -> Option<String> {
    let src = src.trim();
    if let Some(lit) = src.strip_prefix('\'').and_then(|s| s.strip_suffix('\'')) {
        return Some(lit.to_owned());
    }
    let member = |key: &str, name: &str| {
        ev.get(key)?
            .as_object()?
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| plain(v))
    };
    if let Some(name) = src.strip_prefix("route.request.header.") {
        return member("headers", name);
    }
    if let Some(name) = src.strip_prefix("route.request.querystring.") {
        return member("queryStringParameters", name);
    }
    if let Some(name) = src.strip_prefix("context.") {
        return member("requestContext", name);
    }
    if let Some(name) = src.strip_prefix("stageVariables.") {
        return found.variables()?.get(name).map(plain);
    }
    let path = src.strip_prefix("route.request.body.")?;
    let doc: Value = serde_json::from_str(body).ok()?;
    mapping::jsonpath(&doc, &format!("$.{path}")).map(|v| plain(&v))
}

/// Names and values, in order.
type Pairs = Vec<(String, String)>;

/// The headers and querystring the integration's `requestParameters` map.
fn parameters(found: &Found, route: &Route, ev: &Value, body: &str) -> (Pairs, Pairs) {
    let (mut headers, mut query) = (Vec::new(), Vec::new());
    for (k, src) in obj(&route.integration, "requestParameters")
        .into_iter()
        .flatten()
    {
        let Some(v) = src.as_str().and_then(|s| source(s, found, ev, body)) else {
            continue;
        };
        if let Some(h) = k.strip_prefix("integration.request.header.") {
            headers.push((h.to_owned(), v));
        } else if let Some(q) = k.strip_prefix("integration.request.querystring.") {
            query.push((q.to_owned(), v));
        }
    }
    (headers, query)
}

/// The message as the integration's request template maps it, or passed through.
fn request(found: &Found, route: &Route, ev: &Value, body: &str) -> Result<String, String> {
    let i = &route.integration;
    let templates = obj(i, "requestTemplates");
    let key = selected(
        text(i, "templateSelectionExpression").unwrap_or("$default"),
        body,
    );
    let template = templates
        .and_then(|t| t.get(&key).or_else(|| t.get("$default")))
        .and_then(Value::as_str);
    let Some(template) = template else {
        let behaviour = text(i, "passthroughBehavior").unwrap_or("WHEN_NO_MATCH");
        let none = templates.is_none_or(Map::is_empty);
        return match behaviour {
            "WHEN_NO_MATCH" => Ok(body.to_owned()),
            "WHEN_NO_TEMPLATES" if none => Ok(body.to_owned()),
            other => Err(format!(
                "no request template is selected by {key} and passthroughBehavior is {other}"
            )),
        };
    };
    vtl::render(template, &mut env(found, ev, body)).map_err(|e| e.0)
}

/// Whether an `integrationResponseKey` (`/2\d\d/`, a status, `$default`) fits `status`.
fn fits(key: &str, status: u16) -> bool {
    let s = status.to_string();
    match key.strip_prefix('/').and_then(|k| k.strip_suffix('/')) {
        Some(pattern) => {
            regex_lite::Regex::new(&format!("^(?:{pattern})$")).is_ok_and(|r| r.is_match(&s))
        }
        None => key == s,
    }
}

/// The backend's answer through the integration response that fits its status; as it came when none does.
fn response(found: &Found, route: &Route, ev: &Value, status: u16, answer: &str) -> (u16, String) {
    let all = route
        .integration_responses
        .as_ref()
        .and_then(Value::as_object);
    let key = |r: &&Value| {
        text(r, "integrationResponseKey")
            .unwrap_or_default()
            .to_owned()
    };
    let chosen = all.and_then(|m| {
        m.values()
            .find(|r| key(r) != "$default" && fits(&key(r), status))
            .or_else(|| m.values().find(|r| key(r) == "$default"))
    });
    let Some(r) = chosen else {
        return (status, answer.to_owned());
    };
    let pick = selected(
        text(r, "templateSelectionExpression").unwrap_or("$default"),
        answer,
    );
    let template = obj(r, "responseTemplates")
        .and_then(|t| t.get(&pick).or_else(|| t.get("$default")))
        .and_then(Value::as_str);
    let Some(template) = template else {
        return (status, answer.to_owned());
    };
    match vtl::render(template, &mut env(found, ev, answer)) {
        Ok(out) => (status, out),
        Err(why) => {
            tracing::warn!(
                "websocket {}: the response template cannot run: {}",
                found.api_id(),
                why.0
            );
            (500, String::new())
        }
    }
}

/// An `HTTP_PROXY` (`proxy`) or `HTTP` integration.
pub(super) async fn http(
    found: &Found,
    route: &Route,
    ev: &Value,
    body: &str,
    proxy: bool,
) -> (u16, String) {
    let i = &route.integration;
    let mapped = if proxy {
        Ok(body.to_owned())
    } else {
        request(found, route, ev, body)
    };
    let mapped = match mapped {
        Ok(m) => m,
        Err(why) => return failed(found, &why),
    };
    let (mut headers, query) = parameters(found, route, ev, body);
    if !headers
        .iter()
        .any(|(k, _)| k.eq_ignore_ascii_case("content-type"))
    {
        headers.push(("Content-Type".into(), "application/json".into()));
    }
    let mut url = lambda::fill_vars(
        text(i, "integrationUri").unwrap_or_default(),
        found.variables(),
    );
    mapping::with_query(&mut url, &query);
    let timeout = Duration::from_millis(
        i.get("timeoutInMillis")
            .and_then(Value::as_u64)
            .unwrap_or(29_000),
    );
    let method = text(i, "integrationMethod").unwrap_or("POST").to_owned();
    let out = client::Out {
        headers,
        body: Bytes::from(mapped),
        skip_verification: client::skips_verification(i),
        ..client::Out::new(method, url, timeout)
    };
    match client::call(&out).await {
        Ok(a) => {
            let answer = String::from_utf8_lossy(&a.body).into_owned();
            if proxy {
                (a.status, answer)
            } else {
                response(found, route, ev, a.status, &answer)
            }
        }
        Err(e) => failed(found, &e.to_string()),
    }
}

/// An `AWS` (non-proxy) integration.
pub(super) async fn aws(
    inner: &Inner,
    found: &Found,
    route: &Route,
    ev: &Value,
    body: &str,
) -> (u16, String) {
    let i = &route.integration;
    let mapped = match request(found, route, ev, body) {
        Ok(m) => m,
        Err(why) => return failed(found, &why),
    };
    let (headers, _) = parameters(found, route, ev, body);
    let uri = lambda::fill_vars(
        text(i, "integrationUri").unwrap_or_default(),
        found.variables(),
    );
    let method = text(i, "integrationMethod").unwrap_or("POST");
    match crate::plane::aws::by_uri(inner, found, &uri, method, headers, &mapped).await {
        Ok(b) => {
            let status = b.selector.parse().unwrap_or(200);
            response(found, route, ev, status, &b.body)
        }
        Err(why) => failed(found, &why),
    }
}

fn failed(found: &Found, why: &str) -> (u16, String) {
    tracing::warn!(
        "websocket {}: Execution failed due to configuration error: {why}",
        found.api_id()
    );
    (500, String::new())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selection_expressions_and_response_keys_are_read_as_aws_reads_them() {
        assert_eq!(selected("\\$default", "{}"), "$default");
        assert_eq!(selected("$request.body.action", r#"{"action":"go"}"#), "go");
        assert_eq!(selected("${request.body.a.b}", r#"{"a":{"b":"x"}}"#), "x");
        assert!(fits("/2\\d\\d/", 204));
        assert!(!fits("/2\\d\\d/", 404));
        assert!(fits("404", 404));
    }
}
