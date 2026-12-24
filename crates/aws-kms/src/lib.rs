//! KMS: keys of the symmetric, HMAC, elliptic-curve, Ed25519 and RSA kinds, aliases, tags, key policies (evaluated by IAM as the key's
//! resource policy, which must name the caller or the account before an identity policy counts), rotation, imported key material,
//! encryption with encryption contexts and data keys and key pairs, signing and MACs, as a state machine behind a lazy actor. State is
//! on disk and the key material is sealed under the service's own key. Grants are kept and listed (not evaluated). ECDH key
//! agreement (`DeriveSharedSecret`), multi-Region keys with replicas in other regions (`multi.rs`) and the last use of a key are
//! built; custom key stores are refused by name.

mod agree;
mod alias;
mod asym;
mod authz;
mod cipher;
mod core;
mod crypto;
mod find;
mod grants;
mod import;
mod keys;
mod making;
mod managed;
mod model;
mod multi;
mod offload;
mod policy;
mod rotation;
mod rsa_keys;
mod rsa_ops;
mod shown;
mod sign;
mod spec;
mod storage;
mod tags;

use std::sync::Arc;

use aws_actor::Driver;
use aws_model_kms::Operation;
use aws_model_kms::meta::META;
use aws_model_kms::tables::TABLES;
use aws_wire::ApiError;
use aws_wire::service::{BoxFuture, Call, Reply, Service};
use doze_runtime::Ctx;

use crate::core::{Answer, Core};

/// The KMS service. Nothing runs until the first request.
#[derive(Debug)]
pub struct Kms {
    /// One actor per region (a key belongs to the region that made it), and what follows their answers.
    driver: Arc<Driver<Core>>,
    /// The keys whose first material a call is making now.
    making: making::Making,
    /// How many jobs were run off the actor (for tests).
    #[cfg(test)]
    jobs_run: std::sync::atomic::AtomicUsize,
}

impl Kms {
    /// Registers KMS. `ctx` says where its files live and how it reads the time.
    #[must_use]
    pub fn new(ctx: Arc<Ctx>) -> Self {
        Self {
            driver: Arc::new(Driver::keyed("kms", ctx, aws_core::regions::HOME)),
            making: making::Making::default(),
            #[cfg(test)]
            jobs_run: std::sync::atomic::AtomicUsize::new(0),
        }
    }

    /// Sends the call to the actor of `region`.
    async fn call_actor(&self, region: &str, ask: crate::core::Ask) -> Answer {
        match self.driver.ask(region, ask).await {
            Ok((_, answer)) => answer,
            Err(e) => Answer::of(Err(e)),
        }
    }

    /// Asks the actor, and holds the answer until what it changed is on disk. Work the call leaves for off the event loop is done
    /// here, outside the actor (`offload.rs`): a job, after which the call is asked again with what it made, or the answer itself.
    async fn ask(&self, call: Call) -> Reply {
        use crate::core::Ask;
        use crate::offload::Next;
        let region = call.caller.region.clone();
        let mut ask = Ask::Call(Box::new(call));
        // While this call makes a key's first material: held until the actor has it (`making.rs`).
        let mut leading = None;
        // A call asks for one job at most; a second asking that wants another (its key changed in between) is given one more go.
        for _ in 0..3 {
            let mut answer = self.call_actor(&region, ask).await;
            self.driver.saved(&region, answer.durable.take()).await?;
            drop(leading.take());
            match answer.next.take() {
                Some(Next::Again(job, call, once)) => {
                    if let Some(id) = once {
                        match self.making.role(&region, id) {
                            making::Role::Wait(turn) => {
                                // Another call is making this key's material: asked again once it is in, it is found there.
                                making::wait(turn).await;
                                ask = Ask::Call(call);
                                continue;
                            }
                            making::Role::Lead(lead) => leading = Some(lead),
                        }
                    }
                    #[cfg(test)]
                    self.jobs_run
                        .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    let made = offload::run_job(job)
                        .await
                        .ok_or_else(keys::no_randomness)?;
                    ask = Ask::Again(call, made);
                }
                Some(Next::Answer(deferred)) => {
                    let reply = offload::run_deferred(deferred.run).await;
                    if reply.is_ok()
                        && let Some((id, used)) = deferred.used
                    {
                        let mut noted = self.call_actor(&region, Ask::Used(id, used)).await;
                        // WHY: the reply is the job's; a save of its use that failed only reopens the actor from disk.
                        drop(self.driver.saved(&region, noted.durable.take()).await);
                    }
                    return reply;
                }
                None => {
                    return match answer.fanout.take() {
                        Some(fanout) => self.spread(fanout, answer.reply).await,
                        None => answer.reply,
                    };
                }
            }
        }
        Err(ApiError::internal(
            "the key material could not be made: the key kept changing",
        ))
    }

    /// Does the work a multi-Region call leaves for other regions (`spread`), on a task of KMS's: a caller that goes away does
    /// not leave a replica made and the set's other regions not told.
    async fn spread(&self, fanout: multi::Fanout, reply: Reply) -> Reply {
        let driver = Arc::clone(&self.driver);
        self.driver
            .owner()
            .settle(
                "",
                None,
                async move { spread(&driver, fanout, reply).await },
            )
            .await
            .unwrap_or_else(|e| Err(ApiError::internal(e.to_string())))
    }
}

