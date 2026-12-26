//! What the gateway and a service say to each other. No HTTP in it: a service is written against these types and is tested
//! without a socket.

use std::future::Future;
use std::pin::Pin;

use aws_schema::arena::Arena;
use aws_schema::json::Violation;
use aws_schema::meta::ServiceMeta;
use aws_schema::tables::{RangeRef, Tables};

use crate::{ApiError, RequestId};

/// The header that carries the ARN a service invokes for (`Invoke`'s `SourceArn`, doze's own; a function policy's
/// `AWS:SourceArn` condition is checked against it). Only a call between services sets it, over the bus: the gateway drops it from
/// every request from outside, so no plain HTTP caller can claim to come from a topic or a bucket.
pub const SOURCE_ARN_HEADER: &str = "x-doze-source-arn";

/// Who is calling.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Caller {
    /// The access key id on the request.
    pub access_key_id: String,
    /// The account the request is for.
    pub account_id: String,
    /// The region it was signed for.
    pub region: String,
    /// The scheme and host the caller used (`http://127.0.0.1:4566`): what a URL in an answer must begin with.
    pub endpoint: String,
    /// The AWS service acting for the caller, when one is (SSM encrypting a `SecureString` through KMS): `None` for a request that
    /// came in over the wire. It is what `kms:ViaService` would say.
    pub service: Option<String>,
    /// The session token the request carried (`X-Amz-Security-Token`), when it carried one.
    pub session_token: Option<String>,
}

impl Caller {
    /// The access key id of a request that carried no signature at all (S3 with `curl` or a browser, a website page, an SNS
    /// `SubscribeURL`): AWS's anonymous principal, which only a resource policy that grants `"Principal": "*"` lets in.
    pub const ANONYMOUS: &'static str = "anonymous";

    /// Whether the request carried no signature.
    #[must_use]
    pub fn is_anonymous(&self) -> bool {
        self.access_key_id == Self::ANONYMOUS
    }
}

/// One decoded request, owned, so it can cross to the task that owns the service.
#[derive(Debug)]
pub struct Call {
    /// The operation: an index into the service's tables.
    pub op: u32,
    /// The request id (the answer carries the same).
    pub id: RequestId,
    /// Who is calling.
    pub caller: Caller,
    /// The request body, which the arena's strings point into.
    pub body: String,
    /// The decoded tree.
    pub arena: Arena,
    /// The root node of the decoded input.
    pub root: u32,
}

impl Call {
    /// A call a service makes of itself from JSON it wrote (a `SubscribeURL` that confirms, a nested stack), decoded against the
    /// model as the gateway decodes a request, so its handlers read it through [`crate::input::In`] like any other. Its constraints
    /// are not held to: the handler checks what it reads, as it would for the caller that asked.
    ///
    /// # Errors
    /// JSON that does not fit the operation's input shape.
    pub fn of_json(
        tables: &'static Tables,
        op: u32,
        id: RequestId,
        caller: Caller,
        body: String,
    ) -> Result<Self, Violation> {
        let mut arena = Arena::new();
        let root = match tables.op(op).and_then(|o| o.input) {
            Some(shape) => aws_schema::json::decode_lenient(
                tables,
                &aws_schema::patterns::Patterns::new(tables),
                shape,
                &body,
                &mut arena,
            )?,
            None => aws_schema::arena::NIL,
        };
        Ok(Self {
            op,
            id,
            caller,
            body,
            arena,
            root,
        })
    }

    /// A second copy of the call, for a service that must ask again (a long poll re-asks until something arrives). The body
    /// and the tree are copied; a request is small.
    #[must_use]
    pub fn duplicate(&self) -> Self {
        Self {
            op: self.op,
            id: self.id.clone(),
            caller: self.caller.clone(),
            body: self.body.clone(),
            arena: self.arena.clone(),
            root: self.root,
        }
    }
}

/// An answer: a tree to encode as the operation's output shape.
#[derive(Debug)]
pub struct Output {
    /// The tree.
    pub arena: Arena,
    /// Its root node.
    pub root: u32,
}

