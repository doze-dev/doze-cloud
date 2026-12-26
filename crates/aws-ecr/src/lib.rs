//! ECR: repositories, images, lifecycle policies and login tokens as a state machine behind a lazy actor per region, and the
//! registry itself: the SDK's `doze_oci_registry` (the OCI Distribution API over a content store) served by doze-cloud on its own
//! port, behind ECR's login (`docker login` with `AWS:<token>`), refusing a push to a repository that does not exist and a push
//! over an immutable tag, as ECR does.
//!
//! **Two addresses, one repository** (`uri`): `<account>.dkr.ecr.<region>.<endpoint host>/<name>` by host (inside doze, under the
//! instance's own `.doze` name and port, over plain HTTP), and `localhost:<port>/<account>/<region>/<name>` by path, over plain HTTP. The data
//! plane is in `plane`; the content stores, one per region and account, in `store`.
//!
//! **Effects.** The actor keeps the records; what a call means for the content store (make a repository, push a manifest, delete
//! one) comes back as `core::Effect`s, carried out here once the records are on disk, on blocking threads.
//!
//! Scanning, replication and pull-through caches are not built: the registry's settings are kept and answered (`settings`),
//! pull-through cache rules are accepted and stored by the gateway, and nothing acts on either (`docs/aws/ecr.md`).

mod admit;
mod answer;
mod authz;
mod core;
mod effects;
mod errors;
mod export;
mod held_settings;
mod image_status;
mod images;
mod invalid;
mod kms;
mod lifecycle;
mod model;
mod plane;
mod policy;
mod registry;
mod repos;
mod settings;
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
use aws_schema::json::Violation;
use aws_schema::meta::ServiceMeta;
use aws_schema::patterns::Patterns;
use aws_schema::tables::Tables;
use aws_wire::ApiError;
use aws_wire::handler::reply_json;
use aws_wire::service::{BoxFuture, Call, Reply, Service, Web};
use doze_runtime::Ctx;
use serde_json::Value;

use crate::core::Request;
use crate::effects::Work;
use crate::store::Store;
use crate::token::Tokens;

/// The login token key, in the service's own directory.
pub(crate) const TOKEN_FILE: &str = "token.key";

/// The ECR service and its registry. Nothing runs, and no file is opened, until the first request.
#[derive(Debug)]
pub struct Ecr {
    /// The actors and content stores, and what follows the actors' answers (`effects.rs`).
    work: Work,
    tokens: Tokens,
    patterns: Patterns,
}

impl Ecr {
    /// Registers ECR. `ctx` says where its files live and how it reads the time.
    #[must_use]
    pub fn new(ctx: Arc<Ctx>) -> Self {
        let store = Arc::new(Store::new(ctx.dir.join("registry"), Arc::clone(&ctx.clock)));
        let driver = Arc::new_cyclic(
            |me: &std::sync::Weak<aws_actor::Driver<crate::core::Core>>| {
                let (me, store, at) = (me.clone(), Arc::clone(&store), Arc::clone(&ctx));
                // A data question goes as a call goes: once on disk, the images it removed leave the content store.
                aws_actor::Driver::keyed("ecr", Arc::clone(&ctx), aws_core::regions::HOME)
                    .send_data(Box::new(move |region, req| {
                        let work = me.upgrade().map(|driver| Work {
                            driver,
                            store: Arc::clone(&store),
                            ctx: Arc::clone(&at),
                        });
                        Box::pin(async move {
                            match work {
                                Some(work) => work.ask(&region, req).await.is_ok(),
                                None => false,
                            }
                        })
                    }))
            },
        );
        Self {
            tokens: Tokens::new(ctx.dir.join(TOKEN_FILE)),
            patterns: Patterns::new(&TABLES),
            work: Work { driver, store, ctx },
        }
    }

    pub(crate) fn regions(&self) -> Vec<String> {
        self.work.driver.regions()
    }

    /// Asks the region's actor, and carries out what its answer asks of the content store (`effects.rs`).
    pub(crate) async fn ask(&self, region: &str, req: Request) -> Result<Value, ApiError> {
        self.work.ask(region, req).await
    }

    /// Collects the region's content store now; answers the bytes freed.
    pub(crate) async fn collect(&self, region: &str) -> u64 {
        self.work.collect(region).await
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

    fn invalid(&self, violation: &Violation) -> ApiError {
        invalid::answer(violation, "")
    }

    fn invalid_in(&self, violation: &Violation, body: &str) -> ApiError {
        invalid::answer(violation, body)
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
            if !self.work.store.has(&image.region, &image.account) {
                return Ok(None);
            }
            let reg = self.work.store.open(&image.region, &image.account).await?;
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
