//! One request of the data plane, from its credentials to its answer.

use std::io::Read;
use std::sync::Arc;

use aws_wire::ApiError;
use aws_wire::rest::Upload;
use aws_wire::service::{WebRequest, WebStream};
use doze_oci::MAX_MANIFEST_BYTES;
use doze_oci_registry::{Headers, Method, Request as RegRequest};
use serde_json::{Value, json};

use super::reply::{json_answer, of_api, of_registry, refusal};
use super::{Kind, Route, Target, body, locate, route};
use crate::Ecr;
use crate::core::{Pushed, Request};
use crate::token::Denied;

/// Answers one request to the registry.
pub(crate) async fn serve(ecr: &Ecr, request: WebRequest, upload: Box<dyn Upload>) -> WebStream {
    let head = request.method == "HEAD";
    let mut answer = answer(ecr, &request, upload).await;
    if head {
        answer.body = None;
    }
    answer
}

async fn answer(ecr: &Ecr, request: &WebRequest, upload: Box<dyn Upload>) -> WebStream {
    let Some(mut target) = locate(&request.host, &request.path) else {
        return refusal(404, "UNSUPPORTED", "Not found");
    };
    let header = |name: &str| {
        request
            .headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    };
    let account = match ecr
        .tokens
        .check(header("authorization"), ecr.ctx.clock.now_ms())
    {
        Ok(account) => account,
        Err(denied) => return refused(&denied, request, &target),
    };
    if target.account.is_empty() {
        target.account.clone_from(&account);
    } else if target.account != account {
        // (memory)
        let why = format!(
            "Your authorization token does not grant access to the registry of account {}.",
            target.account
        );
        return refusal(403, "DENIED", &why);
    }
    match route(&target.path) {
        Route::Base => json_answer(200, &json!({}), Vec::new()),
        Route::Catalog => catalog(ecr, &target).await,
        Route::Repo { name, kind } => repo(ecr, request, upload, &target, (name, kind)).await,
        Route::Other => refusal(404, "UNSUPPORTED", "Not found"),
    }
}

/// No credentials: the challenge that makes `docker login` send them. Credentials that are not a live token: refused.
fn refused(denied: &Denied, request: &WebRequest, target: &Target) -> WebStream {
    let scheme = if target.prefix.is_empty() && !target.account.is_empty() {
        "https"
    } else {
        "http"
    };
    let challenge = format!(
        "Basic realm=\"{scheme}://{}/\",service=\"ecr.amazonaws.com\"",
        request.host
    );
    match denied {
        Denied::Missing => {
            let doc = json!({"errors": [{"code": "UNAUTHORIZED", "message": "authentication required", "detail": {}}]});
            json_answer(401, &doc, vec![("WWW-Authenticate".to_owned(), challenge)])
        }
        // (memory) what `docker push` prints after `denied:`.
        Denied::Expired => refusal(
            403,
            "DENIED",
            "Your authorization token has expired. Reauthenticate and try again.",
        ),
        Denied::Invalid => refusal(403, "DENIED", "Your authorization token is invalid."),
    }
}

/// The account's repositories, as the client addresses them (the path form names its region; by path with no region named, every
/// region's).
async fn catalog(ecr: &Ecr, target: &Target) -> WebStream {
    let regions = if target.region.is_empty() {
        ecr.regions()
    } else {
        vec![target.region.clone()]
    };
    let mut names = Vec::new();
    for region in regions {
        let asked = ecr
            .ask(
                &region,
                Request::Catalog {
                    account: target.account.clone(),
                },
            )
            .await;
        let Ok(Value::Array(found)) = asked else {
            continue;
        };
        let by_path = !target.prefix.is_empty() || target.region.is_empty();
        names.extend(found.iter().filter_map(Value::as_str).map(|n| {
            if by_path {
                format!("{}/{region}/{n}", target.account)
            } else {
                n.to_owned()
            }
        }));
    }
    names.sort();
    json_answer(200, &json!({ "repositories": names }), Vec::new())
}

/// An endpoint of one repository.
async fn repo(
    ecr: &Ecr,
    request: &WebRequest,
    upload: Box<dyn Upload>,
    target: &Target,
    (name, kind): (String, Kind),
) -> WebStream {
    let method = Method::parse(&request.method);
    let (account, region) = (target.account.clone(), target.region.clone());
    if kind == Kind::Blob && method == Method::Delete {
        return refusal(
            405,
            "UNSUPPORTED",
            "ECR does not delete layers: delete the image (BatchDeleteImage) and its layers go with it.",
        );
    }
    let pushing = matches!((&kind, method), (Kind::Manifest(_), Method::Put));
    let (upload, digest): (Box<dyn Upload>, Option<String>) = if pushing {
        let Kind::Manifest(reference) = &kind else {
            return refusal(500, "UNKNOWN", "unreachable");
        };
        match admit(ecr, upload, target, &name, reference).await {
            Ok((bytes, digest)) => (
                Box::new(super::reply::Whole(Some(bytes.into()))),
                Some(digest),
            ),
            Err(refused) => return refused,
        }
    } else {
        if let Err(e) = ecr
            .ask(
                &region,
                Request::Exists {
                    account: account.clone(),
                    repo: name.clone(),
                },
            )
            .await
        {
            return of_api(&e);
        }
        (upload, None)
    };
    let reg = match ecr.store.open(&region, &account).await {
        Ok(reg) => reg,
        Err(e) => return refusal(500, "UNKNOWN", &e),
    };
    let response = call(reg, request, &target.path, upload).await;
    let status = response.status;
    let answer = of_registry(response, target);
    after(
        ecr,
        (target, &name, &kind),
        (method, status),
        request,
        digest,
    )
    .await;
    answer
}

