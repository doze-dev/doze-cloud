//! The forward pass of a create or update (and of an update's rollback): every live resource in dependency order, each made,
//! updated, replaced or left alone; independent resources at the same time; nothing new started once one has failed.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::Value;
use tokio::task::JoinSet;

use super::launch::{self, Launch, Step};
use super::run::Op;
use crate::detailed_status::DetailedStatus;
use crate::model::{Draft, Progress, Res};
use crate::res::policy::{self, Class};
use crate::res::{self, Made};
use crate::status::Status;
use crate::tmpl::eval::Fault;

/// How many resources are worked on at once.
const AT_ONCE: usize = 16;

/// What the plan for one resource is.
enum Plan {
    Nothing,
    Fail(String),
    Start(Box<Launch>),
}

type Result3 = (Launch, Result<(Made, Option<String>), launch::Failed>);

impl Op {
    /// Runs the forward pass. `true` when everything it touched succeeded.
    pub(super) async fn forward(&mut self) -> bool {
        let mut waiting: BTreeMap<String, BTreeSet<String>> = self.w.graph();
        let mut done: BTreeSet<String> = BTreeSet::new();
        let mut running: JoinSet<Result3> = JoinSet::new();
        let mut held: Vec<Draft> = Vec::new();
        let mut stop = false;
        loop {
            let mut moved = true;
            // A cancelled update starts nothing new; what runs finishes, and the rollback puts it back.
            stop |= crate::cancel::is_cancelled(&self.job.stack_id);
            while moved && !stop {
                moved = false;
                let ready: Vec<String> = waiting
                    .iter()
                    .filter(|(_, w)| w.iter().all(|d| done.contains(d)))
                    .map(|(k, _)| k.clone())
                    .collect();
                for name in ready {
                    if running.len() >= AT_ONCE {
                        break;
                    }
                    waiting.remove(&name);
                    match self.plan(&name) {
                        Plan::Nothing => {
                            done.insert(name);
                            moved = true;
                        }
                        Plan::Fail(why) => {
                            self.fail_early(&name, why).await;
                            stop = true;
                        }
                        Plan::Start(l) => self.launch(&mut running, *l).await,
                    }
                }
            }
            let Some(joined) = running.join_next().await else {
                break;
            };
            let Ok((l, result)) = joined else {
                stop = true;
                continue;
            };
            let name = l.logical.clone();
            match result {
                Ok((made, note)) => {
                    self.succeeded(&l, made, note, &mut held).await;
                    done.insert(name);
                }
                Err(failed) => {
                    self.failed_with(&l, failed.why, failed.physical).await;
                    stop = true;
                }
            }
        }
        self.release(held, stop).await;
        !stop && self.failed.is_empty()
    }

    /// Reports the completions held back for eventual consistency. When every resource made was waiting for it, the stack says so
    /// before they complete.
    async fn release(&mut self, mut held: Vec<Draft>, stop: bool) {
        if held.is_empty() {
            return;
        }
        let all = self
            .created
            .iter()
            .all(|n| launch::eventually_consistent(&self.w.type_of(n)));
        if !stop && all && !self.rolling_back && self.job.kind == super::Kind::Create {
            let mut d = Draft::stack(
                &self.job.stack_name,
                &self.job.stack_id,
                Status::CreateInProgress,
                Some("Eventual consistency check initiated"),
            );
            d.detailed = Some(DetailedStatus::ConfigurationComplete);
            held.insert(0, d);
        }
        self.runner.events(&self.job.stack_id, held).await;
    }