/// What a call produces.
pub type Reply = Result<Output, ApiError>;

/// A boxed future, so a service can sit behind a trait object (one allocation per call).
pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// An unsigned HTTP request to an address a service owns.
#[derive(Debug)]
pub struct WebRequest {
    /// `GET`, `POST`...
    pub method: String,
    /// The `Host` header.
    pub host: String,
    /// The path as sent (still percent-encoded).
    pub path: String,
    /// The query string as sent, without the `?`.
    pub query: String,
    /// The headers, names lower-cased.
    pub headers: Vec<(String, String)>,
    /// The body.
    pub body: bytes::Bytes,
    /// The scheme and host the client used (`http://127.0.0.1:4566`).
    pub endpoint: String,
    /// What the gateway made of a SigV4 signature on the request, for a service that asks ([`Web::signing_name`]).
    pub signature: WebSignature,
}

/// What the gateway made of the signature on a request to an address a service owns (a function URL with `AuthType` `AWS_IAM`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum WebSignature {
    /// No signature at all, or the service did not ask.
    #[default]
    Unsigned,
    /// Signed for the service's signing name, in time. `verified` says the signature itself was checked with the secret; it is
    /// false only for a key the gateway does not know under `--auth trust`, whose signature is taken on trust like any API call's.
    Signed {
        /// The access key that signed.
        access_key_id: String,
        /// The session token the request carried.
        session_token: Option<String>,
        /// The region of the credential scope.
        region: String,
        /// Whether the signature was checked with the secret.
        verified: bool,
    },
    /// Signed, and wrongly (another service's scope, out of time, a key nobody issued, a signature that does not match): AWS's
    /// words for why.
    Refused(String),
}

/// The answer to a [`WebRequest`].
#[derive(Debug)]
pub struct WebReply {
    /// The status.
    pub status: u16,
    /// The headers.
    pub headers: Vec<(String, String)>,
    /// The body.
    pub body: bytes::Bytes,
}

/// The answer to a request whose body a service read as a stream ([`Web::serve_stream`]): its body streams too (a registry's
/// blob download), or is `None`.
pub struct WebStream {
    /// The status.
    pub status: u16,
    /// The headers. A `Content-Length` among them is sent as it is, also for a `HEAD`, whose body is never sent.
    pub headers: Vec<(String, String)>,
    /// The body.
    pub body: Option<crate::rest::Download>,
}

impl std::fmt::Debug for WebStream {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WebStream")
            .field("status", &self.status)
            .field("headers", &self.headers)
            .field("body", &self.body.is_some())
            .finish()
    }
}

/// A connection a service has taken over after an HTTP upgrade (a WebSocket): bytes in and out.
pub trait Socket: Send {
    /// Reads into `buf`; 0 at the end of the connection.
    fn read<'a>(&'a mut self, buf: &'a mut [u8]) -> BoxFuture<'a, std::io::Result<usize>>;

    /// Writes all of `buf`.
    fn write_all<'a>(&'a mut self, buf: &'a [u8]) -> BoxFuture<'a, std::io::Result<()>>;
}

/// What runs on an upgraded connection until it ends.
pub type Session = Box<dyn FnOnce(Box<dyn Socket>) -> BoxFuture<'static, ()> + Send>;

/// The answer to a request to upgrade the connection.
pub enum Upgrade {
    /// Not upgraded: the answer instead.
    Refused(WebReply),
    /// Upgraded: the `101 Switching Protocols` headers, and the session that takes the connection.
    Accepted {
        headers: Vec<(String, String)>,
        session: Session,
    },
}

impl std::fmt::Debug for Upgrade {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Refused(r) => f.debug_tuple("Refused").field(&r.status).finish(),
            Self::Accepted { headers, .. } => f
                .debug_struct("Accepted")
                .field("headers", headers)
                .finish_non_exhaustive(),
        }
    }
}

