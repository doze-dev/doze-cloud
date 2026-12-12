//! ECR: repositories, images, lifecycle policies and login tokens as a state machine behind a lazy actor per region, and the
//! registry itself: the SDK's `doze_oci_registry` (the OCI Distribution API over a content store) served by doze-aws on its own
//! port, behind ECR's login (`docker login` with `AWS:<token>`), refusing a push to a repository that does not exist and a push
//! over an immutable tag, as ECR does.
//!
//! **Two addresses, one repository** (`uri`): `<account>.dkr.ecr.<region>.<endpoint host>/<name>` by host (inside doze, under the
//! instance's own `.doze` name, over https), and `localhost:<port>/<account>/<region>/<name>` by path, over plain HTTP. The data
//! plane is in `plane`; the content stores, one per region and account, in `store`.
//!
//! **Effects.** The actor keeps the records; what a call means for the content store (make a repository, push a manifest, delete
//! one) comes back as `core::Effect`s, carried out here once the records are on disk, on blocking threads.
//!
//! Scanning, replication and pull-through caches are not built: their settings are accepted and stored by the gateway
//! (`docs/aws/ecr.md`).

mod admit;
mod authz;
mod core;
mod export;
mod images;
mod lifecycle;
mod model;
mod plane;
mod repos;
mod req;
mod storage;
mod store;
mod token;
pub mod uri;

#[cfg(test)]
mod tests;

use std::sync::Arc;

use aws_model_ecr::Operation;
use aws_model_ecr::meta::META;
use aws_model_ecr::tables::TABLES;
use aws_schema::meta::ServiceMeta;
use aws_schema::patterns::Patterns;
use aws_schema::tables::Tables;
use aws_wire::ApiError;
use aws_wire::handler::reply_json;
use aws_wire::service::{BoxFuture, Call, Reply, Service, Web};
use doze_runtime::{Ctx, Keyed, Lazy};
use serde_json::Value;

use crate::core::{Answer, Core, Effect, Pushed, Request};
use crate::store::Store;
use crate::token::Tokens;

/// The region whose files are kept in the service's directory itself.
const HOME_REGION: &str = "us-east-1";
/// The login token key, in the service's own directory.
pub(crate) const TOKEN_FILE: &str = "token.key";

/// The ECR service and its registry. Nothing runs, and no file is opened, until the first request.
#[derive(Debug)]
pub struct Ecr {
    actors: Keyed<Core>,
    store: Arc<Store>,
    tokens: Tokens,
    ctx: Arc<Ctx>,
    patterns: Patterns,
}

impl Ecr {
    /// Registers ECR. `ctx` says where its files live and how it reads the time.
    #[must_use]
    pub fn new(ctx: Arc<Ctx>) -> Self {
        Self {
            store: Arc::new(Store::new(ctx.dir.join("registry"), Arc::clone(&ctx.clock))),
            tokens: Tokens::new(ctx.dir.join(TOKEN_FILE)),
            actors: Keyed::new("ecr", Arc::clone(&ctx), HOME_REGION),
            patterns: Patterns::new(&TABLES),
            ctx,
        }
    }

    pub(crate) fn regions(&self) -> Vec<String> {
        self.actors.keys_on_disk()
    }

    /// Asks the region's actor and waits until what it changed is on disk.
    async fn ask_once(&self, region: &str, req: Request) -> Result<Answer, ApiError> {
        let actor: Arc<Lazy<Core>> = self
            .actors
            .actor(region)
            .map_err(|e| ApiError::internal(e.to_string()))?;
        let mut answer = actor
            .call(req)
            .await
            .map_err(|e| ApiError::internal(e.to_string()))?;
        if let Some(saved) = answer.durable.take()
            && let Err(e) = saved.await
        {
            answer.reply = Err(ApiError::internal(format!("could not save: {e}")));
            answer.effects.clear();
        }
        Ok(answer)
    }

