//! A bucket's versioning state.

use aws_wire::input::In;
use serde_json::json;

use crate::answer::{Answer, Out};
use crate::core::Core;
use crate::errors::{invalid_bucket_state, malformed_xml};
use crate::model::Versioning;

impl Core {
    pub(crate) fn get_versioning(&self, req: &In<'_>) -> Answer {
        let b = self.require(req.s("Bucket"))?;
        Out::json(match b.versioning {
            Versioning::Off => json!({}),
            Versioning::Enabled => json!({"Status": "Enabled"}),
            Versioning::Suspended => json!({"Status": "Suspended"}),
        })
    }

    pub(crate) fn put_versioning(&mut self, req: &In<'_>) -> Answer {
        let b = self.require(req.s("Bucket"))?;
        let status = req
            .get("VersioningConfiguration")
            .and_then(|c| c.opt("Status"));
        let next = match status {
            Some("Enabled") => Versioning::Enabled,
            Some("Suspended") => Versioning::Suspended,
            _ => return Err(malformed_xml()),
        };
        if b.object_lock && next == Versioning::Suspended {
            return Err(invalid_bucket_state(
                "An Object Lock configuration is present on this bucket, so the versioning state cannot be changed.",
            ));
        }
        self.set_versioning(req.s("Bucket"), next);
        Out::empty()
    }

    pub(crate) fn set_versioning(&mut self, bucket: &str, to: Versioning) {
        if let Some(b) = self.buckets.get_mut(bucket) {
            b.versioning = to;
        }
    }
}
