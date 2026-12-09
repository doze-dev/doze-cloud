//! An `AWS` integration by path to a service that speaks a REST protocol: S3's `arn:aws:apigateway:<region>:s3:path/<bucket>/<key>`,
//! and the same form for the other REST services doze-cloud runs. API Gateway sends the integration's `httpMethod` to that path of
//! the service's endpoint, with the mapped querystring, headers and body; here the service's own router reads the same request (its
//! model's `@http` bindings pick the operation and its members), it is called over the peer bus, and its answer is written as the
//! service writes it: S3's XML, a restJson service's JSON, an object's bytes. A service that speaks no REST protocol is refused
//! with the form to use instead (`action/<Operation>`); so is a path no operation of the service answers.
//!
//! Not done: a body that is not UTF-8 reaches the integration response as text, with invalid bytes replaced, as `contentHandling`
//! is not applied to AWS integrations here.

use std::future::poll_fn;

use aws_schema::meta::Protocol;
use aws_schema::tables::Tables;
use aws_wire::rest::response::{self, Rendered};
use aws_wire::rest::{RestReply, jsonout, request, route::Router};
use bytes::Bytes;
use serde_json::{Map, Value, json};

use super::custom::Backend;
use super::{Found, mapping};
use crate::Inner;

/// The largest answer read (API Gateway's own limit is 10 MB).
const MAX_ANSWER: usize = 10 * 1024 * 1024;

/// The request API Gateway would send to the service's endpoint.
pub(crate) struct Http<'a> {
    pub(crate) method: &'a str,
    /// After `path/`, with its querystring, if any.
    pub(crate) path: &'a str,
    pub(crate) headers: Vec<(String, String)>,
    pub(crate) body: &'a str,
}

/// Calls `service` at `h`'s path; the answer as the service writes it.
pub(crate) async fn call(
    inner: &Inner,
    found: &Found,
    region: &str,
    service: &str,
    h: Http<'_>,
) -> Result<Backend, String> {
    let peers = inner.peers.as_ref().ok_or("no peer bus")?;
    let (Some(tables), Some(meta)) = (peers.tables_of(service), peers.meta_of(service)) else {
        return Err(format!("{service} is not a service doze-cloud runs"));
    };
    let xml = meta.speaks(Protocol::RestXml);
    if !xml && !meta.speaks(Protocol::RestJson1) {
        return Err(format!(
            "{service} speaks no REST protocol: an AWS integration to it names an action (arn:aws:apigateway:<region>:{service}:action/<Operation>)"
        ));
    }
    let (path, raw_query) = h.path.split_once('?').unwrap_or((h.path, ""));
    let query = mapping::query_pairs(raw_query);
    let headers = header_map(&h.headers);
    let path = format!("/{}", path.trim_start_matches('/'));
    let matched = Router::new(tables)
        .find(h.method, &path, &query, |name| headers.contains_key(name))
        .ok_or_else(|| format!("no operation of {service} answers {} {path}", h.method))?;
    let op = tables
        .op(matched.op)
        .ok_or("the operation is not in the model")?;
    let parts = request::Parts {
        labels: &matched.labels,
        query: &query,
        headers: &headers,
        body: if xml { h.body.as_bytes() } else { &[] },
    };
    let mut input = match op.input {
        Some(shape) => request::to_json(tables, shape, &parts)
            .map_err(|_| format!("the body sent to {service} is not XML"))?,
        None => Value::Object(Map::new()),
    };
    if !xml && let Ok(Value::Object(members)) = serde_json::from_str::<Value>(h.body) {
        for (k, v) in members {
            if let Some(o) = input.as_object_mut() {
                o.entry(k).or_insert(v);
            }
        }
    }
    let caller = super::aws::caller(found, region);
    let payload = Bytes::from(h.body.to_owned());
    let answer = peers
        .call_rest_with_body("apigateway", &caller, (service, op.name), &input, payload)
        .await;
    let head = h.method.eq_ignore_ascii_case("HEAD");
    let r = match answer {
        Ok(reply) => written(tables, meta.xml_namespace, matched.op, xml, reply).await?,
        Err(e) => refused(&e, xml, head),
    };
    Ok(Backend {
        selector: r.status.to_string(),
        headers: r.headers,
        body: String::from_utf8_lossy(&r.body).into_owned(),
    })
}

fn header_map(pairs: &[(String, String)]) -> http::HeaderMap {
    let mut headers = http::HeaderMap::new();
    for (k, v) in pairs {
        if let (Ok(k), Ok(v)) = (
            http::HeaderName::from_bytes(k.to_ascii_lowercase().as_bytes()),
            http::HeaderValue::from_str(v),
        ) {
            headers.append(k, v);
        }
    }
    headers
}

/// The service's refusal, as its protocol writes one.
fn refused(e: &aws_wire::ApiError, xml: bool, head: bool) -> Rendered {
    if xml {
        return response::error(e, &aws_wire::RequestId::new(), head);
    }
    Rendered {
        status: e.status,
        headers: vec![
            ("Content-Type".into(), "application/json".into()),
            ("x-amzn-ErrorType".into(), e.code.to_string()),
        ],
        body: json!({"message": e.message}).to_string().into_bytes(),
        streams: false,
    }
}

/// The service's answer written as its protocol writes it, a streamed payload read whole.
async fn written(
    tables: &Tables,
    namespace: Option<&str>,
    op: u32,
    xml: bool,
    mut reply: RestReply,
) -> Result<Rendered, String> {
    let whole = reply.take_whole();
    let mut r = if xml {
        response::render(tables, namespace, op, &reply.json, reply.status)
    } else {
        jsonout::render_with(tables, op, &reply.json, reply.status, whole.clone())
    };
    if let Some(mut stream) = reply.body.take() {
        let mut body = Vec::new();
        while let Some(chunk) = poll_fn(|cx| stream.as_mut().poll_next(cx)).await {
            let chunk = chunk.map_err(|e| format!("the answer could not be read: {e}"))?;
            body.extend_from_slice(&chunk);
            if body.len() > MAX_ANSWER {
                return Err("the answer is larger than 10 MB".into());
            }
        }
        r.body = body;
    } else if r.streams
        && let Some(w) = whole
    {
        r.body = w.to_vec();
    }
    if xml
        && !r.body.is_empty()
        && !r
            .headers
            .iter()
            .any(|(k, _)| k.eq_ignore_ascii_case("content-type"))
    {
        r.headers
            .push(("Content-Type".into(), "application/xml".into()));
    }
    Ok(r)
}
