//! What an ECR call means for the content store, carried out once its records are on disk (`aws-actor`): a push (whose image is
//! then recorded, which may expire others), deletes (after which the store is collected), a new repository. On a task of ECR's,
//! so a caller that goes away does not leave a manifest pushed and unrecorded; never after a save that failed.

use std::sync::Arc;

use aws_actor::Driver;
use aws_wire::ApiError;
use doze_runtime::Ctx;
use serde_json::Value;

use crate::core::{Answer, Core, Effect, Pushed, Request};
use crate::errors;
use crate::store::Store;

/// The actors and the content stores, as a task carrying out effects holds them.
#[derive(Clone, Debug)]
pub(crate) struct Work {
    /// One actor per region, and what follows their answers.
    pub(crate) driver: Arc<Driver<Core>>,
    pub(crate) store: Arc<Store>,
    pub(crate) ctx: Arc<Ctx>,
}

impl Work {
    /// The region's actor's answer, not yet waited for.
    async fn answer(&self, region: &str, req: Request) -> Result<Answer, ApiError> {
        Ok(self.driver.ask(region, req).await?.1)
    }

    /// Asks the region's actor; once what it changed is on disk, carries out what the answer asks of the content store, on a task
    /// of ECR's when there is any (a caller that goes away does not stop it), and never after a save that failed.
    pub(crate) async fn ask(&self, region: &str, req: Request) -> Result<Value, ApiError> {
        let mut answer = self.answer(region, req).await?;
        let saved = answer.durable.take();
        if answer.effects.is_empty() {
            self.driver.saved(region, saved).await?;
            return answer.reply;
        }
        let (me, at) = (self.clone(), region.to_owned());
        self.driver
            .owner()
            .settle(region, saved, async move {
                me.carry_out(&at, answer.reply, answer.effects).await
            })
            .await
            .map_err(|e| ApiError::internal(e.to_string()))?
    }

    /// The effects of an answer that is on disk, and of the answers they lead to (a push recorded may expire other images).
    async fn carry_out(
        &self,
        region: &str,
        mut reply: Result<Value, ApiError>,
        mut queue: Vec<Effect>,
    ) -> Result<Value, ApiError> {
        while !queue.is_empty() {
            let (pushes, rest): (Vec<Effect>, Vec<Effect>) = queue
                .drain(..)
                .partition(|e| matches!(e, Effect::Push(_) | Effect::Immutable { .. }));
            if !rest.is_empty() && self.apply(region, rest).await? {
                self.collect_later(region);
            }
            for effect in pushes {
                let p = match effect {
                    Effect::Push(p) => p,
                    Effect::Immutable { push, refusal } => {
                        reply = Err(self.immutable(region, &push, refusal).await);
                        continue;
                    }
                    _ => continue,
                };
                match self.push(region, &p).await {
                    Ok(()) => {
                        let mut recorded = self.answer(region, Request::Pushed(p.clone())).await?;
                        self.driver
                            .owner()
                            .after(region, recorded.durable.take())
                            .await
                            .map_err(|e| ApiError::internal(e.to_string()))?;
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

    /// Why a `PutImage` over an immutable tag is refused: its missing layers first, then the tag.
    async fn immutable(&self, region: &str, p: &Pushed, refusal: String) -> ApiError {
        match self.missing_layers(region, p).await {
            Ok(missing) if !missing.is_empty() => errors::no_layers(p, &missing),
            Ok(_) => ApiError::modeled("ImageTagAlreadyExistsException", refusal),
            Err(e) => e,
        }
    }

    /// The config and layers an image manifest names that the content store does not have in its repository. None for an index.
    async fn missing_layers(&self, region: &str, p: &Pushed) -> Result<Vec<String>, ApiError> {
        let Ok(doze_oci::Manifest::Image(m)) =
            doze_oci::Manifest::parse_any(p.manifest.as_bytes(), Some(&p.media_type))
        else {
            return Ok(Vec::new());
        };
        let mut named: Vec<String> = Vec::new();
        for blob in std::iter::once(&m.config).chain(&m.layers) {
            let digest = blob.digest.to_string();
            if !named.contains(&digest) {
                named.push(digest);
            }
        }
        let reg = self
            .store
            .open(region, &p.account)
            .await
            .map_err(ApiError::internal)?;
        let repo = p.repo.clone();
        tokio::task::spawn_blocking(move || {
            named.retain(|digest| {
                let path = format!("/v2/{repo}/blobs/{digest}");
                let head = doze_oci_registry::Request::new(doze_oci_registry::Method::Head, &path);
                reg.handle(head).status == 404
            });
            named
        })
        .await
        .map_err(|e| ApiError::internal(e.to_string()))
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
            (_, text) => {
                let missing = self.missing_layers(region, p).await?;
                if missing.is_empty() {
                    Err(refusal_of(&text, p))
                } else {
                    Err(errors::no_layers(p, &missing))
                }
            }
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
    ) -> impl std::future::Future<Output = Result<crate::store::Live, ApiError>> + Send + 'static
    {
        let (driver, region) = (Arc::clone(&self.driver), region.to_owned());
        async move {
            let (_, answer) = driver.ask(&region, Request::Live).await?;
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
        "NAME_UNKNOWN" => errors::no_repo(&p.repo, &p.account),
        "DIGEST_INVALID" => {
            ApiError::modeled("ImageDigestDoesNotMatchException", message.to_owned())
        }
        _ => errors::constraint("ImageManifest", message),
    }
}
