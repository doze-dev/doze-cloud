//! `PutEvents`: each entry is checked on its own (a bad one fails and the call still succeeds, recorded 2026-11-09), made into an
//! event, and accepted for its bus; it runs through the bus after the answer (`route.rs`).

use aws_wire::ApiError;
use aws_wire::input::In;
use serde_json::{Value, json};

use crate::core::Core;
use crate::errors::{invalid, no_bus};
use crate::event::Event;
use crate::names::{DEFAULT_BUS, Parts, bus_name};
use crate::util::Out;

/// The most an entire request may hold: the entries' sizes added up (documented).
const MAX_REQUEST_BYTES: usize = 256 * 1024;

/// An entry that cannot be accepted: the code and words of its line in the answer.
struct Rejected {
    code: &'static str,
    message: String,
}

fn argument(name: &str, reason: &str) -> Rejected {
    Rejected {
        code: "InvalidArgument",
        message: format!("Parameter {name} is not valid. Reason: {reason}"),
    }
}

/// The size EventBridge counts for an entry (documented): the time is 14 bytes, then the text members.
fn size_of(entry: &In<'_>) -> usize {
    let text = |m: &str| entry.opt(m).map_or(0, str::len);
    let resources: usize = entry
        .list("Resources")
        .iter()
        .filter_map(In::as_str)
        .map(str::len)
        .sum();
    let time = if entry.get("Time").is_some() { 14 } else { 0 };
    time + text("Source") + text("DetailType") + text("Detail") + resources
}

impl Core {
    pub(crate) fn put_events(&mut self, r: &In<'_>) -> Result<Value, ApiError> {
        let entries = r.list("Entries");
        if entries.iter().map(size_of).sum::<usize>() > MAX_REQUEST_BYTES {
            return Err(invalid(
                "Total size of the entries in the request is over the limit.",
            ));
        }
        let mut lines = Vec::with_capacity(entries.len());
        let mut failed = 0;
        for entry in &entries {
            match self.put_one(r, entry)? {
                Ok(id) => lines.push(json!({"EventId": id})),
                Err(rejected) => {
                    failed += 1;
                    lines.push(
                        json!({"ErrorCode": rejected.code, "ErrorMessage": rejected.message}),
                    );
                }
            }
        }
        Ok(Out::new()
            .with("FailedEntryCount", failed)
            .with("Entries", lines)
            .done())
    }

    /// One entry. The inner error fails the entry, and the call still answers 200 with the entries before and after it: the
    /// model gives `PutEvents` no error of its own but `InternalException`, and each result entry an `ErrorCode`. The outer
    /// error is a failure of this process.
    fn put_one(
        &mut self,
        r: &In<'_>,
        entry: &In<'_>,
    ) -> Result<Result<String, Rejected>, ApiError> {
        let text = |m: &str| entry.nonempty(m);
        let Some(source) = text("Source") else {
            return Ok(Err(argument("Source", "Source is a required argument.")));
        };
        let Some(detail_type) = text("DetailType") else {
            return Ok(Err(argument(
                "DetailType",
                "DetailType is a required argument.",
            )));
        };
        let Some(detail_text) = text("Detail") else {
            return Ok(Err(argument("Detail", "Detail is a required argument.")));
        };
        let Some(detail) = serde_json::from_str::<Value>(detail_text)
            .ok()
            .filter(Value::is_object)
        else {
            return Ok(Err(Rejected {
                code: "MalformedDetail",
                message: "Detail is malformed.".to_owned(),
            }));
        };
        let given = text("EventBusName").unwrap_or(DEFAULT_BUS);
        let (region, account) = self.bus_home(given, r);
        let bus = match self.bus_there(r, given) {
            Ok(bus) => bus,
            Err(missing) => return Ok(Err(missing)),
        };
        let now = self.now_ms();
        let time_ms = entry.time_ms("Time").unwrap_or(now);
        let event = Event {
            id: aws_seal::random::uuid_v4()?,
            source: source.to_owned(),
            detail_type: detail_type.to_owned(),
            account: r.account().to_owned(),
            region: r.region().to_owned(),
            time_ms,
            resources: entry.strings("Resources"),
            detail,
            replay_name: None,
        };
        let id = event.id.clone();
        self.send_to_bus(r.caller(), &region, &account, &bus, event)?;
        Ok(Ok(id))
    }

    /// The name of the bus an entry gives, when the bus is there or is another region's (which answers for itself). One
    /// that is not there fails its entry. No recording holds this case: of the codes the model lists for an entry,
    /// `InvalidArgument` ("a specified parameter is not valid") is the one that fits, with the words of the other operations.
    fn bus_there(&mut self, r: &In<'_>, given: &str) -> Result<String, Rejected> {
        let missing = |name: &str| Rejected {
            code: "InvalidArgument",
            message: no_bus(name).message,
        };
        let (region, account) = self.bus_home(given, r);
        let bus = bus_name(given).ok_or_else(|| missing(given))?;
        if region == r.region() {
            self.ensure_default(&account, &region);
            if self
                .buses
                .get(&crate::model::key(&account, &[bus]))
                .is_none()
            {
                return Err(missing(bus));
            }
        }
        Ok(bus.to_owned())
    }

    /// The region and account a bus name or ARN lives in: the caller's own, unless an ARN says otherwise.
    fn bus_home(&self, given: &str, r: &In<'_>) -> (String, String) {
        match Parts::of(given) {
            Some(p) => (p.region.to_owned(), p.account.to_owned()),
            None => (r.region().to_owned(), r.account().to_owned()),
        }
    }
}
