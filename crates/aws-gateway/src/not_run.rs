//! A request signed for an AWS service this build does not run. AWS has the service, so the request is a real one an SDK
//! made: it is answered 501 `NotImplemented` in that service's own protocol, with `X-Doze-Not-Built: service`, naming the
//! service and, when the request says it (`X-Amz-Target`, `Action=`, a CBOR path), the operation. An SDK then reports a
//! service that is not there, not credentials that are wrong (the `UnrecognizedClientException` this used to be is how an
//! SDK says a key is bad). A signing name no AWS service has keeps its 400.
//!
//! The services are a generated table of names only (`known.rs`, from `models/aws-services.tsv` by `cargo xtask codegen`):
//! no operations, no shapes. It is one static string, a line a service, read only on this path: it costs no memory until a
//! request for a service this build does not run comes.

use http::request::Parts;
use http::{HeaderValue, Response, StatusCode, header};
use hyper::body::Incoming;

use aws_wire::{ApiError, RequestId};

#[rustfmt::skip]
mod known;

/// The header that marks the answer, and its value: the whole service is not run (an operation of a service that is run says
/// `1`).
pub const HEADER: &str = "x-doze-not-built";
/// [`HEADER`]'s value for a service this build does not run.
pub const SERVICE: &str = "service";

/// The most bytes of a query body read to find its `Action`.
const MOST_FORM: usize = 64 * 1024;

/// A protocol an AWS service answers in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Wire {
    /// `awsJson1_0`.
    Json10,
    /// `awsJson1_1`.
    Json11,
    /// `awsQuery`.
    Query,
    /// `ec2Query`.
    Ec2,
    /// `restJson1`.
    RestJson,
    /// `restXml`.
    RestXml,
    /// `smithy.protocols#rpcv2Cbor`.
    Cbor,
}

impl Wire {
    fn of(letter: char) -> Option<Self> {
        Some(match letter {
            '0' => Self::Json10,
            '1' => Self::Json11,
            'q' => Self::Query,
            'e' => Self::Ec2,
            'j' => Self::RestJson,
            'x' => Self::RestXml,
            'c' => Self::Cbor,
            _ => return None,
        })
    }
}

/// One AWS service, by the names a request to it carries.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Known {
    /// The name in a SigV4 credential scope (`cognito-idp`); several services can share one (`execute-api`).
    pub signing: &'static str,
    /// The first label of its endpoint (`cognito-idp`, `participant.connect`).
    pub prefix: &'static str,
    /// The protocols it answers in, a letter each ([`Known::wires`]), the one its SDKs prefer first.
    wires: &'static str,
    /// The `X-Amz-Target` prefix of its JSON protocol (`AWSCognitoIdentityProviderService`); empty for the others.
    pub target: &'static str,
    /// Its SDK id (`Cognito Identity Provider`).
    pub id: &'static str,
    /// Its full name (`Amazon Cognito Identity Provider`).
    pub title: &'static str,
}

impl Known {
    /// The protocols it answers in, the one its SDKs prefer first.
    pub fn wires(&self) -> impl Iterator<Item = Wire> + 'static {
        self.wires.chars().filter_map(Wire::of)
    }

    fn speaks(&self, wire: Wire) -> bool {
        self.wires().any(|w| w == wire)
    }

    fn of(line: &'static str) -> Option<Self> {
        let mut f = line.split('\t');
        Some(Self {
            signing: f.next()?,
            prefix: f.next()?,
            wires: f.next()?,
            target: f.next()?,
            id: f.next()?,
            title: f.next()?,
        })
    }
}

/// Every AWS service the table holds.
pub fn all() -> impl Iterator<Item = Known> {
    known::TABLE.lines().filter_map(Known::of)
}