    /// What to do with one resource now that what it waits for is done.
    fn plan(&self, name: &str) -> Plan {
        let ty = self.w.type_of(name);
        let class = policy::class(&ty, &self.runner.config);
        let props = match self.w.props(name) {
            Ok(p) => p,
            Err(Fault::Error(m)) => return Plan::Fail(m),
            // (memory)
            Err(Fault::Pending(x)) => {
                return Plan::Fail(format!("Template error: resource {x} has no value yet"));
            }
        };
        let current = self
            .w
            .resources
            .get(name)
            .filter(|r| r.physical.is_some() && !r.status.is_delete());
        let Some(old) = current else {
            return Plan::Start(Box::new(Launch {
                logical: name.to_owned(),
                ty,
                step: self.first_step(name),
                props,
                old: None,
                class,
                creation: self.creation_policy(name),
            }));
        };
        let before = old.props_value();
        let taggable = props.get("Tags").is_some() || before.get("Tags").is_some();
        if before == props
            && !(self.job.tags_changed && taggable)
            && !self.job.retain.contains(name)
        {
            return Plan::Nothing;
        }
        if self.job.retain.contains(name) {
            // `ContinueUpdateRollback` was told to skip it.
            return Plan::Nothing;
        }
        let step = if matches!(class, Class::Map) && launch::replaces(&ty, &before, &props) {
            if let Some(k) = res::name_property(&ty)
                && let Some(n) = props.get(k).filter(|n| before.get(k) == Some(*n))
            {
                // (memory)
                return Plan::Fail(format!(
                    "CloudFormation cannot update a stack when a custom-named resource requires replacing. Rename {} and update the stack again.",
                    n.as_str().map_or_else(|| n.to_string(), str::to_owned)
                ));
            }
            Step::Replace
        } else {
            Step::Update
        };
        if let Some(policy) = self.job.policy.as_deref().filter(|_| !self.rolling_back) {
            let action = if step == Step::Replace {
                "Update:Replace"
            } else {
                "Update:Modify"
            };
            if let Err(why) = crate::stackpolicy::check(policy, action, name, &ty) {
                return Plan::Fail(why);
            }
        }
        Plan::Start(Box::new(Launch {
            logical: name.to_owned(),
            ty,
            step,
            props,
            old: Some(old.clone()),
            class,
            creation: self.creation_policy(name),
        }))
    }

    /// How a resource the stack does not have yet comes to it: adopted, or made.
    fn first_step(&self, name: &str) -> Step {
        if self.job.imports.contains(name) {
            Step::Import
        } else {
            Step::Create
        }
    }

    /// A resource's `CreationPolicy`, resolved (a reference in it to a parameter is allowed).
    fn creation_policy(&self, name: &str) -> Option<Value> {
        let c = self.w.declared(name)?.get("CreationPolicy")?;
        self.w.scope().eval(c).ok().flatten()
    }

    fn verb(&self, l: &Launch) -> Verb {
        let (begun, done, failed) = match l.step {
            Step::Create => (
                Status::CreateInProgress,
                Status::CreateComplete,
                Status::CreateFailed,
            ),
            Step::Import => (
                Status::ImportInProgress,
                Status::ImportComplete,
                Status::ImportFailed,
            ),
            Step::Update | Step::Replace => (
                Status::UpdateInProgress,
                Status::UpdateComplete,
                Status::UpdateFailed,
            ),
        };
        Verb {
            begun,
            done,
            failed,
        }
    }

