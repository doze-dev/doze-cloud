//! Answers of the data plane: the registry's, with the path form's prefix put back, and the plane's own refusals, written as the
//! distribution spec's error document.

use std::pin::Pin;

use aws_wire::ApiError;
use aws_wire::rest::{Upload, whole as whole_body};
use aws_wire::service::{BoxFuture, WebReply, WebStream};
use bytes::Bytes;
use doze_oci_registry::{Body, Response};
use serde_json::{Value, json};

use super::Target;

/// Every answer of the registry API carries it.
const VERSION: (&str, &str) = ("Docker-Distribution-API-Version", "registry/2.0");

/// An answer with a JSON body.
pub(crate) fn json_answer(status: u16, value: &Value, extra: Vec<(String, String)>) -> WebStream {
    let bytes = Bytes::from(value.to_string());
    let mut headers = vec![
        ("Content-Type".to_owned(), "application/json".to_owned()),
        ("Content-Length".to_owned(), bytes.len().to_string()),
        (VERSION.0.to_owned(), VERSION.1.to_owned()),
    ];
    headers.extend(extra);
    WebStream {
        status,
        headers,
        body: Some(whole_body(bytes)),
    }
}

/// The spec's error document for one error.
pub(crate) fn refusal(status: u16, code: &str, message: &str) -> WebStream {
    json_answer(
        status,
        &json!({"errors": [{"code": code, "message": message, "detail": {}}]}),
        Vec::new(),
    )
}

/// A refusal the actor gave, in the registry's words (its code is the API's: `NAME_UNKNOWN`, `TAG_INVALID`).
pub(crate) fn of_api(e: &ApiError) -> WebStream {
    let code = if e.status >= 500 { "UNKNOWN" } else { &*e.code };
    refusal(e.status, code, &e.message)
}

/// The registry's answer, as the client addressed it: `Location` and `Link` with the path form's prefix, the name in a tag list
/// the name the client used.
pub(crate) fn of_registry<F: doze_fs::fs::FsFile>(
    response: Response<F>,
    target: &Target,
) -> WebStream {
    let Response {
        status,
        headers,
        body,
    } = response;
    let mut out: Vec<(String, String)> = headers
        .iter()
        .map(|(k, v)| {
            let v = if k.eq_ignore_ascii_case("Location") || k.eq_ignore_ascii_case("Link") {
                prefixed(v, &target.prefix)
            } else {
                v.to_owned()
            };
            (k.to_owned(), v)
        })
        .collect();
    let body = match body {
        Body::Empty => None,
        Body::Blob(reader) => Some(super::body::outbound(reader)),
        Body::Bytes(bytes) => {
            let bytes = renamed(bytes, &target.prefix);
            out.retain(|(k, _)| !k.eq_ignore_ascii_case("Content-Length"));
            out.push(("Content-Length".to_owned(), bytes.len().to_string()));
            Some(whole_body(Bytes::from(bytes)))
        }
    };
    WebStream {
        status,
        headers: out,
        body,
    }
}

/// `/v2/<name>...` (in a header, maybe inside `<...>`) with the prefix after `/v2`.
fn prefixed(value: &str, prefix: &str) -> String {
    if prefix.is_empty() {
        return value.to_owned();
    }
    value.replacen("/v2/", &format!("/v2{prefix}/"), 1)
}

/// A tag list's `name` as the client named the repository.
fn renamed(bytes: Vec<u8>, prefix: &str) -> Vec<u8> {
    if prefix.is_empty() {
        return bytes;
    }
    let Ok(mut doc) = serde_json::from_slice::<Value>(&bytes) else {
        return bytes;
    };
    let Some(name) = doc.get("name").and_then(Value::as_str).map(str::to_owned) else {
        return bytes;
    };
    if doc.get("tags").is_none() {
        return bytes;
    }
    if let Some(o) = doc.as_object_mut() {
        o.insert(
            "name".into(),
            json!(format!("{}/{name}", prefix.trim_start_matches('/'))),
        );
    }
    doc.to_string().into_bytes()
}

/// A body held whole, handed over as one piece.
pub(crate) struct Whole(pub(crate) Option<Bytes>);

impl Upload for Whole {
    fn next(&mut self) -> BoxFuture<'_, Result<Option<Bytes>, ApiError>> {
        let piece = self.0.take().filter(|b| !b.is_empty());
        Box::pin(async move { Ok(piece) })
    }

    fn trailers(&self) -> Vec<(String, String)> {
        Vec::new()
    }

    fn length(&self) -> Option<u64> {
        self.0.as_ref().map(|b| b.len() as u64)
    }
}

/// A streamed answer read whole (the console's reads of small documents).
pub(crate) async fn whole(answer: WebStream) -> WebReply {
    let mut collected = Vec::new();
    if let Some(mut body) = answer.body {
        while let Some(Ok(piece)) =
            std::future::poll_fn(|cx| Pin::as_mut(&mut body).poll_next(cx)).await
        {
            collected.extend_from_slice(&piece);
        }
    }
    WebReply {
        status: answer.status,
        headers: answer.headers,
        body: Bytes::from(collected),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_path_form_gets_its_prefix_back() {
        assert_eq!(
            prefixed("/v2/app/blobs/uploads/x", "/1/us-east-1"),
            "/v2/1/us-east-1/app/blobs/uploads/x"
        );
        assert_eq!(
            prefixed("</v2/app/tags/list?n=1&last=a>; rel=\"next\"", "/1/r-1"),
            "</v2/1/r-1/app/tags/list?n=1&last=a>; rel=\"next\""
        );
        assert_eq!(prefixed("/v2/app", ""), "/v2/app");
        let doc = renamed(br#"{"name":"app","tags":["v1"]}"#.to_vec(), "/1/r-1");
        assert_eq!(
            serde_json::from_slice::<Value>(&doc).unwrap(),
            json!({"name": "1/r-1/app", "tags": ["v1"]})
        );
    }
}
