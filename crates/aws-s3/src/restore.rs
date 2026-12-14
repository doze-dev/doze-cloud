//! `RestoreObject` for the archive storage classes (`GLACIER`, `DEEP_ARCHIVE`): a restore makes the object readable for the days
//! asked, as AWS's temporary copy does. There is no archive locally, so the copy is ready at once, or after
//! `DOZE_S3_RESTORE_SECONDS` to see the in-progress state an application waits through on AWS. The state shows in the
//! `x-amz-restore` header of `HeadObject` and `GetObject` (`ongoing-request="true"`, then `ongoing-request="false",
//! expiry-date="..."`); once the copy expires the object is archived again. The model's documentation is the reference: a first
//! restore answers 202, one of a restored object 200 (with the period renewed from now), one in progress 409
//! `RestoreAlreadyInProgress`. The expiry is the days added to when the copy is ready, rounded up to the next midnight UTC.

use aws_wire::ApiError;
use aws_wire::input::In;
use serde_json::{Value, json};

use crate::answer::{Answer, Out};
use crate::core::Core;
use crate::events::Kind;
use crate::model::{Restore, Version};

const DAY_MS: i64 = 86_400_000;

/// Whether `class` is an archive whose objects need a restore before they are read.
pub(crate) fn archived(class: Option<&str>) -> bool {
    matches!(class, Some("GLACIER" | "DEEP_ARCHIVE"))
}

/// How long a restore takes here (`DOZE_S3_RESTORE_SECONDS`, default none), in milliseconds.
fn delay_ms() -> i64 {
    std::env::var("DOZE_S3_RESTORE_SECONDS")
        .ok()
        .and_then(|s| s.trim().parse::<i64>().ok())
        .map_or(0, |s| s.clamp(0, 86_400) * 1000)
}

/// `at` rounded up to the next midnight UTC (a time already at midnight stays).
fn next_midnight(at: i64) -> i64 {
    let rest = at.rem_euclid(DAY_MS);
    if rest == 0 { at } else { at - rest + DAY_MS }
}

impl Version {
    /// Whether a restored copy can be read at `now`.
    pub(crate) fn restored(&self, now: i64) -> bool {
        self.restore
            .is_some_and(|r| r.ready_ms <= now && now < r.expiry_ms)
    }

    /// The `x-amz-restore` header at `now`: while the restore runs and while its copy lasts.
    pub(crate) fn restore_header(&self, now: i64) -> Option<String> {
        let r = self.restore?;
        if now < r.ready_ms {
            return Some("ongoing-request=\"true\"".into());
        }
        (now < r.expiry_ms).then(|| {
            format!(
                "ongoing-request=\"false\", expiry-date=\"{}\"",
                aws_core::time::format_http_date(r.expiry_ms / 1000)
            )
        })
    }
}

impl Core {
    /// `RestoreObject`. An object not in an archive class is refused as AWS refuses it (recorded 2026-11-15).
    pub(crate) fn restore_object(&mut self, req: &In<'_>) -> Answer {
        let mut v = self.readable(req.s("Bucket"), req.s("Key"), req.opt("VersionId"))?;
        if !archived(v.meta.storage_class.as_deref()) {
            return Err(ApiError::new(
                403,
                "InvalidObjectState",
                "Restore is not allowed for the object's current storage class",
            ));
        }
        let ask = req.json("RestoreRequest").unwrap_or(Value::Null);
        if ask.get("Type").is_some() || ask.get("OutputLocation").is_some() {
            return Err(ApiError::new(
                501,
                "NotImplemented",
                "A SELECT restore (S3 Select) is not built in doze-cloud; restore the object and read it.",
            ));
        }
        // (memory) AWS's words for a missing Days are not recorded.
        let days = ask
            .get("Days")
            .and_then(Value::as_i64)
            .filter(|d| *d > 0)
            .ok_or_else(|| {
                ApiError::new(
                    400,
                    "MalformedXML",
                    "The restore request must give a positive number of Days.",
                )
            })?;
        let now = self.now_ms();
        let (status, ready) = match v.restore {
            Some(r) if now < r.ready_ms => {
                return Err(ApiError::new(
                    409,
                    "RestoreAlreadyInProgress",
                    "Object restore is already in progress",
                ));
            }
            Some(r) if now < r.expiry_ms => (200, now),
            _ => (202, now + delay_ms()),
        };
        v.restore = Some(Restore {
            ready_ms: ready,
            expiry_ms: next_midnight(ready + days * DAY_MS),
        });
        self.put_row(req.s("Bucket"), &v)?;
        if status == 202 {
            self.note(req, Kind::Object("ObjectRestore:Post"), &v);
            if ready <= now {
                self.note(req, Kind::Object("ObjectRestore:Completed"), &v);
            }
        }
        Ok(Out {
            json: json!({}),
            status: Some(status),
            body: None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_expiry_is_rounded_up_to_midnight() {
        assert_eq!(next_midnight(0), 0);
        assert_eq!(next_midnight(1), DAY_MS);
        assert_eq!(next_midnight(DAY_MS * 3 + 5), DAY_MS * 4);
    }
}