/// A manifest push: read whole (a manifest is at most 4 MiB), and admitted by the actor before the registry sees it.
async fn admit(
    ecr: &Ecr,
    mut upload: Box<dyn Upload>,
    target: &Target,
    name: &str,
    reference: &str,
) -> Result<(Vec<u8>, String), WebStream> {
    let mut bytes = Vec::new();
    loop {
        match upload.next().await {
            Ok(Some(piece)) => bytes.extend_from_slice(&piece),
            Ok(None) => break,
            Err(e) => return Err(refusal(400, "MANIFEST_INVALID", &e.message)),
        }
        if bytes.len() as u64 > MAX_MANIFEST_BYTES {
            return Err(refusal(
                413,
                "MANIFEST_INVALID",
                &format!("a manifest is at most {MAX_MANIFEST_BYTES} bytes"),
            ));
        }
    }
    let digest = doze_oci::Digest::of(&bytes).to_string();
    let tag = (!reference.contains(':')).then(|| reference.to_owned());
    let ask = Request::Admit {
        account: target.account.clone(),
        repo: name.to_owned(),
        tag,
        digest: digest.clone(),
    };
    match ecr.ask(&target.region, ask).await {
        Ok(_) => Ok((bytes, digest)),
        Err(e) => Err(of_api(&e)),
    }
}

/// The registry's answer, its body streamed in from the network on one side and read on a blocking thread on the other.
async fn call(
    reg: Arc<crate::store::Reg>,
    request: &WebRequest,
    path: &str,
    upload: Box<dyn Upload>,
) -> doze_oci_registry::Response<<doze_fs::fs::RealFs as doze_fs::fs::Fs>::File> {
    let mut headers = Headers::new();
    for (k, v) in &request.headers {
        if !k.eq_ignore_ascii_case("authorization") {
            headers.push(k.clone(), v.clone());
        }
    }
    let (tx, inbound) = body::channel();
    let regreq = RegRequest {
        method: Method::parse(&request.method),
        path: path.to_owned(),
        query: request.query.clone(),
        headers,
        body: inbound,
    };
    let handled = tokio::task::spawn_blocking(move || reg.handle::<body::Inbound>(regreq));
    let ((), handled) = tokio::join!(body::feed(upload, tx), handled);
    handled.unwrap_or_else(|e| {
        let doc = json!({"errors": [{"code": "UNKNOWN", "message": e.to_string(), "detail": {}}]})
            .to_string();
        doze_oci_registry::Response {
            status: 500,
            headers: Headers::new(),
            body: doze_oci_registry::Body::Bytes(doc.into_bytes()),
        }
    })
}

/// What ECR records of a push, a delete or a pull the registry answered.
async fn after(
    ecr: &Ecr,
    (target, name, kind): (&Target, &str, &Kind),
    (method, status): (Method, u16),
    request: &WebRequest,
    digest: Option<String>,
) {
    let Kind::Manifest(reference) = kind else {
        return;
    };
    let (account, repo) = (target.account.clone(), name.to_owned());
    let ask = match (method, status) {
        (Method::Put, 201) => {
            let Some(digest) = digest else { return };
            let Some(manifest) = manifest_text(ecr, target, &digest).await else {
                return;
            };
            let media_type = request
                .headers
                .iter()
                .find(|(k, _)| k.eq_ignore_ascii_case("content-type"))
                .map(|(_, v)| v.split(';').next().unwrap_or(v).trim().to_owned());
            let media_type = media_type
                .filter(|m| !m.is_empty())
                .or_else(|| own_media_type(&manifest))
                .unwrap_or_else(|| doze_oci::OCI_MANIFEST.to_owned());
            let tag = (!reference.contains(':')).then(|| reference.clone());
            Request::Pushed(Box::new(Pushed {
                account,
                repo,
                tag,
                digest,
                media_type,
                manifest,
            }))
        }
        (Method::Delete, 202) => Request::Removed {
            account,
            repo,
            reference: reference.clone(),
        },
        (Method::Get, 200) => Request::Pulled {
            account,
            repo,
            reference: reference.clone(),
        },
        _ => return,
    };
    if let Err(e) = ecr.ask(&target.region, ask).await {
        tracing::warn!(
            "ecr: what the registry did to {name} could not be recorded: {}",
            e.message
        );
    }
}

/// The manifest's text, read back from the store it was just written to.
async fn manifest_text(ecr: &Ecr, target: &Target, digest: &str) -> Option<String> {
    let reg = ecr.store.open(&target.region, &target.account).await.ok()?;
    let digest: doze_oci::Digest = digest.parse().ok()?;
    tokio::task::spawn_blocking(move || {
        let bytes = reg.blobs().read(&digest, MAX_MANIFEST_BYTES).ok()?;
        let mut text = String::new();
        bytes.as_slice().read_to_string(&mut text).ok()?;
        Some(text)
    })
    .await
    .ok()
    .flatten()
}

fn own_media_type(manifest: &str) -> Option<String> {
    serde_json::from_str::<Value>(manifest)
        .ok()?
        .get("mediaType")?
        .as_str()
        .map(str::to_owned)
}

#[allow(dead_code)]
fn _unused(_: ApiError) {}
