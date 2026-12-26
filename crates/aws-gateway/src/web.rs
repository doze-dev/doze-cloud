//! Addresses a service owns that are not signed API calls (a Lambda function URL): asked before the gateway looks for a signature.
//! A service that asks has the signature on such a request checked first (`websig.rs`).

use aws_wire::service::{BoxFuture, Socket, Upgrade, Web, WebReply, WebRequest, WebSignature};
use aws_wire::{ApiError, RequestId};
use http::request::Parts;
use http::{HeaderValue, Response, header};
use hyper::body::Incoming;
use hyper_util::rt::TokioIo;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use crate::body::RespBody;
use crate::pipeline::{Shared, endpoint_of, read_body};

/// Answers the request if a service owns its host and path; otherwise gives the body back untouched. A request to upgrade the
/// connection (`Upgrade: websocket`) is offered to the service, which may take the connection over.
pub(crate) async fn serve(
    shared: &Shared,
    id: &RequestId,
    parts: &mut Parts,
    body: Incoming,
) -> Result<Response<RespBody>, Incoming> {
    let wants_upgrade = parts
        .headers
        .get(header::UPGRADE)
        .and_then(|u| u.to_str().ok())
        .is_some_and(|u| u.eq_ignore_ascii_case("websocket"));
    if wants_upgrade {
        return upgrade(shared, id, parts, body).await;
    }
    let host = parts
        .headers
        .get(header::HOST)
        .and_then(|h| h.to_str().ok())
        .unwrap_or_default();
    let path = parts.uri.path();
    // A browser's CORS preflight no service owns by address goes to the one that answers preflights (S3).
    let preflight = || {
        (parts.method == http::Method::OPTIONS)
            .then(|| shared.webs().find(|w| w.owns_preflight(host, path)))
            .flatten()
    };
    let Some(web) = shared
        .webs()
        .find(|w| w.owns(host, path))
        .or_else(preflight)
    else {
        return Err(body);
    };
    if web.streams_body(host, path) {
        return Ok(streamed(shared, id, parts, body, web).await);
    }
    let bytes = match read_body(body, shared.max_body_bytes()).await {
        Ok(bytes) => bytes,
        Err(e) => return Ok(failure(id, &e)),
    };
    let signature = match web.signing_name(host, path) {
        Some(name) => crate::websig::signature_of(shared, parts, name, &bytes).await,
        None => WebSignature::Unsigned,
    };
    let mut request = request_of(parts, host, bytes);
    request.signature = signature;
    if !web.owns(host, path) {
        // A preflight: the bucket may be in the host, and only the gateway knows its own names.
        (request.path, request.host) = crate::s3host::target(&shared.config.names, parts);
    }
    if let Some(refused) = guarded(shared, web, &request) {
        return Ok(reply(id, refused));
    }
    Ok(reply(id, web.serve(request).await))
}

/// A request whose body the service reads as it arrives, never held whole (a registry's blob upload), and whose answer may stream.
async fn streamed(
    shared: &Shared,
    id: &RequestId,
    parts: &Parts,
    body: Incoming,
    web: &dyn Web,
) -> Response<RespBody> {
    let host = parts
        .headers
        .get(header::HOST)
        .and_then(|h| h.to_str().ok())
        .unwrap_or_default();
    let request = request_of(parts, host, bytes::Bytes::new());
    if let Some(refused) = guarded(shared, web, &request) {
        return reply(id, refused);
    }
    let length = parts
        .headers
        .get(header::CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.trim().parse().ok());
    let upload = crate::upload::upload(body, crate::upload::Framing::Plain, length, None);
    let answer = web.serve_stream(request, upload).await;
    let mut builder = Response::builder().status(answer.status);
    for (k, v) in &answer.headers {
        if let (Ok(name), Ok(value)) = (
            header::HeaderName::from_bytes(k.as_bytes()),
            HeaderValue::from_str(v),
        ) {
            builder = builder.header(name, value);
        }
    }
    let body = answer
        .body
        .map_or_else(|| RespBody::whole(Vec::new()), RespBody::Stream);
    builder
        .header("x-amzn-RequestId", id.as_str())
        .body(body)
        .unwrap_or_else(|_| Response::new(RespBody::whole(Vec::new())))
}

