//! One request, from the socket to the answer.

use std::collections::HashMap;

use crate::body::RespBody;
use aws_auth::AuthError;
use aws_auth::claim::Claim;
use aws_schema::meta::Protocol;
use aws_schema::patterns::Patterns;
use aws_wire::service::{Call, Service};
use aws_wire::{ApiError, Family, RequestId, from_auth, json};
use http::Response;
use http::request::Parts;
use hyper::body::Incoming;

use crate::fault::Step;
mod codec;
pub(crate) use crate::head::{
    authenticate, caller_of, endpoint_of, inflate, read_body, session_token,
};
use crate::target::target_prefix;
use crate::{Auth, Config};
pub(crate) use codec::decode_call;
use codec::encode_output;

/// A registered service and the pattern cache for its model.
pub(crate) struct Entry {
    pub(crate) service: std::sync::Arc<dyn Service>,
    pub(crate) patterns: Patterns,
    /// The routes of a REST service, built when its first request arrives.
    pub(crate) routes: std::sync::OnceLock<aws_wire::rest::route::Router>,
}

impl Entry {
    pub(crate) fn new(service: std::sync::Arc<dyn Service>) -> Self {
        Self {
            patterns: Patterns::new(service.tables()),
            service,
            routes: std::sync::OnceLock::new(),
        }
    }

    /// The routes of the service's model.
    pub(crate) fn router(
        &self,
        tables: &aws_schema::tables::Tables,
    ) -> &aws_wire::rest::route::Router {
        self.routes.get_or_init(|| {
            aws_wire::rest::route::Router::new(tables)
                .without_required(self.service.unrouted_query())
        })
    }
}

/// What every request handler shares.
pub(crate) struct Shared {
    entries: Vec<Entry>,
    by_signing_name: HashMap<&'static str, usize>,
    /// Every service by the name of its service shape (the `X-Amz-Target` prefix of the JSON protocols): two services that share a
    /// signing name (DynamoDB and DynamoDB Streams both sign as `dynamodb`) are told apart by it.
    by_target: HashMap<&'static str, usize>,
    pub(crate) config: Config,
    /// Where sessions on upgraded connections run, so a shutdown ends them too.
    tasks: doze_runtime::Tasks,
    /// When the gateway started (for `/_doze/health`).
    started: std::time::Instant,
    /// What operations no service builds have been given ([`crate::held`]).
    pub(crate) held: std::sync::Arc<crate::held::Held>,
}

impl Shared {
    pub(crate) fn new(entries: Vec<Entry>, config: Config, tasks: doze_runtime::Tasks) -> Self {
        let by_signing_name = entries
            .iter()
            .enumerate()
            .map(|(i, e)| (e.service.meta().signing_name, i))
            .collect();
        let by_target = entries
            .iter()
            .enumerate()
            .map(|(i, e)| (e.service.meta().shape_name, i))
            .collect();
        let held = std::sync::Arc::clone(&config.held);
        Self {
            entries,
            by_signing_name,
            by_target,
            held,
            config,
            tasks,
            started: std::time::Instant::now(),
        }
    }

    /// Every service.
    pub(crate) fn entries(&self) -> &[Entry] {
        &self.entries
    }

    /// When the gateway started.
    pub(crate) fn started(&self) -> std::time::Instant {
        self.started
    }

    /// The gateway's task set.
    pub(crate) fn tasks(&self) -> &doze_runtime::Tasks {
        &self.tasks
    }

    /// The largest request body read.
    pub(crate) fn max_body_bytes(&self) -> usize {
        self.config.max_body_bytes
    }

    /// Whether signatures are taken on trust.
    pub(crate) fn trusts(&self) -> bool {
        matches!(self.config.auth, Auth::Trust)
    }

    /// The secret key doze's local addresses ask for, under `--auth verify`.
    pub(crate) fn local_key(&self) -> Option<&str> {
        self.config.local_key.as_deref()
    }

    /// The account every request is for.
    pub(crate) fn account_id(&self) -> &str {
        &self.config.account_id
    }

