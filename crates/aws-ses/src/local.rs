//! What the actor is asked from outside the API (doze only): sent mail listed, read and removed, a bounce or complaint for a real
//! recipient made to happen, a contact unsubscribed, and the relay's outcome noted. `web.rs` reads these from HTTP.

use aws_wire::service::Caller;
use serde_json::{Value, json};

use crate::account::Count;
use crate::core::{Answer, Core};
use crate::events::{Fate, complaint};
use crate::mail::Filter;
use crate::model::{Mail, MailEvent};

/// A question for the actor.
#[derive(Debug)]
pub(crate) enum LocalCall {
    List(Filter),
    /// The recipients of the messages the filter lets through; its `limit` bounds the addresses answered.
    Recipients(Filter),
    Get(String),
    Raw(String),
    Attachment(String, usize),
    Delete(Filter),
    /// A bounce (`Permanent` or `Transient`) or a complaint (`None`) from one recipient of a sent message.
    Simulate {
        id: String,
        recipient: String,
        bounce: Option<String>,
    },
    Unsubscribe {
        list: String,
        topic: Option<String>,
        address: String,
    },
    Relayed {
        id: String,
        error: Option<String>,
    },
    Settings,
}

/// The local failures, as `{"Code", "Message"}` with a status.
pub(crate) fn refusal(status: u16, code: &str, message: &str) -> Value {
    json!({"status": status, "Code": code, "Message": message})
}

fn no_message(id: &str) -> Value {
    refusal(
        404,
        "NotFound",
        &format!("No sent message has the id {id}."),
    )
}

/// A sent message as the test endpoint and the console list it.
pub(crate) fn summary(m: &Mail) -> Value {
    let tags: serde_json::Map<String, Value> =
        m.tags.iter().map(|(k, v)| (k.clone(), json!(v))).collect();
    let outcome = m
        .events
        .iter()
        .rev()
        .find(|e| e.kind != "Send")
        .or(m.events.last())
        .map(|e| e.kind.clone());
    json!({
        "id": m.id, "region": m.region, "timestamp": aws_core::time::format_iso8601_ms(m.at_ms), "source": m.source, "from": m.from, "to": m.to,
        "cc": m.cc, "bcc": m.bcc, "replyTo": m.reply_to, "subject": m.subject, "api": m.api, "template": m.template,
        "configurationSet": m.configuration_set, "tags": tags, "size": m.size, "outcome": outcome,
        "events": m.events.iter().map(event).collect::<Vec<_>>(),
        "relay": m.relay.as_ref().map(|r| json!({"state": r.state, "to": r.to, "skipped": r.skipped, "error": r.error, "timestamp": aws_core::time::format_iso8601_ms(r.at_ms)})),
    })
}

fn event(e: &MailEvent) -> Value {
    json!({"type": e.kind, "timestamp": aws_core::time::format_iso8601_ms(e.at_ms), "recipients": e.recipients, "detail": e.detail, "publishedTo": e.published})
}

impl Core {
    /// Answers a local question.
    pub(crate) async fn local(&mut self, call: LocalCall) -> Answer {
        let mut file = None;
        let reply = match call {
            LocalCall::List(f) => {
                json!({"messages": self.sent(&f).into_iter().map(summary).collect::<Vec<_>>()})
            }
            LocalCall::Recipients(f) => self.recipients_view(&f),
            LocalCall::Get(id) => self.read_one(&id),
            LocalCall::Raw(id) => match self.sent_raw(&id) {
                Some(raw) => {
                    file = Some(("message/rfc822".to_owned(), raw));
                    json!({})
                }
                None => no_message(&id),
            },
            LocalCall::Attachment(id, n) => match self
                .sent_raw(&id)
                .and_then(|raw| crate::parse::attachment(&raw, n))
            {
                Some((_, kind, bytes)) => {
                    file = Some((kind, bytes));
                    json!({})
                }
                None => refusal(
                    404,
                    "NotFound",
                    &format!("Message {id} has no attachment {n}."),
                ),
            },
            LocalCall::Delete(f) => json!({"deleted": self.forget_sent(&f)}),
            LocalCall::Simulate {
                id,
                recipient,
                bounce,
            } => self.simulate(&id, &recipient, bounce.as_deref()),
            LocalCall::Unsubscribe {
                list,
                topic,
                address,
            } => self.unsubscribe_any(&list, topic.as_deref(), &address),
            LocalCall::Relayed { id, error } => {
                self.relayed(&id, error);
                json!({})
            }
            LocalCall::Settings => self.settings_view(),
        };
        let mut answer = self.answer(Ok(reply));
        answer.file = file;
        answer
    }

    fn read_one(&self, id: &str) -> Value {
        let (Some(m), Some(raw)) = (self.mail.get(id), self.sent_raw(id)) else {
            return no_message(id);
        };
        let mut v = summary(m);
        crate::answer::put(&mut v, "message", crate::parse::view(&raw));
        crate::answer::put(&mut v, "raw", json!(String::from_utf8_lossy(&raw)));
        v
    }

