//! Sending an event through a bus: archive it, find the enabled rules whose pattern matches it, and deliver it to each of their
//! targets.
//!
//! **Delivery is after the answer, as on AWS**: `PutEvents` answers once its events are accepted, and the targets are invoked
//! afterwards (the API reference: "EventBridge ... invokes the targets" after the event is received; a failed invocation is retried by
//! the target's `RetryPolicy` and then sent to its dead-letter queue). An accepted event is written to disk before the answer
//! (`Pending`), and the region's timer, told by that answer that work is due now, asks the actor to run it. Nothing waits when nothing
//! is pending, and an event accepted before a stop is delivered when the service next starts. An event for another region is handed
//! to a task so two regions never wait on each other; an API destination's HTTP call is a task too (`deliver_http.rs`). An event bus
//! target of this region puts the event on that bus too, up to a limit that stops a loop.

use std::collections::VecDeque;

use aws_wire::ApiError;
use aws_wire::service::Caller;
use serde_json::{Value, json};

use crate::core::Core;
use crate::deliver::{Delivery, Outcome};
use crate::errors::no_bus;
use crate::event::Event;
use crate::input::{self, Names};
use crate::model::{Pending, Who, key};
use crate::pattern;

/// How many buses one event may be forwarded across before the rest are dropped (a bus that targets itself would otherwise never end).
const MAX_FORWARDS: usize = 32;

impl Core {
    /// Accepts `event` for bus `bus` of `account` in `region`: it runs through the bus after the answer (`deliver_pending`).
    ///
    /// # Errors
    /// `ResourceNotFoundException` when the bus is not there.
    pub(crate) fn send_to_bus(
        &mut self,
        caller: &Caller,
        region: &str,
        account: &str,
        bus: &str,
        event: Event,
    ) -> Result<(), ApiError> {
        // An event for a bus of another region waits like any other, under the bus's ARN: it is on disk before the caller is
        // answered, and handed to that region when its turn comes.
        let elsewhere = (region != caller.region)
            .then(|| format!("arn:aws:events:{region}:{account}:event-bus/{bus}"));
        if elsewhere.is_none() {
            self.ensure_default(account, region);
            if self.buses.get(&key(account, &[bus])).is_none() {
                return Err(no_bus(bus));
            }
        }
        let bus = elsewhere.as_deref().unwrap_or(bus);
        let key = self.next_key();
        self.pending.insert(
            key,
            Pending {
                account: account.to_owned(),
                bus: bus.to_owned(),
                event,
                caller: Who::from(caller),
            },
        );
        Ok(())
    }

    /// Runs every accepted event through its bus, in the order they were accepted.
    pub(crate) async fn deliver_pending(&mut self) {
        let keys: Vec<String> = self.pending.iter().map(|(k, _)| k.to_owned()).collect();
        for k in keys {
            let Some(p) = self.pending.remove(&k) else {
                continue;
            };
            let caller = p.caller.caller(self.endpoint());
            match bus_elsewhere(&p.bus, &caller.region) {
                Some((region, bus)) => {
                    self.forward_to_region(&caller, region, &p.account, bus, &p.event);
                }
                None => {
                    self.publish(&caller, &p.account, &p.bus, p.event, None)
                        .await;
                }
            }
        }
    }

    /// Now, when an accepted event waits: its delivery is due at once.
    pub(crate) fn next_pending(&self) -> Option<i64> {
        (!self.pending.is_empty()).then(|| self.now_ms())
    }

    /// Runs the event through the bus and every bus it is forwarded to. `only` limits delivery to the rules with those ARNs (a replay
    /// that names rules).
    pub(crate) async fn publish(
        &mut self,
        caller: &Caller,
        account: &str,
        bus: &str,
        event: Event,
        only: Option<&[String]>,
    ) {
        let mut queue = VecDeque::from([(account.to_owned(), bus.to_owned(), event)]);
        let mut forwards = 0;
        while let Some((account, bus, event)) = queue.pop_front() {
            self.archive_event(&account, &bus, &event);
            for d in self.matching(&account, &bus, &event, only) {
                let Some(next) = self.attempt(d, 1, caller).await else {
                    continue;
                };
                if forwards < MAX_FORWARDS {
                    forwards += 1;
                    queue.push_back(next);
                } else {
                    tracing::warn!("an event reached the forwarding limit and was not sent on");
                }
            }
        }
    }