    /// The services that own addresses of their own.
    pub(crate) fn webs(&self) -> impl Iterator<Item = &dyn aws_wire::service::Web> {
        self.config
            .hooks
            .0
            .iter()
            .map(|h| &**h)
            .chain(self.entries.iter().filter_map(|e| e.service.web()))
    }

    pub(crate) fn entry(&self, signing_name: &str) -> Option<&Entry> {
        self.by_signing_name
            .get(signing_name)
            .and_then(|&i| self.entries.get(i))
    }

    /// The service a JSON request is for: the one whose service shape its `X-Amz-Target` names, when that service signs as
    /// `signing_name`; otherwise the one registered under the signing name.
    pub(crate) fn entry_for(&self, signing_name: &str, parts: &Parts) -> Option<&Entry> {
        let by_target = target_prefix(parts)
            .and_then(|prefix| self.by_target.get(prefix))
            .and_then(|&i| self.entries.get(i))
            .filter(|e| e.service.meta().signing_name == signing_name);
        by_target.or_else(|| self.entry(signing_name))
    }

    /// The REST service a request signed as `signing_name` is for. Two models can share a signing name (API Gateway's REST and
    /// HTTP APIs both sign as `apigateway`): the one whose routes take the method and path is the one; otherwise the last registered.
    pub(crate) fn rest_entry(&self, signing_name: &str, parts: &Parts) -> Option<&Entry> {
        let mut same = self
            .entries
            .iter()
            .filter(|e| e.service.meta().signing_name == signing_name);
        let first = same.next()?;
        let Some(second) = same.next() else {
            return Some(first);
        };
        let query = crate::presign::pairs(parts.uri.query().unwrap_or_default());
        [first, second]
            .into_iter()
            .chain(same)
            .find(|e| {
                e.router(e.service.tables())
                    .find(parts.method.as_str(), parts.uri.path(), &query, |h| {
                        parts.headers.contains_key(h)
                    })
                    .is_some()
            })
            .or_else(|| self.entry(signing_name))
    }
}

pub(crate) type Out = Response<Vec<u8>>;
/// An error answer, boxed so the `Err` of a `Result` stays small.
pub(crate) type Fail = Box<Out>;

/// Answers a request. Never fails: a failure is an error answer.
pub(crate) async fn respond(shared: &Shared, req: http::Request<Incoming>) -> Response<RespBody> {
    let id = RequestId::new();
    let (mut parts, body) = req.into_parts();
    // A source ARN is said only by a service over the bus, never by a request from outside.
    parts.headers.remove(aws_wire::service::SOURCE_ARN_HEADER);
    if let Some(health) = crate::health::answer(shared, &parts) {
        return health;
    }
    let body = match crate::web::serve(shared, &id, &mut parts, body).await {
        Ok(response) => return response,
        Err(body) => body,
    };
    let watched = crate::observe::begin(shared, &id, &mut parts);
    // While someone watches, a call this request makes to another service on the bus is marked as caused by it.
    let response = if watched.is_some() {
        aws_peers::seen::within_request(id.as_str(), api(shared, &id, &parts, body)).await
    } else {
        api(shared, &id, &parts, body).await
    };
    crate::observe::end(shared, watched, &id, &parts, &response);
    response
}