/// A service with addresses of its own that are not signed API calls (a Lambda function URL).
pub trait Web: Send + Sync {
    /// Whether a request to this host and path is the service's. Cheap and pure: it runs for every request that is not signed.
    fn owns(&self, host: &str, path: &str) -> bool;

    /// Whether an `OPTIONS` request to this host and path that no service [`owns`](Web::owns) is the service's: a browser's CORS
    /// preflight, which carries no signature (S3 answers those for its buckets). Asked only after `owns` said no for every service.
    fn owns_preflight(&self, _host: &str, _path: &str) -> bool {
        false
    }

    /// Whether `path`, one of doze's own under `/_doze/`, is answered to anybody. The default is no: the gateway answers such a
    /// request only if it passes [`crate::local::guard`] (no page from another origin, what a `POST` sends only as JSON, and under
    /// `--auth verify` the secret key). Yes is for what is public on AWS too and shows and changes nothing of the person's.
    fn open(&self, _path: &str) -> bool {
        false
    }

    /// The SigV4 signing name a signature on the service's addresses is checked for (`lambda` for function URLs). `None`, the
    /// default, leaves every request [`WebSignature::Unsigned`].
    fn signing_name(&self, _host: &str, _path: &str) -> Option<&'static str> {
        None
    }

    /// Answers the request.
    fn serve(&self, request: WebRequest) -> BoxFuture<'_, WebReply>;

    /// Whether a request to this host and path is answered by [`Web::serve_stream`]: its body is handed over as it arrives, never
    /// held whole and not bounded by the gateway's body limit (a registry's blob upload of gigabytes). Asked after `owns`.
    fn streams_body(&self, _host: &str, _path: &str) -> bool {
        false
    }

    /// Answers a request [`Web::streams_body`] said yes to: `request.body` is empty and the body is `body`. The default, never reached
    /// by a service that says no to `streams_body`, refuses.
    fn serve_stream(
        &self,
        _request: WebRequest,
        _body: Box<dyn crate::rest::Upload>,
    ) -> BoxFuture<'_, WebStream> {
        Box::pin(async {
            WebStream {
                status: 500,
                headers: Vec::new(),
                body: None,
            }
        })
    }

    /// Answers a request to upgrade the connection (`Upgrade: websocket`) to an address the service owns. The default refuses: a
    /// service that takes connections over (API Gateway's WebSocket APIs) says so.
    fn upgrade(&self, request: WebRequest) -> BoxFuture<'_, Upgrade> {
        Box::pin(async move { Upgrade::Refused(self.serve(request).await) })
    }
}