/// The AWS service a request signed as `signing` is for; `None` when AWS has no service signed so. Of several signed alike,
/// the one its `X-Amz-Target` or its host names, else the one whose endpoint is the signing name, else the first.
#[must_use]
pub fn which(signing: &str, parts: &Parts) -> Option<Known> {
    let alike = || all().filter(move |k| k.signing == signing);
    let first = alike().next()?;
    if let Some((prefix, _)) = target(parts)
        && let Some(k) = alike().find(|k| !k.target.is_empty() && k.target == prefix)
    {
        return Some(k);
    }
    let host = parts
        .uri
        .host()
        .or_else(|| header_str(parts, header::HOST.as_str()))
        .unwrap_or_default();
    // Services at one address (RDS, Neptune and DocumentDB) cannot be told apart: it is the one the address is named for.
    let best = |fits: &dyn Fn(&Known) -> bool| {
        alike()
            .find(|k| fits(k) && k.id.eq_ignore_ascii_case(signing))
            .or_else(|| alike().find(|k| fits(k)))
    };
    best(&|k| {
        host.strip_prefix(k.prefix)
            .is_some_and(|rest| rest.starts_with('.'))
    })
    .or_else(|| best(&|k| k.prefix == signing))
    .or(Some(first))
}

/// The answer to a request signed for `signing`, which no service of this build is: a service AWS has is answered 501 in its own
/// protocol ([`answer`]), never with a word an SDK reads as a bad key; a name no AWS service has is a 400.
pub(crate) async fn refuse(
    id: &RequestId,
    parts: &Parts,
    body: Incoming,
    signing: &str,
) -> crate::pipeline::Fail {
    match which(signing, parts) {
        Some(known) => Box::new(answer(id, parts, body, known).await),
        None => crate::pipeline::early(
            id,
            parts,
            &ApiError::new(
                400,
                "UnrecognizedClientException",
                format!("No service is signed for as '{signing}'."),
            ),
        ),
    }
}

/// The answer to a request for `known`, which this build does not run. A query request's body is read (at most 64 KiB) for
/// its `Action`.
pub(crate) async fn answer(
    id: &RequestId,
    parts: &Parts,
    body: Incoming,
    known: Known,
) -> Response<Vec<u8>> {
    let wire = wire(&known, parts);
    let operation = match wire {
        Wire::Query | Wire::Ec2 => match action(parts) {
            Some(a) => Some(a),
            None => crate::head::read_body(body, MOST_FORM)
                .await
                .ok()
                .and_then(|b| form_action(&b)),
        },
        _ => operation(parts),
    };
    let message = match &operation {
        Some(op) => format!(
            "doze-cloud does not run {} ({}): {op} is not available.",
            known.title, known.prefix
        ),
        None => format!(
            "doze-cloud does not run {} ({}): none of its operations is available.",
            known.title, known.prefix
        ),
    };
    let err = ApiError::new(501, "NotImplemented", message);
    crate::observe::not_run(parts, known, operation.as_deref().unwrap_or_default());
    crate::observe::failed(parts, &err);
    render(
        wire,
        &known,
        id,
        parts.method == http::Method::HEAD,
        &err.message,
    )
}

/// The protocol to answer in: the one the request was made in, when the service speaks it; else the service's first.
fn wire(known: &Known, parts: &Parts) -> Wire {
    let ct = header_str(parts, header::CONTENT_TYPE.as_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    let first = known.wires().next().unwrap_or(Wire::RestJson);
    if header_str(parts, "smithy-protocol") == Some("rpc-v2-cbor") && known.speaks(Wire::Cbor) {
        return Wire::Cbor;
    }
    if ct.starts_with("application/x-amz-json-1.0")
        || ct.starts_with("application/x-amz-json-1.1")
        || target(parts).is_some()
    {
        // The version the service has, which is the one its SDKs send.
        return known
            .wires()
            .find(|w| matches!(w, Wire::Json10 | Wire::Json11))
            .unwrap_or(first);
    }
    if ct.starts_with("application/x-www-form-urlencoded") || action(parts).is_some() {
        return [Wire::Ec2, Wire::Query]
            .into_iter()
            .find(|w| known.speaks(*w))
            .unwrap_or(first);
    }
    known
        .wires()
        .find(|w| matches!(w, Wire::RestJson | Wire::RestXml))
        .unwrap_or(first)
}

fn header_str<'a>(parts: &'a Parts, name: &str) -> Option<&'a str> {
    parts.headers.get(name).and_then(|v| v.to_str().ok())
}

/// `X-Amz-Target`, as its prefix and its operation.
fn target(parts: &Parts) -> Option<(&str, &str)> {
    header_str(parts, "x-amz-target")?.split_once('.')
}