    /// Sends one delivery. A target that is an event bus of this region comes back as the bus to put the event on next.
    pub(crate) async fn attempt(
        &mut self,
        d: Delivery,
        tries: u32,
        caller: &Caller,
    ) -> Option<(String, String, Event)> {
        match self.send(&d, caller).await {
            Outcome::Sent | Outcome::Handed => None,
            Outcome::Forward {
                region,
                account,
                bus,
            } if region == caller.region => Some((account, bus, d.event)),
            Outcome::Forward {
                region,
                account,
                bus,
            } => {
                self.forward_to_region(caller, &region, &account, &bus, &d.event);
                None
            }
            Outcome::NotLocal(why) => {
                tracing::warn!(rule = %d.rule_arn, target = %d.target.id, "not delivered: {why}");
                None
            }
            Outcome::Failed(why) => {
                self.failed(d, why, tries, caller).await;
                None
            }
        }
    }

    /// The deliveries of `event` to the enabled rules of the bus whose pattern it matches.
    fn matching(
        &mut self,
        account: &str,
        bus: &str,
        event: &Event,
        only: Option<&[String]>,
    ) -> Vec<Delivery> {
        let keys: Vec<String> = self
            .rules
            .with_prefix(&key(account, &[bus, ""]))
            .filter(|(_, r)| r.enabled && r.pattern.is_some() && !r.targets.is_empty())
            .filter(|(_, r)| only.is_none_or(|o| o.contains(&r.arn)))
            .map(|(k, _)| k.to_owned())
            .collect();
        let doc = event.doc();
        let text = event.text();
        let mut out = Vec::new();
        for k in keys {
            if self
                .pattern_of(&k)
                .is_some_and(|p| pattern::matches(p, &doc))
            {
                out.extend(self.deliveries_for(&k, event, &doc, &text));
            }
        }
        out
    }

    /// One delivery per target of the rule. A target whose input settings leave nothing to send is skipped.
    pub(crate) fn deliveries_for(
        &self,
        rule_key: &str,
        event: &Event,
        doc: &Value,
        text: &str,
    ) -> Vec<Delivery> {
        let Some(rule) = self.rules.get(rule_key) else {
            return Vec::new();
        };
        let ingestion = aws_core::time::format_iso8601_secs(self.now_ms().div_euclid(1000));
        let names = Names {
            rule_arn: &rule.arn,
            rule_name: &rule.name,
            ingestion_time: &ingestion,
        };
        rule.targets
            .iter()
            .filter_map(|t| {
                let spec: Value = serde_json::from_str(&t.json).unwrap_or(Value::Null);
                let Some(payload) = input::shape(&spec, doc, text, &names) else {
                    tracing::warn!(rule = %rule.arn, target = %t.id, "the target's InputPath found nothing in the event; nothing was sent");
                    return None;
                };
                Some(Delivery {
                    rule_arn: rule.arn.clone(),
                    rule_name: rule.name.clone(),
                    target: t.clone(),
                    spec,
                    payload,
                    event: event.clone(),
                })
            })
            .collect()
    }

    /// Hands the event to the service of another region as a `PutEvents` from EventBridge, off this actor (two regions that
    /// forward to each other must not each wait for the other).
    fn forward_to_region(
        &self,
        caller: &Caller,
        region: &str,
        account: &str,
        bus: &str,
        event: &Event,
    ) {
        let Some(peers) = self.peers.clone() else {
            return;
        };
        let mut as_there = caller.clone();
        as_there.region = region.to_owned();
        as_there.account_id = account.to_owned();
        let entry = json!({"Entries": [{
            "EventBusName": bus, "Source": event.source, "DetailType": event.detail_type,
            "Detail": event.detail.to_string(), "Resources": event.resources,
            "Time": event.time_ms as f64 / 1000.0,
        }]});
        self.tasks.spawn(async move {
            if let Err(e) = peers
                .call("events", &as_there, "events", "PutEvents", &entry)
                .await
            {
                tracing::warn!(
                    "EventBridge could not forward an event to another region: {}",
                    e.message
                );
            }
        });
    }
}

/// The region and name of the bus a waiting event is for, when it was accepted for a bus of another region than `here` (it
/// waits under the bus's ARN; a bus of this region waits under its name).
fn bus_elsewhere<'a>(bus: &'a str, here: &str) -> Option<(&'a str, &'a str)> {
    let rest = bus.strip_prefix("arn:aws:events:")?;
    let (region, rest) = rest.split_once(':')?;
    let (_, name) = rest.split_once(":event-bus/")?;
    (region != here).then_some((region, name))
}
