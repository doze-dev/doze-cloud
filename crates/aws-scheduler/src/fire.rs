//! Firing: the actor works out which schedules are due, records their next fire, deletes the ones that completed with
//! `ActionAfterCompletion: DELETE`, and hands back the invocations, which are made off the actor (`deliver`).
//!
//! The next fire of every schedule is kept on its record, so a region that was reaped and opened again for its timer, or a process
//! that restarted, knows what was due. After a restart a recurring schedule does not replay the fires it missed (AWS does not);
//! a one-time schedule that came due while the process was down fires then, once.

use aws_wire::ApiError;
use serde_json::{Value, json};

use crate::core::Core;
use crate::errors::no_schedule;
use crate::model::{Schedule, key};

/// The code of the refusal that says a schedule has nothing to fire (its message is the words for why).
pub(crate) const NOTHING: &str = "NothingToFire";

/// One invocation of a schedule's target.
#[derive(Clone, Debug)]
pub(crate) struct Invocation {
    pub(crate) schedule_arn: String,
    pub(crate) account: String,
    pub(crate) region: String,
    /// The target as stored (with its retry policy and dead-letter queue).
    pub(crate) target: Value,
    /// The time it was scheduled for: `<aws.scheduler.scheduled-time>`.
    pub(crate) scheduled_ms: i64,
    /// `<aws.scheduler.execution-id>`: sixteen hex digits.
    pub(crate) execution_id: String,
    /// The attempts that failed before this process (or this firing) took it up.
    pub(crate) tries: u32,
}

impl Invocation {
    fn of(s: &Schedule, region: &str, at: i64) -> Result<Self, aws_seal::random::NoRandomness> {
        let id = aws_seal::random::hex(8)?;
        Ok(Self {
            schedule_arn: s.arn.clone(),
            account: s.account.clone(),
            region: region.to_owned(),
            target: serde_json::from_str(&s.target).unwrap_or(Value::Null),
            scheduled_ms: at,
            execution_id: id,
            tries: 0,
        })
    }
}

impl Core {
    /// The earliest time any schedule fires.
    pub(crate) fn next_due(&self) -> Option<i64> {
        self.schedules.iter().filter_map(|(_, s)| s.next_ms).min()
    }

    /// Fires every schedule whose time has come.
    pub(crate) fn tick(&mut self) {
        let now = self.now_ms();
        for k in self.due_keys(now) {
            self.fire_one(&k, now);
        }
    }

    /// After a restart: what an earlier run fired and did not finish is handed out again; one-time schedules that came due fire; recurring ones are planned again from now.
    pub(crate) fn resume(&mut self) {
        self.owed_again();
        let now = self.now_ms();
        for k in self.due_keys(now) {
            let Some(s) = self.schedules.get(&k) else {
                continue;
            };
            if aws_cron::parse_scheduler(&s.expression).is_ok_and(|e| e.is_once()) {
                self.fire_one(&k, now);
            } else {
                let next = crate::plan::next(s, now);
                if let Some(s) = self.schedules.get_mut(&k) {
                    s.next_ms = next;
                }
            }
        }
    }

    fn due_keys(&self, now: i64) -> Vec<String> {
        self.schedules
            .iter()
            .filter(|(_, s)| s.next_ms.is_some_and(|at| at <= now))
            .map(|(k, _)| k.to_owned())
            .collect()
    }

    /// Fires one schedule for its due time, plans its next fire, and deletes it if it is complete and asks to be.
    fn fire_one(&mut self, k: &str, now: i64) {
        let Some(s) = self.schedules.get(k) else {
            return;
        };
        let at = s.next_ms.unwrap_or(now);
        let next = crate::plan::next(s, now.max(at));
        match Invocation::of(s, &self.region, at) {
            Ok(fired) => self.owe(fired),
            Err(e) => {
                // The schedule stays due: the next tick tries again.
                tracing::warn!("scheduler: {k} did not fire: {e}");
                return;
            }
        }
        self.settle(k, next);
    }

    fn settle(&mut self, k: &str, next: Option<i64>) {
        let complete = next.is_none();
        if complete && self.schedules.get(k).is_some_and(|s| s.delete_after) {
            self.schedules.remove(k);
        } else if let Some(s) = self.schedules.get_mut(k) {
            s.next_ms = next;
        }
    }

    /// The local hook: fires a schedule now, enabled or not. A one-time schedule's fire is its one fire (it completes, and is deleted
    /// if it asks to be); a recurring schedule gets one extra invocation and keeps its plan.
    pub(crate) fn fire_now(
        &mut self,
        account: Option<&str>,
        group: &str,
        name: &str,
    ) -> Result<Value, ApiError> {
        let suffix = format!("/{group}/{name}");
        let k = match account {
            Some(a) => Some(key(a, &[group, name])).filter(|k| self.schedules.get(k).is_some()),
            None => self
                .schedules
                .iter()
                .map(|(k, _)| k)
                .find(|k| k.ends_with(&suffix))
                .map(str::to_owned),
        };
        let Some(k) = k else {
            return Err(no_schedule(name));
        };
        let now = self.now_ms();
        let Some(s) = self.schedules.get(&k) else {
            return Err(ApiError::internal("the schedule went away"));
        };
        let once = aws_cron::parse_scheduler(&s.expression).is_ok_and(|e| e.is_once());
        let fired = Invocation::of(s, &self.region, now)?;
        self.owe(fired);
        if once {
            self.settle(&k, None);
        }
        Ok(Value::Null)
    }

    /// The console's Lab: fires the schedule now, when its timer would fire it at all. A disabled schedule holds no fire, and one
    /// whose last fire has passed has none left; both are `NOTHING`, with the words. Otherwise it is [`Core::fire_now`]: the same
    /// invocation as the hook makes and the timer hands out, a recurring schedule keeping its plan and a one-time one completing.
    /// Answers what the schedule has left: `{"next_ms": ..., "once": ..., "removed": ...}`.
    pub(crate) fn fire_checked(
        &mut self,
        account: &str,
        group: &str,
        name: &str,
    ) -> Result<Value, ApiError> {
        let k = key(account, &[group, name]);
        let now = self.now_ms();
        let Some(s) = self.schedules.get(&k) else {
            return Err(no_schedule(name));
        };
        let label = if group == crate::model::DEFAULT_GROUP {
            name.to_owned()
        } else {
            format!("{group}/{name}")
        };
        let once = aws_cron::parse_scheduler(&s.expression).is_ok_and(|e| e.is_once());
        if !s.enabled {
            return Err(nothing(format!(
                "{label} is disabled: its timer holds no fire, and a disabled schedule does not invoke its target. Enable it first (UpdateSchedule with State ENABLED)."
            )));
        }
        if s.next_ms.is_none() {
            let why = if once {
                "it is a one-time schedule and its one fire has already happened (it is kept because ActionAfterCompletion is NONE)"
            } else if s.end_ms.is_some_and(|end| end <= now) {
                "its EndDate has passed"
            } else {
                "its expression has no time left"
            };
            return Err(nothing(format!(
                "{label} has no fire left: {why}, so its timer is not running."
            )));
        }
        self.fire_now(Some(account), group, name)?;
        let left = self.schedules.get(&k);
        Ok(
            json!({"next_ms": left.and_then(|s| s.next_ms), "once": once, "removed": left.is_none()}),
        )
    }
}

fn nothing(why: String) -> ApiError {
    ApiError::new(409, NOTHING, why)
}