/// An operation name as a request may carry it: letters and digits only.
fn plain(op: &str) -> Option<String> {
    (!op.is_empty() && op.len() <= 128 && op.bytes().all(|b| b.is_ascii_alphanumeric()))
        .then(|| op.to_owned())
}

/// The operation a JSON or CBOR request names: its `X-Amz-Target`, or its path's `/service/<name>/operation/<op>`.
fn operation(parts: &Parts) -> Option<String> {
    if let Some((_, op)) = target(parts) {
        return plain(op);
    }
    let (_, op) = parts.uri.path().split_once("/operation/")?;
    plain(op)
}

/// `Action=` in the query string.
fn action(parts: &Parts) -> Option<String> {
    form_value(parts.uri.query()?.as_bytes())
}

/// `Action=` in a form body.
fn form_action(body: &[u8]) -> Option<String> {
    form_value(body)
}

fn form_value(form: &[u8]) -> Option<String> {
    form.split(|b| *b == b'&')
        .find_map(|pair| plain(std::str::from_utf8(pair.strip_prefix(b"Action=")?).ok()?))
}

/// The 501 in `wire`'s shape.
fn render(
    wire: Wire,
    known: &Known,
    id: &RequestId,
    head: bool,
    message: &str,
) -> Response<Vec<u8>> {
    let (content_type, body) = match wire {
        Wire::Json10 | Wire::Json11 => {
            let v = if wire == Wire::Json10 { "1.0" } else { "1.1" };
            let body = serde_json::json!({ "__type": "com.amazon.coral.service#NotImplemented", "message": message });
            (
                format!("application/x-amz-json-{v}"),
                body.to_string().into_bytes(),
            )
        }
        Wire::RestJson => (
            "application/json".to_owned(),
            serde_json::json!({ "message": message })
                .to_string()
                .into_bytes(),
        ),
        Wire::Cbor => ("application/cbor".to_owned(), cbor(message)),
        Wire::Query | Wire::Ec2 | Wire::RestXml => (
            "text/xml".to_owned(),
            xml(wire, known, id, message).into_bytes(),
        ),
    };
    let mut builder = Response::builder()
        .status(StatusCode::NOT_IMPLEMENTED)
        .header(header::CONTENT_TYPE, content_type)
        .header("x-amzn-RequestId", id.as_str())
        .header("x-amz-request-id", id.as_str())
        .header(HEADER, HeaderValue::from_static(SERVICE));
    if matches!(wire, Wire::Json10 | Wire::Json11 | Wire::RestJson) {
        builder = builder.header("x-amzn-ErrorType", "NotImplemented");
    }
    if wire == Wire::Cbor {
        builder = builder.header("smithy-protocol", "rpc-v2-cbor");
    }
    builder
        .body(if head { Vec::new() } else { body })
        .unwrap_or_default()
}

fn cbor(message: &str) -> Vec<u8> {
    let mut body = Vec::with_capacity(64 + message.len());
    aws_schema::cbor::map_header(&mut body, 2);
    aws_schema::cbor::text(&mut body, "__type");
    aws_schema::cbor::text(&mut body, "com.amazon.coral.service#NotImplemented");
    aws_schema::cbor::text(&mut body, "message");
    aws_schema::cbor::text(&mut body, message);
    body
}

/// The XML error of the query protocols and of REST XML: EC2's `<Response><Errors>`, S3's bare `<Error>`, the others'
/// `<ErrorResponse>`.
fn xml(wire: Wire, known: &Known, id: &RequestId, message: &str) -> String {
    let mut text = String::new();
    escape(&mut text, message);
    let error = format!("<Code>NotImplemented</Code><Message>{text}</Message>");
    let id = id.as_str();
    let body = match wire {
        Wire::Ec2 => format!(
            "<Response><Errors><Error>{error}</Error></Errors><RequestID>{id}</RequestID></Response>"
        ),
        Wire::RestXml if known.signing == "s3" => {
            format!("<Error>{error}<RequestId>{id}</RequestId></Error>")
        }
        _ => format!(
            "<ErrorResponse><Error><Type>Receiver</Type>{error}</Error><RequestId>{id}</RequestId></ErrorResponse>"
        ),
    };
    format!("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n{body}")
}

fn escape(out: &mut String, s: &str) {
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            c => out.push(c),
        }
    }
}

#[cfg(test)]
mod tests;
