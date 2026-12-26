//! A question about a service's data (`doze-cloud aws data`, the console): sent to the actor of each region that has files, answered
//! on a channel beside the actor's own reply, so the actor answers it in its turn with everything else.
//!
//! Every service asks the same four questions ([`DataAsk`]) and is answered the same way ([`DataReply`]); the loops over its
//! regions are here, once. A service with a question of its own (Lambda's code grace) sends its own types through [`DataCall`]
//! and [`Driver::data`].

use aws_wire::storage::{Emptied, File, Prune, Resource, StorageError, Usage};
use doze_runtime::Service;
use tokio::sync::oneshot;

use crate::driver::Driver;

/// A data question `A` for the actor of `region`, and where its answer `R` goes.
#[derive(Debug)]
pub struct DataCall<A = DataAsk, R = DataReply> {
    /// The region the actor keeps (empty for a service with one actor).
    pub region: String,
    /// The question.
    pub ask: A,
    /// Where the answer goes.
    pub reply: oneshot::Sender<R>,
}

/// What the actor of a region is asked about its data.
#[derive(Debug)]
pub enum DataAsk {
    /// What it holds: its resources and its file.
    Usage,
    /// Remove the data of the resource `name`, or the part `prune` names, and keep the resource.
    Empty { name: String, prune: Prune },
    /// Remove everything, definitions too (or only count it, `dry_run`), and compact.
    Reset { dry_run: bool },
    /// Give the space deletes left in the file back to the disk.
    Compact,
}

/// Its answer, one for each question.
#[derive(Debug)]
pub enum DataReply {
    /// Its resources (none for a service that lists only its file) and its file.
    Usage(Result<(Vec<Resource>, File), String>),
    /// What emptying a resource, or a reset, removed.
    Emptied(Result<Emptied, StorageError>),
    /// The bytes compacting freed.
    Compacted(Result<u64, String>),
}

/// `<label> in <region>`, or `<label>` for a service with one actor.
fn at(label: &str, region: &str) -> String {
    if region.is_empty() {
        label.to_owned()
    } else {
        format!("{label} in {region}")
    }
}

fn silent(label: &str, region: &str) -> String {
    format!("{} did not answer", at(label, region))
}

impl<S: Service> Driver<S> {
    /// Asks the actor of `region` the data question `ask`, sent as the request `wrap` makes of it. `None` when the actor could not
    /// be had or did not answer.
    pub async fn data<A, R>(
        &self,
        region: &str,
        ask: A,
        wrap: impl FnOnce(Box<DataCall<A, R>>) -> S::Request,
    ) -> Option<R> {
        let (reply, answer) = oneshot::channel();
        let call = DataCall {
            region: region.to_owned(),
            ask,
            reply,
        };
        let req = wrap(Box::new(call));
        match &self.send_data {
            Some(send) => {
                if !send(region.to_owned(), req).await {
                    return None;
                }
            }
            // WHY: the actor's own reply to a data question says nothing; its answer is on the channel.
            None => drop(self.actor(region).ok()?.call(req).await.ok()?),
        }
        answer.await.ok()
    }
}

/// How a service sends a data question to its actor: the request that carries it (`Ask::Data`).
pub trait Wrap<S: Service>: Fn(Box<DataCall>) -> S::Request {}

impl<S: Service, F: Fn(Box<DataCall>) -> S::Request> Wrap<S> for F {}

/// The four data questions, asked of every region the service has on disk. `label` names the service in an error (`SQS`), and
/// `wrap` makes the request that carries a question to its actor.
impl<S: Service> Driver<S> {
    /// What the service holds, in every region it has on disk.
    ///
    /// # Errors
    /// The first region that failed or did not answer, named with `label` (`SQS`).
    pub async fn usage(&self, label: &str, wrap: impl Wrap<S>) -> Result<Usage, String> {
        let mut usage = Usage::default();
        for region in self.regions() {
            match self.data(&region, DataAsk::Usage, &wrap).await {
                Some(DataReply::Usage(Ok((resources, file)))) => {
                    usage.resources.extend(resources);
                    usage.files.push(file);
                }
                Some(DataReply::Usage(Err(e))) => {
                    return Err(format!("{}: {e}", at(label, &region)));
                }
                _ => return Err(silent(label, &region)),
            }
        }
        Ok(usage)
    }

    /// Empties the resource `name` of `region`, or the part `prune` names.
    ///
    /// # Errors
    /// [`StorageError::NotFound`] for a region with nothing on disk; the actor's refusal; a region that did not answer.
    pub async fn empty(
        &self,
        label: &str,
        wrap: impl Wrap<S>,
        (region, name, prune): (&str, &str, &Prune),
    ) -> Result<Emptied, StorageError> {
        if !self.holds(region) {
            return Err(StorageError::NotFound);
        }
        let ask = DataAsk::Empty {
            name: name.to_owned(),
            prune: prune.clone(),
        };
        match self.data(region, ask, &wrap).await {
            Some(DataReply::Emptied(done)) => done,
            _ => Err(StorageError::Failed(silent(label, region))),
        }
    }

    /// Removes everything in every region (or counts it, `dry_run`).
    ///
    /// # Errors
    /// The first region that failed or did not answer.
    pub async fn reset(
        &self,
        label: &str,
        wrap: impl Wrap<S>,
        dry_run: bool,
    ) -> Result<Emptied, String> {
        let mut total = Emptied::default();
        for region in self.regions() {
            match self.data(&region, DataAsk::Reset { dry_run }, &wrap).await {
                Some(DataReply::Emptied(Ok(done))) => total.add(done),
                Some(DataReply::Emptied(Err(e))) => {
                    return Err(format!("{}: {e}", at(label, &region)));
                }
                _ => return Err(silent(label, &region)),
            }
        }
        Ok(total)
    }

    /// Compacts every region's file; the bytes freed.
    ///
    /// # Errors
    /// The first region that failed or did not answer.
    pub async fn compact(&self, label: &str, wrap: impl Wrap<S>) -> Result<u64, String> {
        let mut freed = 0;
        for region in self.regions() {
            match self.data(&region, DataAsk::Compact, &wrap).await {
                Some(DataReply::Compacted(Ok(n))) => freed += n,
                Some(DataReply::Compacted(Err(e))) => return Err(e),
                _ => return Err(silent(label, &region)),
            }
        }
        Ok(freed)
    }
}
