//! A service's own log lines, written to CloudWatch Logs over the bus: EventBridge to a log group, a Lambda function's output, an
//! API's access log, a state machine's history, a container's output.
//!
//! The stream (and, for a service that makes it, the group) is made the first time it is written to. Whether it is there already is
//! looked up first and remembered, so no write tries to make what exists: that is refused, and a refusal in the console's Live
//! record that no app caused reads as a fault of the app's.

use std::collections::HashSet;

use aws_wire::ApiError;
use aws_wire::service::Caller;
use serde_json::{Value, json};
use tokio::sync::Mutex;

use crate::Peers;

/// The most groups and streams remembered; past it all are forgotten, which costs each a look the next time it is written to.
const MOST_KNOWN: usize = 4096;

/// The groups and streams known to be there. The lock is held while one is made, so two writers do not both make it.
#[derive(Default)]
pub(crate) struct Known(Mutex<HashSet<String>>);

/// Where a service's log lines go.
#[derive(Debug, Clone, Copy)]
pub struct LogStream<'a> {
    pub group: &'a str,
    pub stream: &'a str,
    /// The service makes the group too (Lambda's, an API's execution log); otherwise the group is the user's, and a missing one is
    /// the error `ResourceNotFoundException`.
    pub makes_group: bool,
}

impl LogStream<'_> {
    fn group_key(&self, caller: &Caller) -> String {
        format!("{}/{}/{}", caller.account_id, caller.region, self.group)
    }

    /// A name holds no control character, so the separator keeps a group `a/b` apart from the stream `b` of `a`.
    fn stream_key(&self, caller: &Caller) -> String {
        format!("{}\n{}", self.group_key(caller), self.stream)
    }
}

impl Peers {
    /// Makes `to`'s stream (and group, when the service makes it) unless it is there, as service `acting` for `caller`.
    ///
    /// # Errors
    /// CloudWatch Logs' refusal, or that it is not running.
    pub async fn make_log_stream(
        &self,
        acting: &str,
        caller: &Caller,
        to: LogStream<'_>,
    ) -> Result<(), ApiError> {
        let mut known = self.log_streams.0.lock().await;
        let (group, stream) = (to.group_key(caller), to.stream_key(caller));
        if known.contains(&stream) {
            return Ok(());
        }
        if known.len() >= MOST_KNOWN {
            known.clear();
        }
        if to.makes_group && !known.contains(&group) {
            let look = json!({"logGroupNamePrefix": to.group, "limit": 1});
            let make = json!({"logGroupName": to.group});
            self.make_unless_there(
                acting,
                caller,
                ("DescribeLogGroups", &look, "/logGroups/0/logGroupName"),
                to.group,
                ("CreateLogGroup", &make),
            )
            .await?;
            known.insert(group);
        }
        let look = json!({"logGroupName": to.group, "logStreamNamePrefix": to.stream, "limit": 1});
        let make = json!({"logGroupName": to.group, "logStreamName": to.stream});
        self.make_unless_there(
            acting,
            caller,
            ("DescribeLogStreams", &look, "/logStreams/0/logStreamName"),
            to.stream,
            ("CreateLogStream", &make),
        )
        .await?;
        known.insert(stream);
        Ok(())
    }

    /// Writes `events` (`[{"timestamp", "message"}]`) to `to`, made first when it is not there.
    ///
    /// # Errors
    /// CloudWatch Logs' refusal, or that it is not running.
    pub async fn put_log_events(
        &self,
        acting: &str,
        caller: &Caller,
        to: LogStream<'_>,
        events: Vec<Value>,
    ) -> Result<(), ApiError> {
        self.make_log_stream(acting, caller, to).await?;
        let put =
            json!({"logGroupName": to.group, "logStreamName": to.stream, "logEvents": events});
        let Err(e) = self
            .call(acting, caller, "logs", "PutLogEvents", &put)
            .await
        else {
            return Ok(());
        };
        if e.code != "ResourceNotFoundException" {
            return Err(e);
        }
        // Deleted since it was made: it is made again, and the lines are not lost.
        {
            let mut known = self.log_streams.0.lock().await;
            known.remove(&to.group_key(caller));
            known.remove(&to.stream_key(caller));
        }
        self.make_log_stream(acting, caller, to).await?;
        self.call(acting, caller, "logs", "PutLogEvents", &put)
            .await
            .map(drop)
    }

    /// Makes `name` with `make` unless `look` finds it: the first of the names that begin with it, in name order, is the name itself
    /// when it is there. The look is doze's own, not a call AWS's service makes, so a watcher is not told of it; when it fails (the
    /// stream's group is not there) the making says why.
    async fn make_unless_there(
        &self,
        acting: &str,
        caller: &Caller,
        (look, look_for, at): (&str, &Value, &str),
        name: &str,
        (make, body): (&str, &Value),
    ) -> Result<(), ApiError> {
        let found = crate::seen::untold(self.call(acting, caller, "logs", look, look_for)).await;
        if found.is_ok_and(|v| v.pointer(at).and_then(Value::as_str) == Some(name)) {
            return Ok(());
        }
        match self.call(acting, caller, "logs", make, body).await {
            Err(e) if e.code != "ResourceAlreadyExistsException" => Err(e),
            _ => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests;
