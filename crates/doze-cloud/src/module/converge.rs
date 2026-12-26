//! Converge: the declared resources (`template.rs`) kept as one CloudFormation stack, `doze`, on the instance's own
//! CloudFormation: created on the first converge, then updated through a change set, so only what changed is touched
//! and an unchanged doze.hcl changes nothing. A declared resource that is already there under its name (a block taken
//! out and put back, or what a converge made before it was killed) is taken over with its data and settings as they
//! are. A failure names the resources that failed and why, from the stack's events; CloudFormation has rolled the stack
//! back by then, so a converge never leaves half of a change made.

use std::time::{Duration, Instant};

use doze_module::caps::{Converge, Objects};
use doze_module::proto::msg::error::{Error, ErrorKind};
use doze_module::proto::msg::instance::{Object, Toolchain};
use doze_module::{Cx, Result, help};

use super::spec::AwsSpec;
use super::{Aws, backend, code};
use crate::cfn::{Cfn, CfnError};
use crate::client::Client;

/// The stack the module keeps.
pub(crate) const STACK: &str = "doze";
/// How long one create or update may take.
const SETTLE: Duration = Duration::from_secs(300);
const POLL: Duration = Duration::from_millis(250);

fn failed(e: &CfnError) -> Error {
    let kind = match e {
        CfnError::Api { .. } => ErrorKind::Invalid,
        CfnError::Wire(_) => ErrorKind::Unavailable,
    };
    Error::new(kind, format!("keeping the aws stack: {e}"))
}

fn client_of(addr: &str, region: &str) -> Result<Client> {
    Client::new(&format!("http://{addr}"), region, "test", "test")
        .map_err(|e| Error::new(ErrorKind::Internal, e))
}

impl Converge for Aws {
    async fn converge(&self, cx: &Cx<AwsSpec>, _tc: &Toolchain) -> Result<()> {
        let addr = backend(&cx.instance)?;
        let empty = super::declared_nothing(&cx.spec);
        let (spec, dir) = (cx.spec.clone(), cx.instance.dir.clone());
        let region = cx.spec.region().to_owned();
        let run = move || -> Result<()> {
            let client = client_of(&addr, &region)?;
            let packages =
                code::packages(&spec, &dir).map_err(|e| Error::new(ErrorKind::Invalid, e))?;
            code::upload(&client, &packages).map_err(|e| Error::new(ErrorKind::Unavailable, e))?;
            let body = super::template::template(&spec, &code::keys(&packages)).to_string();
            apply(&Cfn::new(client.clone()), &body, empty)?;
            code::sweep(&client, &packages);
            Ok(())
        };
        tokio::task::spawn_blocking(run)
            .await
            .map_err(|e| Error::new(ErrorKind::Internal, format!("converge: {e}")))?
    }
}

/// Creates or updates the stack to `body`. With nothing declared and no stack yet, there is nothing to do.
fn apply(cfn: &Cfn, body: &str, empty: bool) -> Result<()> {
    let mut stack = cfn.stack(STACK).map_err(|e| failed(&e))?;
    if let Some(s) = &stack
        && s.status.ends_with("_IN_PROGRESS")
    {
        settle(cfn)?;
        stack = cfn.stack(STACK).map_err(|e| failed(&e))?;
    }
    let there = match &stack {
        Some(s) => unstick(cfn, &s.status)?,
        None => false,
    };
    match (there, empty) {
        (false, true) => Ok(()),
        (false, false) => change(cfn, body, true),
        (true, _) => change(cfn, body, false),
    }
}

/// Creates the stack (`create`) or updates it, through a change set that takes over what is already there under a declared
/// name: a block taken out of doze.hcl keeps its resource, and putting it back must find it, not refuse it.
fn change(cfn: &Cfn, body: &str, create: bool) -> Result<()> {
    // A name of its own per converge: a stack keeps its executed change sets' names.
    let now = aws_core::time::now_ms();
    let set = format!("doze-{now}");
    let id = cfn
        .create_adopting_change_set(STACK, &set, body, create)
        .map_err(|e| failed(&e))?;
    let started = Instant::now();
    let changes = loop {
        let c = cfn.change_set(&id).map_err(|e| failed(&e))?;
        if !matches!(c.status.as_str(), "CREATE_PENDING" | "CREATE_IN_PROGRESS") {
            break c;
        }
        if started.elapsed() > SETTLE {
            cfn.delete_change_set(&id).ok();
            return Err(Error::new(
                ErrorKind::TimedOut,
                "the change set never settled",
            ));
        }
        std::thread::sleep(POLL);
    };
    if changes.status == "FAILED" {
        cfn.delete_change_set(&id).ok();
        if changes.reason.contains("didn't contain changes")
            || changes.reason.contains("No updates")
        {
            return Ok(());
        }
        return Err(Error::new(
            ErrorKind::Invalid,
            format!("keeping the aws stack: {}", changes.reason),
        ));
    }
    let seen = seen(cfn);
    cfn.execute_change_set_clean(&id).map_err(|e| failed(&e))?;
    let want = if create {
        "CREATE_COMPLETE"
    } else {
        "UPDATE_COMPLETE"
    };
    outcome(cfn, &settle(cfn)?, want, &seen)
}