    /// Asks the region's actor, then carries out what the answer asks of the content store: a push (whose image is then
    /// recorded, which may expire others), deletes (after which the store is collected), a new repository.
    pub(crate) async fn ask(&self, region: &str, req: Request) -> Result<Value, ApiError> {
        let answer = self.ask_once(region, req).await?;
        let mut reply = answer.reply;
        let mut queue = answer.effects;
        while !queue.is_empty() {
            let (pushes, rest): (Vec<Effect>, Vec<Effect>) =
                queue.drain(..).partition(|e| matches!(e, Effect::Push(_)));
            if !rest.is_empty() && self.apply(region, rest).await? {
                self.collect_later(region);
            }
            for effect in pushes {
                let Effect::Push(p) = effect else { continue };
                match self.push(region, &p).await {
                    Ok(()) => {
                        let recorded = self.ask_once(region, Request::Pushed(p.clone())).await?;
                        queue.extend(recorded.effects);
                        reply = Ok(Core::put_answer(&p));
                    }
                    Err(e) => reply = Err(e),
                }
            }
        }
        reply
    }

    /// Carries out effects on a blocking thread; answers whether any removed a manifest.
    async fn apply(&self, region: &str, effects: Vec<Effect>) -> Result<bool, ApiError> {
        let (store, region) = (Arc::clone(&self.store), region.to_owned());
        tokio::task::spawn_blocking(move || store.apply(&region, &effects))
            .await
            .map_err(|e| ApiError::internal(e.to_string()))?
            .map_err(|e| ApiError::internal(format!("the content store refused: {e}")))
    }

    /// Pushes `PutImage`'s manifest into the content store, as a client's `PUT /v2/<name>/manifests/<tag>` would.
    async fn push(&self, region: &str, p: &Pushed) -> Result<(), ApiError> {
        let reg = self
            .store
            .open(region, &p.account)
            .await
            .map_err(ApiError::internal)?;
        let reference = p.tag.clone().unwrap_or_else(|| p.digest.clone());
        let path = format!("/v2/{}/manifests/{reference}", p.repo);
        let (media_type, bytes) = (p.media_type.clone(), p.manifest.clone().into_bytes());
        let answered = tokio::task::spawn_blocking(move || {
            let request = doze_oci_registry::Request::new(doze_oci_registry::Method::Put, &path)
                .header("Content-Type", &media_type)
                .body(std::io::Cursor::new(bytes));
            let response = reg.handle(request);
            let status = response.status;
            let mut text = String::new();
            // WHY: an error document is small; a read failure leaves it empty and the status still says what happened.
            drop(std::io::Read::read_to_string(
                &mut response.body.into_reader(),
                &mut text,
            ));
            (status, text)
        })
        .await
        .map_err(|e| ApiError::internal(e.to_string()))?;
        match answered {
            (201, _) => Ok(()),
            (_, text) => Err(refusal_of(&text, p)),
        }
    }

    /// Collects the region's content store soon, off this request, if a collection is due.
    pub(crate) fn collect_later(&self, region: &str) {
        if !self.store.due(region, false) {
            return;
        }
        let (store, region) = (Arc::clone(&self.store), region.to_owned());
        let live = self.live(&region);
        self.ctx.tasks.spawn(async move {
            let Ok(live) = live.await else { return };
            drop(tokio::task::spawn_blocking(move || store.collect_blocking(&region, &live)).await);
        });
    }

    /// Every image the region's records hold, for a collection to keep.
    fn live(
        &self,
        region: &str,
    ) -> impl std::future::Future<Output = Result<store::Live, ApiError>> + Send + 'static {
        let actor = self.actors.actor(region);
        async move {
            let actor = actor.map_err(|e| ApiError::internal(e.to_string()))?;
            let answer = actor
                .call(Request::Live)
                .await
                .map_err(|e| ApiError::internal(e.to_string()))?;
            let rows = answer.reply?.as_array().cloned().unwrap_or_default();
            Ok(rows
                .iter()
                .filter_map(|r| {
                    let t = |i: usize| r.get(i).and_then(Value::as_str).map(str::to_owned);
                    Some((t(0)?, t(1)?, t(2)?))
                })
                .collect())
        }
    }

    /// Collects the region's content store now; answers the bytes freed.
    pub(crate) async fn collect(&self, region: &str) -> u64 {
        self.store.due(region, true);
        let Ok(live) = self.live(region).await else {
            return 0;
        };
        let (store, region) = (Arc::clone(&self.store), region.to_owned());
        tokio::task::spawn_blocking(move || store.collect_blocking(&region, &live))
            .await
            .unwrap_or(0)
    }
}