    async fn launch(&mut self, running: &mut JoinSet<Result3>, l: Launch) {
        if let Class::Skip(cause) = &l.class
            && self.warned.insert(l.ty.clone())
        {
            tracing::warn!(
                "cloudformation: stack {}: {} ({}) not created: {cause}; the deploy goes on",
                self.job.stack_name,
                l.ty,
                l.logical
            );
        }
        let verb = self.verb(&l);
        let physical = l
            .old
            .as_ref()
            .and_then(|o| o.physical.clone())
            .unwrap_or_default();
        let reason = (l.step == Step::Replace)
            .then(|| "Requested update requires the creation of a new physical resource; hence creating one.".to_owned());
        let draft = Draft {
            logical: l.logical.clone(),
            physical: physical.clone(),
            ty: l.ty.clone(),
            status: verb.begun,
            reason,
            props: Some(l.props.to_string()),
            detailed: None,
        };
        let mut res = l.old.clone().unwrap_or_default();
        res.ty = l.ty.clone();
        res.status = verb.begun;
        res.reason = None;
        let mut events = vec![draft.clone()];
        if launch::takes_signals(&l) {
            crate::signal::open(&crate::signal::resource_key(&self.job.stack_id, &l.logical));
            // Recorded 2026-11-19: a wait condition shows `Resource creation Initiated` as it starts waiting, before any signal
            // (and before it fails or is cancelled), not once it completes.
            events.push(Draft {
                reason: Some("Resource creation Initiated".into()),
                ..draft
            });
        }
        self.runner
            .report(Progress {
                stack_id: self.job.stack_id.clone(),
                events,
                resources: vec![(l.logical.clone(), Some(res))],
                ..Progress::default()
            })
            .await;
        let rc = launch::context(&self.runner, &self.job, &l.logical, &l.ty);
        running.spawn(async move {
            let r = launch::perform(rc, l.clone()).await;
            (l, r)
        });
    }

    /// Keeps what a finished step means for the end of the operation: what it made (deleted if the operation rolls back),
    /// and what it left behind (deleted at cleanup, or put back).
    fn note_step(&mut self, l: &Launch, made: &Made) {
        match l.step {
            Step::Create => {
                self.created.insert(l.logical.clone());
            }
            Step::Replace => {
                if let Some(old) = &l.old {
                    self.replaced.insert(l.logical.clone(), old.clone());
                }
            }
            // A custom resource whose handler answers an update with another physical id has made a new resource: the old one
            // is deleted at cleanup (or put back by a rollback), as a replaced resource's is.
            Step::Update => {
                if let Some(old) = left_behind(l, made) {
                    self.replaced.insert(l.logical.clone(), old.clone());
                    self.renamed.insert(l.logical.clone());
                }
            }
            Step::Import => {}
        }
    }

    async fn succeeded(
        &mut self,
        l: &Launch,
        made: Made,
        note: Option<String>,
        held: &mut Vec<Draft>,
    ) {
        let verb = self.verb(l);
        let res = Res {
            ty: l.ty.clone(),
            physical: Some(made.physical.clone()),
            status: verb.done,
            reason: note.clone(),
            updated_ms: self.runner.clock.now_ms(),
            props: l.props.to_string(),
            attrs: Value::Object(made.attrs.clone()).to_string(),
            metadata: self
                .w
                .declared(&l.logical)
                .and_then(|r| r.get("Metadata"))
                .map(Value::to_string),
            description: None,
            skipped: matches!(l.class, Class::Skip(_)),
        };
        self.note_step(l, &made);
        self.w.resources.insert(l.logical.clone(), res.clone());
        let event =
            |status: Status, reason: Option<String>, detailed: Option<DetailedStatus>| Draft {
                logical: l.logical.clone(),
                physical: made.physical.clone(),
                ty: l.ty.clone(),
                status,
                reason,
                props: Some(l.props.to_string()),
                detailed,
            };
        let mut events = Vec::new();
        if l.step != Step::Update && !launch::takes_signals(l) {
            events.push(event(
                verb.begun,
                Some("Resource creation Initiated".into()),
                None,
            ));
        }
        let complete = event(verb.done, note, None);
        let mut shown = res.clone();
        if l.step == Step::Create && launch::eventually_consistent(&l.ty) && !self.rolling_back {
            events.push(event(
                verb.begun,
                Some("Eventual consistency check initiated".into()),
                Some(DetailedStatus::ConfigurationComplete),
            ));
            held.push(complete);
            shown.status = Status::CreateInProgress;
        } else {
            events.push(complete);
        }
        self.runner
            .report(Progress {
                stack_id: self.job.stack_id.clone(),
                events,
                resources: vec![(l.logical.clone(), Some(shown))],
                ..Progress::default()
            })
            .await;
    }