/// The refusal of a request to one of doze's own addresses that does not pass the guard. Every one is guarded, whichever service has
/// it, but those the service says are open: a new address needs no line anywhere to be refused to a stranger.
fn guarded(shared: &Shared, web: &dyn Web, request: &WebRequest) -> Option<WebReply> {
    (request.path.starts_with(aws_wire::local::PREFIX) && !web.open(&request.path))
        .then(|| aws_wire::local::guard(request, shared.local_key()))
        .flatten()
}

fn request_of(parts: &Parts, host: &str, body: bytes::Bytes) -> WebRequest {
    WebRequest {
        method: parts.method.as_str().to_owned(),
        host: host.to_owned(),
        path: parts.uri.path().to_owned(),
        query: parts.uri.query().unwrap_or_default().to_owned(),
        headers: parts
            .headers
            .iter()
            .filter_map(|(k, v)| Some((k.as_str().to_owned(), v.to_str().ok()?.to_owned())))
            .collect(),
        body,
        endpoint: endpoint_of(parts),
        signature: WebSignature::Unsigned,
    }
}

/// An `Upgrade: websocket` request: the service that owns the address answers it, and if it takes the connection the session runs in
/// a tracked task once hyper hands the connection over (after the `101` is written).
async fn upgrade(
    shared: &Shared,
    id: &RequestId,
    parts: &mut Parts,
    body: Incoming,
) -> Result<Response<RespBody>, Incoming> {
    let host = parts
        .headers
        .get(header::HOST)
        .and_then(|h| h.to_str().ok())
        .unwrap_or_default()
        .to_owned();
    let Some(web) = shared.webs().find(|w| w.owns(&host, parts.uri.path())) else {
        return Err(body);
    };
    drop(body);
    let on_upgrade = parts.extensions.remove::<hyper::upgrade::OnUpgrade>();
    let request = request_of(parts, &host, bytes::Bytes::new());
    if let Some(refused) = guarded(shared, web, &request) {
        return Ok(reply(id, refused));
    }
    match web.upgrade(request).await {
        Upgrade::Refused(r) => Ok(reply(id, r)),
        Upgrade::Accepted { headers, session } => {
            if let Some(on) = on_upgrade {
                shared.tasks().spawn(async move {
                    if let Ok(upgraded) = on.await {
                        session(Box::new(Conn(TokioIo::new(upgraded)))).await;
                    }
                });
            }
            Ok(reply(
                id,
                WebReply {
                    status: 101,
                    headers,
                    body: bytes::Bytes::new(),
                },
            ))
        }
    }
}

/// An upgraded connection, as a service reads and writes it.
struct Conn(TokioIo<hyper::upgrade::Upgraded>);

impl Socket for Conn {
    fn read<'a>(&'a mut self, buf: &'a mut [u8]) -> BoxFuture<'a, std::io::Result<usize>> {
        Box::pin(async move { self.0.read(buf).await })
    }

    fn write_all<'a>(&'a mut self, buf: &'a [u8]) -> BoxFuture<'a, std::io::Result<()>> {
        Box::pin(async move {
            self.0.write_all(buf).await?;
            self.0.flush().await
        })
    }
}

fn reply(id: &RequestId, r: WebReply) -> Response<RespBody> {
    let mut builder = Response::builder().status(r.status);
    for (k, v) in &r.headers {
        if let (Ok(name), Ok(value)) = (
            header::HeaderName::from_bytes(k.as_bytes()),
            HeaderValue::from_str(v),
        ) {
            builder = builder.header(name, value);
        }
    }
    builder
        .header("x-amzn-RequestId", id.as_str())
        .body(RespBody::whole(r.body.to_vec()))
        .unwrap_or_else(|_| Response::new(RespBody::whole(Vec::new())))
}

fn failure(id: &RequestId, e: &ApiError) -> Response<RespBody> {
    reply(
        id,
        WebReply {
            status: e.status,
            headers: vec![("content-type".to_owned(), "application/json".to_owned())],
            body: format!("{{\"Message\":{:?}}}", e.message).into(),
        },
    )
}
