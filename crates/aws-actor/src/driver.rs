//! One driver for a service's actors: every service asks its actor, settles the answer and replies the same way, so the steps
//! are written here once and each service names only what is its own (the request it sends, the effects it runs).
//!
//! | Step | What can go wrong | What the caller is told |
//! |---|---|---|
//! | the actor of the region is had | the region is not a safe name, or too many are in use | an internal error with the reason |
//! | the actor is asked | the actor could not be opened, or went away | an internal error with the reason |
//! | the answer's save is waited for | the save failed (the actor rests, see [`Owner`]) | an internal error: "could not save: ..." |
//! | the answer's effects run | (they run on a task of the service, once the save is on disk) | the reply |

use std::future::Future;
use std::sync::Arc;

use aws_wire::ApiError;
use aws_wire::service::{BoxFuture, Reply};
use doze_runtime::{Ctx, Keyed, Lazy, Service};
use doze_store::Ack;

use crate::Owner;

/// An actor's answer the driver can settle on its own: one with nothing to do after its save but reply.
pub trait Answered: Send + 'static {
    /// The save the answer waits for, taken out of it.
    fn saved(&mut self) -> Option<Ack>;

    /// The reply.
    fn reply(self) -> Reply;
}

/// The actors of one service: one per region, or one for a service that is the same in every region (IAM, SES).
enum Actors<S: Service> {
    Keyed(Keyed<S>),
    /// The one actor, and its file: a data question is asked only once the file is there (asking would open the actor, and an
    /// actor that opens makes its file).
    One(Arc<Lazy<S>>, std::path::PathBuf),
}

/// How a service sends a data question to the actor of a region, for a service whose data questions go the way its calls go
/// (ECS waits for the region's resume first; ECR settles the answer as a call's, so the images it removed leave the content store;
/// DynamoDB re-arms its time-to-live timer, as an emptied table may have held the item it slept to). Given the region and the
/// request; false when the question went unanswered.
pub type SendData<S> =
    Box<dyn Fn(String, <S as Service>::Request) -> BoxFuture<'static, bool> + Send + Sync>;

/// A service's actors and what follows their answers.
pub struct Driver<S: Service> {
    actors: Actors<S>,
    owner: Owner,
    pub(crate) send_data: Option<SendData<S>>,
}

impl<S: Service> std::fmt::Debug for Driver<S> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Driver")
            .field("owner", &self.owner)
            .finish_non_exhaustive()
    }
}

impl<S: Service> Driver<S> {
    /// The actors of the service `name`, one per region; `home` is the region kept in the service's own directory.
    #[must_use]
    pub fn keyed(name: &'static str, ctx: Arc<Ctx>, home: &'static str) -> Self {
        Self {
            owner: Owner::new(ctx.tasks.clone(), name),
            actors: Actors::Keyed(Keyed::new(name, ctx, home)),
            send_data: None,
        }
    }

    /// The one actor of the service `name`, whatever the region (its key is empty); `file` is the file in `ctx.dir` it keeps.
    #[must_use]
    pub fn one(name: &'static str, ctx: Arc<Ctx>, file: &str) -> Self {
        let path = ctx.dir.join(file);
        Self {
            owner: Owner::new(ctx.tasks.clone(), name),
            actors: Actors::One(Arc::new(Lazy::new(name, ctx)), path),
            send_data: None,
        }
    }

    /// The driver, sending each data question with `send` rather than to the actor straight.
    #[must_use]
    pub fn send_data(mut self, send: SendData<S>) -> Self {
        self.send_data = Some(send);
        self
    }

    /// What follows the actors' answers.
    #[must_use]
    pub fn owner(&self) -> &Owner {
        &self.owner
    }

    /// The regions that have files on disk (the home region first); for one actor, its empty key once it has its file.
    #[must_use]
    pub fn regions(&self) -> Vec<String> {
        match &self.actors {
            Actors::Keyed(keyed) => keyed.keys_on_disk(),
            Actors::One(_, file) if file.exists() => vec![String::new()],
            Actors::One(..) => Vec::new(),
        }
    }