/// Sends one region's actor work from another, and waits for it to be on disk: its reply, and what it leaves for other regions.
async fn send(
    driver: &Driver<Core>,
    region: &str,
    ask: crate::core::Ask,
) -> Result<(aws_wire::service::Output, Option<multi::Fanout>), ApiError> {
    let (reply, fanout) = send_for(driver, region, ask).await?;
    Ok((reply?, fanout))
}

/// [`send`], with the region's refusal kept apart from what it leaves for other regions all the same.
async fn send_for(
    driver: &Driver<Core>,
    region: &str,
    ask: crate::core::Ask,
) -> Result<(Reply, Option<multi::Fanout>), ApiError> {
    let (_, mut answer) = driver.ask(region, ask).await?;
    driver
        .owner()
        .after(region, answer.durable.take())
        .await
        .map_err(|e| ApiError::internal(e.to_string()))?;
    Ok((answer.reply, answer.fanout.take()))
}

/// Tells each region named what changed in a set, then what the key shares. A region that cannot take it is logged and passed
/// over: the call itself was done, and nothing sends it again.
async fn deliver(
    driver: &Driver<Core>,
    sets: Vec<(String, multi::Change, Vec<String>)>,
    shared: Option<(String, multi::Shared, Vec<String>)>,
) {
    use crate::core::Ask;
    for (id, change, regions) in sets {
        for region in regions {
            if let Err(e) = send(driver, &region, Ask::Set(id.clone(), change.clone())).await {
                tracing::warn!(key = %id, %region, "a multi-Region key's set was not updated in a region: {}", e.message);
            }
        }
    }
    if let Some((id, shared, regions)) = shared {
        for region in regions {
            let ask = Ask::Shared(id.clone(), Box::new(shared.clone()));
            if let Err(e) = send(driver, &region, ask).await {
                tracing::warn!(key = %id, %region, "a multi-Region key's material did not reach a region: {}", e.message);
            }
        }
    }
}

/// Says `region` holds `id` to the first of `ask` that still holds the set, and does what that region leaves to be done: the
/// others told, the set and the material handed to `region`. When none of them holds it, `region` keeps the set it had and
/// the regions it names are told it is back.
async fn announce(driver: &Driver<Core>, id: &str, region: &str, ask: Vec<String>) {
    use crate::core::Ask;
    for other in &ask {
        let here = Ask::Here(id.to_owned(), region.to_owned());
        if let Ok((_, Some(left))) = send(driver, other, here).await {
            deliver(driver, left.sets, left.shared).await;
            return;
        }
    }
    let back = multi::Change::Join(region.to_owned());
    deliver(driver, vec![(id.to_owned(), back, ask)], None).await;
}

/// Does the work a multi-Region call leaves for other regions, outside every actor (no actor waits on another): the replica first
/// (its answer is the call's), then a region that is here (again) announced, then the set's changes and what the key shares.
async fn spread(driver: &Driver<Core>, fanout: multi::Fanout, mut reply: Reply) -> Reply {
    use crate::core::Ask;
    if let Some((region, seed)) = fanout.create {
        let (made, left) = send_for(driver, &region, Ask::Replica(seed)).await?;
        if made.is_err() {
            // The replica was there already and the primary did not list it: the call is refused as AWS refuses a second
            // replica, and the list is put right so the two regions agree from here on.
            if let Some((id, region, ask)) = left.and_then(|l| l.here) {
                announce(driver, &id, &region, ask).await;
            }
            return made;
        }
        reply = made;
    }
    if let Some((id, region, ask)) = fanout.here {
        announce(driver, &id, &region, ask).await;
    }
    deliver(driver, fanout.sets, fanout.shared).await;
    reply
}

impl Service for Kms {
    fn storage(&self) -> Option<&dyn aws_wire::storage::Storage> {
        Some(self)
    }

    fn meta(&self) -> &'static aws_schema::meta::ServiceMeta {
        &META
    }

    fn tables(&self) -> &'static aws_schema::tables::Tables {
        &TABLES
    }

    fn serves(&self, op: u32) -> bool {
        Operation::from_index(op).is_some_and(core::built)
    }

    fn flat_client_errors(&self) -> bool {
        true
    }

    fn call(&self, call: Call) -> BoxFuture<'_, Reply> {
        Box::pin(self.ask(call))
    }

    /// The Coral front end's wording, with the grant operations listed in AWS's order rather than the reverse of the model's.
    fn invalid(&self, violation: &aws_schema::json::Violation) -> aws_wire::ApiError {
        let error = aws_wire::service::default_invalid(&TABLES, violation);
        match violation {
            aws_schema::json::Violation::Enum { member, .. } if is_grant_operation(*member) => {
                aws_wire::located::enum_order(error, &grants::OPERATIONS)
            }
            _ => error,
        }
    }
}

/// Whether the model member `ix` holds a grant operation: its enum set is exactly those.
fn is_grant_operation(ix: u32) -> bool {
    TABLES
        .member(ix)
        .and_then(|m| TABLES.cons(m.cons))
        .map(|c| TABLES.enum_values(c.enum_set))
        .is_some_and(|set| {
            set.len() == grants::OPERATIONS.len()
                && set.iter().all(|v| grants::OPERATIONS.contains(v))
        })
}

/// Whether `text` is a key policy this service accepts. Exists so the check can be fuzzed.
#[doc(hidden)]
#[must_use]
pub fn check_key_policy(text: &str) -> bool {
    policy::is_policy(text)
}

#[cfg(test)]
mod tests;