/// Moves on a stack a converge cannot update (a first create that failed, an update or delete a stop cut short,
/// which doze-cloud marks failed when it starts again); whether the stack is still there to update.
fn unstick(cfn: &Cfn, status: &str) -> Result<bool> {
    let call = |action: &str| cfn.stack_call(action, STACK).map_err(|e| failed(&e));
    match status {
        // Nothing to keep: a create that never finished, or a stack half deleted. AWS makes you delete it.
        "ROLLBACK_COMPLETE" | "ROLLBACK_FAILED" | "REVIEW_IN_PROGRESS" | "CREATE_FAILED"
        | "DELETE_FAILED" => {
            cfn.delete_stack(STACK).map_err(|e| failed(&e))?;
            match settle(cfn)?.as_str() {
                "" | "DELETE_COMPLETE" => Ok(false),
                other => Err(Error::new(
                    ErrorKind::Invalid,
                    format!("the aws stack could not be cleared: it is {other}"),
                )),
            }
        }
        "UPDATE_FAILED" => {
            call("RollbackStack")?;
            settle(cfn).map(|_| true)
        }
        "UPDATE_ROLLBACK_FAILED" => {
            call("ContinueUpdateRollback")?;
            settle(cfn).map(|_| true)
        }
        _ => Ok(true),
    }
}

/// The stack's events so far, so a failure reports only what this converge did.
fn seen(cfn: &Cfn) -> Vec<String> {
    cfn.events(STACK)
        .unwrap_or_default()
        .into_iter()
        .map(|e| e.id)
        .collect()
}

/// Waits until the stack is no longer changing; its status then ("" when it is gone).
fn settle(cfn: &Cfn) -> Result<String> {
    let started = Instant::now();
    loop {
        let status = cfn
            .stack(STACK)
            .map_err(|e| failed(&e))?
            .map(|s| s.status)
            .unwrap_or_default();
        if !status.ends_with("_IN_PROGRESS") || status == "REVIEW_IN_PROGRESS" {
            return Ok(status);
        }
        if started.elapsed() > SETTLE {
            return Err(Error::new(
                ErrorKind::TimedOut,
                format!(
                    "the aws stack is still {status} after {}s",
                    SETTLE.as_secs()
                ),
            ));
        }
        std::thread::sleep(POLL);
    }
}

/// `Ok` when the stack reached `want`; otherwise what failed, from its events.
fn outcome(cfn: &Cfn, status: &str, want: &str, seen: &[String]) -> Result<()> {
    if status == want {
        return Ok(());
    }
    let events = cfn.events(STACK).unwrap_or_default();
    let why: Vec<String> = events
        .iter()
        .filter(|e| {
            e.status.ends_with("_FAILED")
                && !e.reason.is_empty()
                && e.logical != STACK
                && !seen.contains(&e.id)
        })
        .take(5)
        .map(|e| format!("{} ({}): {}", e.logical, e.kind, e.reason))
        .collect();
    let detail = if why.is_empty() {
        String::new()
    } else {
        format!(": {}", why.join("; "))
    };
    Err(Error::new(
        ErrorKind::Invalid,
        format!("the aws stack ended {status}, not {want}{detail}"),
    ))
}

impl Objects for Aws {
    /// Each declared resource, as the stack names it (its logical id) with its declaration hashed, so `doze plan` shows
    /// what a converge would create or change.
    fn objects(&self, cx: &Cx<AwsSpec>) -> Result<Vec<Object>> {
        let packages = code::packages(&cx.spec, &cx.instance.dir)
            .map_err(|e| Error::new(ErrorKind::Invalid, e))?;
        let t = super::template::template(&cx.spec, &code::keys(&packages));
        let resources = t
            .get("Resources")
            .and_then(serde_json::Value::as_object)
            .cloned()
            .unwrap_or_default();
        Ok(resources
            .iter()
            .filter(|(id, _)| id.as_str() != "DozeKept")
            .map(|(id, r)| Object {
                kind: r
                    .get("Type")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or_default()
                    .to_owned(),
                name: id.clone(),
                hash: help::object_hash(&r.to_string()),
            })
            .collect())
    }
}