    /// Whether `region` has data on disk: for one actor, which serves every region, whether it has its file.
    #[must_use]
    pub fn holds(&self, region: &str) -> bool {
        match &self.actors {
            Actors::Keyed(keyed) => keyed.keys_on_disk().iter().any(|r| r == region),
            Actors::One(_, file) => file.exists(),
        }
    }

    /// The actor of `region` (the one actor, whatever `region` says).
    ///
    /// # Errors
    /// An internal error for a region that is not a safe name, or when too many are in use.
    pub fn actor(&self, region: &str) -> Result<Arc<Lazy<S>>, ApiError> {
        match &self.actors {
            Actors::Keyed(keyed) => keyed
                .actor(region)
                .map_err(|e| ApiError::internal(e.to_string())),
            Actors::One(one, _) => Ok(Arc::clone(one)),
        }
    }

    /// Asks the actor of `region`, and gives it with its answer (a timer is armed on it).
    ///
    /// # Errors
    /// An internal error when the actor could not be had, opened or asked.
    pub async fn ask(
        &self,
        region: &str,
        req: S::Request,
    ) -> Result<(Arc<Lazy<S>>, S::Response), ApiError> {
        let actor = self.actor(region)?;
        let answer = actor
            .call(req)
            .await
            .map_err(|e| ApiError::internal(e.to_string()))?;
        Ok((actor, answer))
    }

    /// [`Driver::ask`], with the number of the answer among the actor's (a timer armed in that order).
    ///
    /// # Errors
    /// As [`Driver::ask`].
    pub async fn ask_numbered(
        &self,
        region: &str,
        req: S::Request,
    ) -> Result<(Arc<Lazy<S>>, S::Response, u64), ApiError> {
        let actor = self.actor(region)?;
        let (answer, number) = actor
            .call_numbered(req)
            .await
            .map_err(|e| ApiError::internal(e.to_string()))?;
        Ok((actor, answer, number))
    }

    /// Waits for `saved`, then runs `then` (the answer's effects) on a task of the service, if there are any: in the caller when
    /// there are none ([`Owner::saved`]), on a task when there are ([`Owner::settle`]).
    ///
    /// # Errors
    /// An internal error when the save failed (nothing was run, and the actor rests) or the server is stopping.
    pub async fn settle<A, F>(
        &self,
        region: &str,
        saved: A,
        then: Option<F>,
    ) -> Result<(), ApiError>
    where
        A: IntoIterator<Item = Ack>,
        A::IntoIter: Send + 'static,
        F: Future<Output = ()> + Send + 'static,
    {
        match then {
            None => self.saved(region, saved).await,
            Some(then) => self
                .owner
                .settle(region, saved, then)
                .await
                .map_err(|e| ApiError::internal(e.to_string())),
        }
    }

    /// Waits for `saved` in the caller: an answer with nothing to do after it but reply.
    ///
    /// # Errors
    /// As [`Driver::settle`].
    pub async fn saved<A>(&self, region: &str, saved: A) -> Result<(), ApiError>
    where
        A: IntoIterator<Item = Ack>,
        A::IntoIter: Send + 'static,
    {
        self.owner
            .saved(region, saved)
            .await
            .map_err(|e| ApiError::internal(e.to_string()))
    }

    /// Asks the actor of `region` and replies once what it changed is on disk: for an answer with nothing to do but reply.
    ///
    /// # Errors
    /// As [`Driver::ask`] and [`Driver::settle`]; otherwise the actor's reply.
    pub async fn reply(&self, region: &str, req: S::Request) -> Reply
    where
        S::Response: Answered,
    {
        let (_, mut answer) = self.ask(region, req).await?;
        self.saved(region, answer.saved()).await?;
        answer.reply()
    }
}

#[cfg(test)]
mod tests;