    /// A bounce or complaint from `recipient`, published as SES would, counted, and put on the suppression list when the account
    /// (or the set) suppresses for that reason. The mailbox simulator's addresses never join the list.
    fn simulate(&mut self, id: &str, recipient: &str, bounce: Option<&str>) -> Value {
        let Some(mut mail) = self.mail.get(id).cloned() else {
            return no_message(id);
        };
        let Some(address) = mail
            .destinations()
            .into_iter()
            .find(|a| crate::address::bare(a).eq_ignore_ascii_case(recipient.trim()))
        else {
            return refusal(
                400,
                "InvalidParameterValue",
                &format!("{recipient} is not a recipient of message {id}."),
            );
        };
        let now = self.now_ms();
        let (events, reason) = match bounce {
            Some(kind) => {
                let fate = if kind.eq_ignore_ascii_case("Transient") {
                    Fate::Bounced(
                        "Transient",
                        "General",
                        "4.4.7",
                        "smtp; 421 4.4.7 message expired",
                    )
                } else {
                    Fate::Bounced(
                        "Permanent",
                        "General",
                        "5.1.1",
                        "smtp; 550 5.1.1 user unknown",
                    )
                };
                let permanent = matches!(fate, Fate::Bounced("Permanent", ..));
                (
                    self.outcome(&mail, &address, &fate, now),
                    permanent.then_some("BOUNCE"),
                )
            }
            None => {
                self.count(&mail.region, Count::Complaints, 1, false);
                (vec![complaint(&address, now)], Some("COMPLAINT"))
            }
        };
        let from = mail.events.len();
        mail.events.extend(events);
        if let Some(reason) = reason {
            self.suppress_after(&mail, &address, reason);
        }
        let raw = self.sent_raw(id).unwrap_or_default();
        let caller = caller_of(&mail);
        self.publish_all(&caller, &mut mail, &raw, from);
        let out = summary(&mail);
        self.mail.insert(mail.id.clone(), mail);
        out
    }

    /// Puts `address` on the suppression list for `reason` when the account (or the message's set) suppresses for it; never an
    /// address of the mailbox simulator.
    fn suppress_after(&mut self, mail: &Mail, address: &str, reason: &str) {
        let reasons = self.suppressed_reasons(&mail.region, mail.configuration_set.as_deref());
        if crate::address::simulated(address).is_some() || !reasons.iter().any(|r| r == reason) {
            return;
        }
        let feedback = mail
            .events
            .last()
            .and_then(|e| e.detail.get("feedbackId"))
            .and_then(Value::as_str)
            .map(str::to_owned);
        self.suppress(
            &mail.region,
            address,
            reason,
            (Some(mail.id.clone()), feedback),
        );
    }

    fn unsubscribe_any(&mut self, list: &str, topic: Option<&str>, address: &str) -> Value {
        let regions: Vec<String> = self
            .lists
            .iter()
            .filter(|(_, l)| l.name == list)
            .filter_map(|(k, _)| k.split_once('/').map(|(r, _)| r.to_owned()))
            .collect();
        let done = regions
            .iter()
            .any(|r| self.unsubscribe(r, (list, topic), address));
        if done {
            json!({"unsubscribed": true, "list": list, "topic": topic, "address": address})
        } else {
            refusal(
                404,
                "NotFound",
                &format!("{address} is not a contact on list {list}."),
            )
        }
    }

    /// `{"recipients": [{address, count, latest}], "messages": n, "more": bool}`: at most the filter's `limit` addresses
    /// (1,000 without one), the newest first. It reads only the kept summaries, which the store bounds.
    fn recipients_view(&self, f: &Filter) -> Value {
        let (all, messages) = self.sent_recipients(f);
        let most = f.limit.unwrap_or(1000);
        let more = all.len() > most;
        let shown: Vec<Value> = all
            .into_iter()
            .take(most)
            .map(|r| json!({"address": r.address, "count": r.count, "latest": aws_core::time::format_iso8601_ms(r.latest_ms)}))
            .collect();
        json!({"recipients": shown, "messages": messages, "more": more})
    }

    fn settings_view(&self) -> Value {
        let s = &self.settings;
        let relay = s.relay.as_ref().map(|r| {
            json!({"host": r.host, "port": r.port, "security": format!("{:?}", r.security).to_lowercase(),
                "username": r.username, "password": r.password.is_some(), "allow": r.allow})
        });
        // What the relay last did: the newest kept message it acted on (gone when that message is).
        let last = self.sent(&Filter::default()).into_iter().find_map(|m| {
            m.relay.as_ref().map(|r| {
                json!({"id": m.id, "subject": m.subject, "state": r.state, "to": r.to, "skipped": r.skipped,
                    "error": r.error, "timestamp": aws_core::time::format_iso8601_ms(r.at_ms)})
            })
        });
        json!({"sandbox": s.sandbox, "maxMessages": s.max_messages, "maxBytes": s.max_bytes, "relay": relay,
            "kept": self.mail.len(), "keptBytes": self.mail_bytes, "lastRelay": last, "setIn": s.set_in})
    }
}

/// SES acting for the account that sent `mail` (a simulated event has no caller of its own).
fn caller_of(mail: &Mail) -> Caller {
    Caller {
        access_key_id: "doze-local".to_owned(),
        account_id: mail.account.clone(),
        region: mail.region.clone(),
        endpoint: String::new(),
        service: Some("ses".to_owned()),
        session_token: None,
    }
}