/// Answers a request to an AWS API (one no service's own address took).
async fn api(shared: &Shared, id: &RequestId, parts: &Parts, body: Incoming) -> Response<RespBody> {
    // A REST service (S3) streams its bodies and words its errors its own way, so it has its own path. The signature is read once
    // here: what the JSON, Query and CBOR paths are handed is this same reading.
    let parsed = Claim::parse(parts);
    let (claim, parsed) = match parsed {
        Ok(Some(signed)) => (Some(signed), Ok(None)),
        Ok(None) => (None, Ok(None)),
        // boto3 signs an S3 presigned URL with SigV2 unless told otherwise, and S3 accepts it. A verifying gateway checks it (in
        // `rest.rs`); a trusting one takes the access key as given and holds the URL to its expiry.
        Err(AuthError::UnsupportedAlgorithm) => (
            crate::presign::sigv2_claim(parts),
            Err(AuthError::UnsupportedAlgorithm),
        ),
        Err(e) => (None, Err(e)),
    };
    let signed = claim.is_some() && parsed.is_ok();
    // A request with no signature at all is a person with curl or a browser: S3 serves it as the anonymous principal, whom IAM
    // (soft or enforce) judges by the bucket's policy and ACLs. A verifying gateway does so only when IAM is there to judge.
    let claim = claim.or_else(|| {
        (shared.trusts() || shared.config.anonymous)
            .then(|| crate::presign::anonymous_claim(parts))
            .flatten()
    });
    // Neither an unsigned request nor a SigV2 URL names a region: they are for the configured default.
    let claim = claim.map(|mut c| {
        if c.scope_date.is_empty() {
            c.region.clone_from(&shared.config.default_region);
        }
        c
    });
    let rest = claim.as_ref().and_then(|c| {
        shared.rest_entry(&c.service, parts).filter(|e| {
            let meta = e.service.meta();
            meta.speaks(Protocol::RestXml) || meta.speaks(Protocol::RestJson1)
        })
    });
    let claim = match (rest, claim) {
        (Some(entry), Some(claim)) => {
            crate::observe::service(parts, entry, &claim);
            return crate::rest::respond(shared, entry, id, parts, body, claim).await;
        }
        (_, claim) => claim,
    };
    // The other paths see the signature as the request carried it: a SigV4 claim, none, or why it could not be read.
    let parsed = if signed { Ok(claim) } else { parsed };
    match handle(shared, id, parts, body, parsed).await {
        Ok(out) => out,
        Err(out) => out.map(RespBody::whole),
    }
}

/// A whole answer as a response body.
fn whole(out: Result<Out, Fail>) -> Result<Response<RespBody>, Fail> {
    out.map(|o| o.map(RespBody::whole))
}

async fn handle(
    shared: &Shared,
    id: &RequestId,
    parts: &Parts,
    body: Incoming,
    parsed: Result<Option<Claim>, AuthError>,
) -> Result<Response<RespBody>, Fail> {
    let Some(claim) = parsed.map_err(|e| early(id, parts, &from_auth(&e, Family::Coral)))? else {
        // No signature: only an operation its model marks as taking none (STS's web identity and SAML) is answered.
        return whole(crate::query::unsigned(shared, id, parts, body).await);
    };
    crate::observe::signed(parts, &claim);
    let Some(entry) = shared.entry_for(&claim.service, parts) else {
        return Err(crate::not_run::refuse(id, parts, body, &claim.service).await);
    };
    crate::observe::service(parts, entry, &claim);
    let (meta, tables) = (entry.service.meta(), entry.service.tables());
    if aws_wire::cbor::is_request(parts) && meta.speaks(Protocol::Rpcv2Cbor) {
        return whole(crate::cbor::handle(shared, entry, id, parts, body, claim).await);
    }
    let Some(version) = json::Version::of(meta) else {
        if meta.speaks(Protocol::AwsQuery) {
            return whole(crate::query::handle(shared, entry, id, parts, body, claim).await);
        }
        return Err(early(id, parts, &unserved_protocol(meta)));
    };
    let fail = |e: &ApiError| json_fail(parts, entry, (version, id), e);
    let authed = authenticate(shared, &claim)
        .await
        .map_err(|e| fail(&from_auth(&e, Family::Coral)))?;
    let bytes = read_body(body, shared.config.max_body_bytes)
        .await
        .map_err(|e| fail(&e))?;
    if let Some(pending) = authed {
        let hash = pending
            .needs_body_hash()
            .then(|| aws_auth::key::sha256_hex(&bytes));
        pending
            .finish(parts, hash.as_deref())
            .map_err(|e| fail(&from_auth(&e, Family::Coral)))?;
    }
    if json::is_query_request(parts) {
        return Err(Box::new(json::query_refusal(meta, id)));
    }
    let op = json::route(meta, tables, parts).map_err(|e| fail(&e))?;
    crate::observe::operation(parts, entry, op);
    let held = crate::held::gate(entry, op).map_err(|e| fail(&e))?;
    let bytes = inflate(parts, bytes, shared.max_body_bytes()).map_err(|e| fail(&e))?;
    let caller = caller_of(shared, parts, claim);
    let call =
        crate::observe::decode(parts, entry, (op, id), caller, bytes).map_err(|e| fail(&e))?;
    match crate::fault::apply(shared, parts).await {
        Step::Go => {}
        Step::Fail(e) => return Err(fail(&e)),
        Step::Drop => return Err(Box::new(crate::fault::marked_dropped())),
    }
    if let Some(output) = shared.held.ours(entry, &call, held).await {
        let output = output.map_err(|e| fail(&e))?;
        crate::observe::output(parts, entry, &output);
        let encoded = encode_output(entry, op, &output.arena, output.root).map_err(|e| fail(&e))?;
        let mut out = json::success(version, &call.id, encoded).map(RespBody::whole);
        mark_held(out.headers_mut());
        return Ok(out);
    }
    let kept = shared.held.only_kept(entry, &call);
    let mut out = answer(parts, entry, (op, version), call)
        .await
        .map_err(|e| fail(&e))?;
    if kept {
        mark_held(out.headers_mut());
    }
    Ok(out)
}

