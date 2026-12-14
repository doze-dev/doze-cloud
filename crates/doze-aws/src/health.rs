//! What is wrong with the running server, said to doze when doze started it with a health channel (the module's plan sets
//! `notify`). One condition, `outbound_tls_unavailable`: the TLS configuration for calls out over `https://` is built on the first
//! such call and kept as built (`aws_webhook`, its one owner), so when it cannot be built (no trusted root: the machine's trust
//! store could not be read) every SNS https subscription, API destination, API Gateway HTTP integration, JWT key fetch and SES
//! relay over TLS fails until the process starts again. It is raised the moment the first call finds that out, and never cleared
//! while the process runs: a restart, which doze offers as the fix, reads the trust store again, and the conditions go with the
//! process.
//!
//! Run by hand, or by a doze too old to hand a channel, nothing is started and nothing is said. No timer: the task waits on the
//! client's build, which a process that never calls out over https never does.

use doze_module::health::{Condition, Fix, Reporter};
use doze_runtime::Tasks;

/// The condition's id.
pub(crate) const OUTBOUND_TLS: &str = "outbound_tls_unavailable";
/// The page that says what the condition means and what mends it.
const DOC: &str = "https://github.com/doze-dev/doze-cloud/blob/main/README.md#health";

/// The reporter for the channel doze started this process with, if it did. Taken once, early: on Unix it points stdin at the
/// null device, so nothing this process starts (a Lambda runtime) inherits the channel.
pub(crate) fn channel() -> Reporter {
    Reporter::from_doze()
}

/// Starts saying the server's health on `tasks`, if there is a channel to say it on.
pub(crate) fn report(reporter: Reporter, tasks: &Tasks) {
    if !reporter.connected() {
        return;
    }
    let stopping = tasks.stopping();
    tasks.spawn(async move {
        let mut said = Said::default();
        tokio::select! {
            built = aws_webhook::tls_built() => tell(&reporter, said.next(condition(built.err().as_deref()))),
            () = stopping.cancelled() => {}
        }
    });
}

/// Says `change` on the channel.
fn tell(reporter: &Reporter, change: Option<Change>) {
    match change {
        Some(Change::Raise(c)) => reporter.raise(c),
        Some(Change::Clear) => reporter.clear(OUTBOUND_TLS),
        None => {}
    }
}

/// The condition for why outbound TLS could not be built; `None` when it was.
pub(crate) fn condition(failed: Option<&str>) -> Option<Condition> {
    let why = failed?;
    Some(
        Condition::bad(OUTBOUND_TLS, "Calls out over https fail")
            .detail(format!(
                "SNS https subscriptions, API destinations, API Gateway HTTP integrations, JWT key fetches and the SES relay \
                 fail until doze-cloud restarts and reads the machine's trusted certificates again. The cause: {why}"
            ))
            .fix(Fix::Restart)
            .doc(DOC),
    )
}

/// What to tell the reporter.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Change {
    Raise(Condition),
    Clear,
}

/// What was last said, so that only a change is said: the same condition again says nothing, and a clear says something only
/// after a raise.
#[derive(Debug, Default)]
pub(crate) struct Said {
    now: Option<Condition>,
}

impl Said {
    /// The change from what was said to `wanted`, if there is one.
    pub(crate) fn next(&mut self, wanted: Option<Condition>) -> Option<Change> {
        if self.now == wanted {
            return None;
        }
        self.now.clone_from(&wanted);
        Some(wanted.map_or(Change::Clear, Change::Raise))
    }
}

#[cfg(test)]
#[path = "health_tests.rs"]
mod tests;