/// A service the gateway can route to.
pub trait Service: Send + Sync + 'static {
    /// What its model says about it.
    fn meta(&self) -> &'static ServiceMeta;

    /// Its model's tables.
    fn tables(&self) -> &'static Tables;

    /// Whether the service serves operation `op`. One it does not never reaches the service: the gateway holds it (accepts and
    /// stores it, `aws_gateway::held`) or, when the notes refuse it, refuses it by name (501 `NotImplemented`, `X-Doze-Not-Built`)
    /// before its body is read.
    fn serves(&self, _op: u32) -> bool {
        true
    }

    /// What of `call`, an operation the service builds, it only keeps: a bucket's replication rules, a target on a service nothing
    /// delivers to. The answer is then marked as a held operation's is (`X-Doze-Held: stored, not active`) and the sentence is
    /// logged once for the operation. `None`, the default, is a call that does all it says. Asked by the gateway for the JSON and REST
    /// protocols; a service that speaks another says so in its own log.
    fn only_kept(&self, _call: &Call) -> Option<String> {
        None
    }

    /// Whether operation `op` is called without a signature: its model gives it no auth scheme (`smithy.api#auth: []`, STS's
    /// `AssumeRoleWithWebIdentity` and `AssumeRoleWithSAML`). The gateway answers such a request when it carries no signature at all,
    /// as AWS does; the default is none.
    fn unsigned(&self, _op: u32) -> bool {
        false
    }

    /// Whether operation `op` of a restJson1 service takes a blob bound to the whole body (Lambda's `Invoke` `Payload`) as its bytes in
    /// the decoded tree only: it is then not in `call.body`, and a service that says yes reads it from the arena. The default, no, puts
    /// it in `call.body` as base64 too (API Gateway reads an import's `body` from there).
    fn payload_aside(&self, _op: u32) -> bool {
        false
    }

    /// Whether every client error is answered 400, whatever status the model gives it (KMS does this).
    fn flat_client_errors(&self) -> bool {
        false
    }

    /// Handles one call. An error names a modelled shape ([`ApiError::modeled`]) or states itself.
    fn call(&self, call: Call) -> BoxFuture<'_, Reply>;

    /// Whether operation `op` of a JSON-protocol service answers with an event stream (`application/vnd.amazon.eventstream`): the
    /// gateway then hands its call to [`Service::call_stream`] instead of [`Service::call`]. The default is none.
    fn streams(&self, _op: u32) -> bool {
        false
    }

    /// Handles a call whose answer is an event stream: the body, already framed (`crate::eventstream`), sent as it is produced.
    /// Called only for an operation [`Service::streams`] names.
    fn call_stream(&self, _call: Call) -> BoxFuture<'_, Result<crate::rest::Download, ApiError>> {
        Box::pin(async { Err(ApiError::internal("this operation does not stream")) })
    }

    /// The service's REST side, for a service that speaks a REST protocol (S3): the gateway hands it streaming bodies and takes
    /// streaming answers. `None` for every service that speaks a JSON or Query protocol.
    fn rest(&self) -> Option<&dyn crate::rest::RestService> {
        None
    }

    /// The service's own unsigned web addresses (a Lambda function URL), for a service that has some: the gateway asks it before it
    /// looks for a signature, and hands it the request whole. `None` for every service that has none.
    fn web(&self) -> Option<&dyn Web> {
        None
    }

    /// The forced events the service can carry out for the console's Lab (see [`crate::forced`]): steps its own timer or request
    /// path takes, asked for now. `None`, the default, for a service that has none; it changes nothing about the calls it answers.
    fn forced(&self) -> Option<&dyn crate::forced::Forced> {
        None
    }

    /// What the service keeps on disk, for `doze-cloud aws data` and the console to show and remove. `None` for a service that keeps
    /// nothing (STS) or is a second face of another (DynamoDB Streams answers through DynamoDB).
    fn storage(&self) -> Option<&dyn crate::storage::Storage> {
        None
    }

    /// The headers (lower-case) whose enum value the service takes in any case (S3's `x-amz-checksum-mode: enabled`, which the AWS
    /// CLI's downloads send). The gateway rewrites such a value to the model's spelling before it checks it; every other enum is
    /// compared exactly. The default is none.
    fn case_blind_headers(&self) -> &'static [&'static str] {
        &[]
    }

    /// The required query parameters that do not take part in finding a REST request's operation: a request without one still
    /// reaches the operation, whose own check answers for the missing member (SES v2's `UntagResource` with no `TagKeys`, which
    /// an SDK sends for an empty list). The default is none: a required query parameter is part of the route.
    fn unrouted_query(&self) -> &'static [&'static str] {
        &[]
    }

    /// How a request that fails its model's checks is answered. The default is the Coral front end's
    /// `ValidationException`; a service whose real answer differs (SQS says `InvalidParameterValue` or `MissingParameter`)
    /// overrides it.
    fn invalid(&self, violation: &Violation) -> ApiError {
        default_invalid(self.tables(), violation)
    }

    /// [`Service::invalid`] for a service whose wording quotes the request (DynamoDB prints a rejected batch as Java does). The
    /// default ignores the body.
    fn invalid_in(&self, violation: &Violation, _body: &str) -> ApiError {
        self.invalid(violation)
    }
}