    /// Records a failed step. `made` is the physical id of what a create had made before it failed: the stack keeps it, so
    /// the rollback (or a later delete of the stack) removes it through its service like any resource this operation made.
    async fn failed_with(&mut self, l: &Launch, why: String, made: Option<String>) {
        let verb = self.verb(l);
        self.failed
            .push((l.logical.clone(), l.step == Step::Create));
        let mut res = l.old.clone().unwrap_or_default();
        res.ty = l.ty.clone();
        res.status = verb.failed;
        res.reason = Some(why.clone());
        res.updated_ms = self.runner.clock.now_ms();
        if l.step == Step::Update && !l.props.is_null() {
            // What was attempted is what a rollback puts back from.
            res.props = l.props.to_string();
        }
        if matches!(l.step, Step::Create | Step::Import) {
            res.props = l.props.to_string();
            res.physical.clone_from(&made);
            if made.is_some() {
                self.created.insert(l.logical.clone());
            }
        }
        if l.step == Step::Replace
            && let Some(physical) = made
        {
            self.remove_half_made(l, physical).await;
        }
        self.w.resources.insert(l.logical.clone(), res.clone());
        let draft = Draft {
            logical: l.logical.clone(),
            physical: res.physical.clone().unwrap_or_default(),
            ty: l.ty.clone(),
            status: verb.failed,
            reason: Some(why),
            props: Some(l.props.to_string()),
            detailed: None,
        };
        self.runner
            .report(Progress {
                stack_id: self.job.stack_id.clone(),
                events: vec![draft],
                resources: vec![(l.logical.clone(), Some(res))],
                ..Progress::default()
            })
            .await;
    }

    /// A resource that fails before it is started (its properties do not resolve, or it cannot be replaced).
    async fn fail_early(&mut self, name: &str, why: String) {
        let ty = self.w.type_of(name);
        let old = self.w.resources.get(name).cloned();
        let step = if old.as_ref().is_some_and(|o| o.physical.is_some()) {
            Step::Update
        } else {
            Step::Create
        };
        let l = Launch {
            logical: name.to_owned(),
            ty,
            step,
            props: Value::Null,
            old,
            class: Class::Map,
            creation: None,
        };
        let verb = self.verb(&l);
        self.runner
            .events(
                &self.job.stack_id,
                vec![Draft {
                    logical: name.to_owned(),
                    physical: String::new(),
                    ty: l.ty.clone(),
                    status: verb.begun,
                    reason: None,
                    props: None,
                    detailed: None,
                }],
            )
            .await;
        self.failed_with(&l, why, None).await;
    }

    /// Deletes the new resource a replacement made before it failed. The stack still records the old one, which the rollback
    /// keeps, so nothing else would ever remove the new one.
    async fn remove_half_made(&self, l: &Launch, physical: String) {
        let half = Res {
            ty: l.ty.clone(),
            physical: Some(physical),
            props: l.props.to_string(),
            ..Res::default()
        };
        let rc = launch::context(&self.runner, &self.job, &l.logical, &l.ty);
        if let Err(e) = res::delete(&rc, &half).await {
            tracing::warn!(
                "cloudformation: stack {}: the half-made replacement of {} could not be removed: {e}",
                self.job.stack_name,
                l.logical
            );
        }
    }
}

/// The statuses a resource's step goes through: begun, done, failed.
#[derive(Clone, Copy, Debug)]
struct Verb {
    begun: Status,
    done: Status,
    failed: Status,
}

/// The resource an update left behind: a custom resource's old one, when its handler answered with another physical id.
fn left_behind<'a>(l: &'a Launch, made: &Made) -> Option<&'a Res> {
    l.old.as_ref().filter(|old| {
        crate::custom::is_custom(&l.ty)
            && old
                .physical
                .as_deref()
                .is_some_and(|was| was != made.physical)
    })
}