/// Marks an answer as held: accepted and stored, not acted on.
pub(crate) fn mark_held(headers: &mut http::HeaderMap) {
    headers.insert(
        crate::held::HEADER,
        http::HeaderValue::from_static(crate::held::VALUE),
    );
}

/// An error answer in the JSON protocol, noted for the observer.
fn json_fail(
    parts: &Parts,
    entry: &Entry,
    (version, id): (json::Version, &RequestId),
    e: &ApiError,
) -> Fail {
    crate::observe::failed(parts, e);
    Box::new(json::failure(
        entry.service.meta(),
        entry.service.tables(),
        version,
        id,
        e,
        entry.service.flat_client_errors(),
    ))
}

/// The service's answer to a decoded JSON-protocol call: whole, or (an operation whose output is an event stream) streamed.
async fn answer(
    parts: &Parts,
    entry: &Entry,
    (op, version): (u32, json::Version),
    call: Call,
) -> Result<Response<RespBody>, ApiError> {
    let id = call.id.clone();
    if entry.service.streams(op) {
        let stream = entry.service.call_stream(call).await?;
        return Ok(streamed(&id, stream));
    }
    let output = entry.service.call(call).await?;
    crate::observe::output(parts, entry, &output);
    let encoded = encode_output(entry, op, &output.arena, output.root)?;
    Ok(json::success(version, &id, encoded).map(RespBody::whole))
}

/// The answer of an operation whose output is an event stream: the framed messages, sent as the service produces them.
fn streamed(id: &RequestId, stream: aws_wire::rest::Download) -> Response<RespBody> {
    Response::builder()
        .status(http::StatusCode::OK)
        .header(
            http::header::CONTENT_TYPE,
            aws_wire::eventstream::CONTENT_TYPE,
        )
        .header("x-amzn-RequestId", id.as_str())
        .body(RespBody::Stream(stream))
        .unwrap_or_else(|_| Response::new(RespBody::whole(Vec::new())))
}

/// What a service whose protocol this gateway does not speak yet is told.
fn unserved_protocol(meta: &aws_schema::meta::ServiceMeta) -> ApiError {
    let wire = if meta.speaks(Protocol::AwsQuery) {
        "awsQuery"
    } else {
        "a REST or CBOR protocol"
    };
    ApiError::new(
        501,
        "NotImplemented",
        format!(
            "{} speaks {wire}, which this build does not serve yet.",
            meta.sdk_id
        ),
    )
}

/// An error raised before a service is known.
pub(crate) fn early(id: &RequestId, parts: &Parts, err: &ApiError) -> Fail {
    crate::observe::failed(parts, err);
    Box::new(json::generic_failure(json::Version::V10, id, err))
}