/// The Coral front end's wording of a failed model check. A bad enum value is worded as AWS worded it when the SSM scenario
/// was recorded (2026-11-09): `1 validation error detected: Value 'Sentence' at 'type' failed to satisfy constraint: Member must
/// satisfy enum value set: [SecureString, StringList, String]`. That one case is the evidence for the whole shape, including the
/// enum set listed in the reverse of the model's order; the length, range and pattern sentences follow the same convention
/// from memory and are checked by whichever scenario first reaches them.
#[must_use]
pub fn default_invalid(tables: &Tables, violation: &Violation) -> ApiError {
    let member = |ix: u32| tables.member(ix).map_or("", |m| m.name);
    let message = match violation {
        Violation::Syntax { .. } | Violation::TooDeep => {
            "Unable to parse the request body.".to_owned()
        }
        Violation::Type {
            member: m,
            expected,
        } => format!("The value of '{}' must be a {expected}.", member(*m)),
        Violation::Missing { member: m, .. } => {
            format!("The request must contain the parameter {}.", member(*m))
        }
        Violation::Length { member: m, value }
        | Violation::Range { member: m, value }
        | Violation::Pattern { member: m, value }
        | Violation::Enum { member: m, value } => {
            constraint(tables, violation, *m, value.as_deref())
        }
        Violation::Union { .. } => "Exactly one member of a union may be set.".to_owned(),
        _ => "The request is not valid.".to_owned(),
    };
    ApiError::new(400, "ValidationException", message)
}

/// `Value 'x' at 'member' failed to satisfy constraint: Member must ...`.
#[allow(clippy::cast_precision_loss)]
fn constraint(tables: &Tables, violation: &Violation, ix: u32, value: Option<&str>) -> String {
    let Some(m) = tables.member(ix) else {
        return "The request is not valid.".to_owned();
    };
    let cons = tables.cons(m.cons);
    let must = match (violation, cons) {
        (Violation::Enum { .. }, Some(c)) => {
            let mut values = tables.enum_values(c.enum_set);
            values.reverse();
            format!("satisfy enum value set: [{}]", values.join(", "))
        }
        (Violation::Pattern { .. }, Some(c)) => {
            format!(
                "satisfy regular expression pattern: {}",
                // AWS prints the pattern as the model writes it, without the anchors the tables add.
                c.pattern
                    .unwrap_or_default()
                    .trim_start_matches('^')
                    .trim_end_matches('$')
            )
        }
        (Violation::Length { .. }, Some(c)) => {
            let n = value.map(|v| v.chars().count() as f64);
            bound(
                "length",
                n,
                c.len_min.map(|x| x as f64),
                c.len_max.map(|x| x as f64),
            )
        }
        (Violation::Range { .. }, Some(c)) => {
            let (lo, hi) = match c.range {
                Some(RangeRef::Int(a, b)) => (a.map(|x| x as f64), b.map(|x| x as f64)),
                Some(RangeRef::Float(a, b)) => (a, b),
                None => (None, None),
            };
            bound("value", value.and_then(|v| v.parse().ok()), lo, hi)
        }
        _ => "satisfy its constraint".to_owned(),
    };
    let mut name = m.name.to_owned();
    if let Some(first) = name.get_mut(..1) {
        first.make_ascii_lowercase();
    }
    format!(
        "1 validation error detected: Value '{}' at '{name}' failed to satisfy constraint: Member must {must}",
        value.unwrap_or("null")
    )
}

/// `have length less than or equal to 10`: the bound the value broke (the upper one when it is not known which).
#[allow(clippy::cast_precision_loss)]
fn bound(what: &str, actual: Option<f64>, lo: Option<f64>, hi: Option<f64>) -> String {
    let below = lo.filter(|lo| actual.is_some_and(|a| a < *lo));
    match (below, hi) {
        (Some(lo), _) => format!("have {what} greater than or equal to {lo}"),
        (None, Some(hi)) => format!("have {what} less than or equal to {hi}"),
        (None, None) => format!("have a valid {what}"),
    }
}

#[cfg(test)]
mod tests;