/// `PutImage`'s refusal, from the registry's error document.
fn refusal_of(text: &str, p: &Pushed) -> ApiError {
    let doc: Value = serde_json::from_str(text).unwrap_or(Value::Null);
    let code = doc
        .pointer("/errors/0/code")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let message = doc
        .pointer("/errors/0/message")
        .and_then(Value::as_str)
        .unwrap_or(text);
    let index = p.media_type.contains("index") || p.media_type.contains("list");
    match code {
        // (memory)
        "MANIFEST_BLOB_UNKNOWN" if index => ApiError::modeled(
            "ReferencedImagesNotFoundException",
            "Some of the image manifests referenced by the manifest list could not be found",
        ),
        "MANIFEST_BLOB_UNKNOWN" => ApiError::modeled(
            "LayersNotFoundException",
            "The specified layers could not be found, or the specified layer is not valid for this repository.",
        ),
        "NAME_UNKNOWN" => req::no_repo(&p.repo, &p.account),
        "DIGEST_INVALID" => {
            ApiError::modeled("ImageDigestDoesNotMatchException", message.to_owned())
        }
        _ => req::invalid(format!(
            "Invalid parameter at 'imageManifest' failed to satisfy constraint: '{message}'"
        )),
    }
}

impl Service for Ecr {
    fn storage(&self) -> Option<&dyn aws_wire::storage::Storage> {
        Some(self)
    }

    fn meta(&self) -> &'static ServiceMeta {
        &META
    }

    fn tables(&self) -> &'static Tables {
        &TABLES
    }

    fn serves(&self, op: u32) -> bool {
        Operation::from_index(op).is_some_and(core::built)
    }

    fn call(&self, call: Call) -> BoxFuture<'_, Reply> {
        Box::pin(async move {
            let (op, region) = (call.op, call.caller.region.clone());
            let value = self.ask(&region, Request::Call(Box::new(call))).await?;
            reply_json(&TABLES, &self.patterns, op, &value)
        })
    }

    fn web(&self) -> Option<&dyn Web> {
        Some(self)
    }
}

impl aws_containers::Images for Ecr {
    fn owns(&self, reference: &str) -> bool {
        uri::parse(reference).is_some()
    }

    fn archive<'a>(
        &'a self,
        reference: &'a str,
        platform: &'a str,
        out: &'a std::path::Path,
    ) -> aws_containers::Archived<'a> {
        Box::pin(async move {
            let Some(image) = uri::parse(reference) else {
                return Ok(None);
            };
            if !self.store.has(&image.region, &image.account) {
                return Ok(None);
            }
            let reg = self.store.open(&image.region, &image.account).await?;
            // The name it is loaded under: the reference as given, with a tag; a digest has none, so it is named by the digest's
            // first hex digits.
            let name = match &image.reference {
                Some(uri::Reference::Digest(d)) => {
                    let base = reference.split('@').next().unwrap_or(reference);
                    format!(
                        "{base}:sha-{}",
                        d.trim_start_matches("sha256:")
                            .get(..12)
                            .unwrap_or_default()
                    )
                }
                Some(uri::Reference::Tag(_)) => reference.to_owned(),
                None => format!("{reference}:latest"),
            };
            let (platform, out) = (platform.to_owned(), out.to_path_buf());
            let named = name.clone();
            let wrote = tokio::task::spawn_blocking(move || {
                export::write(&reg, &image, &platform, &named, &out)
            })
            .await
            .map_err(|e| e.to_string())??;
            Ok(wrote.then_some(name))
        })
    }
}
