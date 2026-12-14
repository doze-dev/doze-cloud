//! Tags on state machines and activities: a `[{key, value}]` list on the wire. An ARN nothing holds is `ResourceNotFound`.

use std::collections::BTreeMap;

use aws_wire::ApiError;
use aws_wire::input::In;
use serde_json::{Value, json};

use crate::core::Core;
use crate::errors::not_found;

/// AWS's quota of tags on one resource.
const MOST_TAGS: usize = 50;

impl Core {
    fn tags_mut(&mut self, arn: &str) -> Result<&mut BTreeMap<String, String>, ApiError> {
        let missing = || not_found(format!("Resource not found: '{arn}'")); // (memory)
        if arn.contains(":activity:") {
            return self
                .activities
                .get_mut(arn)
                .map(|a| &mut a.tags)
                .ok_or_else(missing);
        }
        self.machines
            .get_mut(arn)
            .map(|m| &mut m.tags)
            .ok_or_else(missing)
    }

    pub(crate) fn tag_resource(&mut self, r: &In<'_>) -> Result<Value, ApiError> {
        let new = crate::tags::given_tags(r)?;
        let tags = self.tags_mut(r.s("resourceArn"))?;
        let mut next = tags.clone();
        next.extend(new);
        if next.len() > MOST_TAGS {
            // (memory)
            return Err(ApiError::modeled(
                "TooManyTags",
                "Too many tags: the most a resource may have is 50",
            ));
        }
        *tags = next;
        Ok(json!({}))
    }

    pub(crate) fn untag_resource(&mut self, r: &In<'_>) -> Result<Value, ApiError> {
        let keys = r.strings("tagKeys");
        let tags = self.tags_mut(r.s("resourceArn"))?;
        for k in keys {
            tags.remove(&k);
        }
        Ok(json!({}))
    }

    pub(crate) fn list_tags(&mut self, r: &In<'_>) -> Result<Value, ApiError> {
        let tags = self.tags_mut(r.s("resourceArn"))?;
        Ok(json!({"tags": aws_wire::tags::list_lower_case(&*tags)}))
    }
}

/// `tags` as pairs, in the order given. A key that begins `aws:` is refused: AWS keeps that prefix for itself (not in the model; from
/// the Step Functions tagging guide, and the code is the service's generic `ValidationException`; not a recording).
pub(crate) fn given_tags(r: &In<'_>) -> Result<Vec<(String, String)>, ApiError> {
    let tags = r.key_values("tags", "key", "value");
    if let Some((key, _)) = tags
        .iter()
        .find(|(k, _)| k.get(..4).is_some_and(|p| p.eq_ignore_ascii_case("aws:")))
    {
        return Err(crate::errors::invalid(format!(
            "Invalid Tag Key: '{key}'. The aws: prefix is reserved for AWS use"
        )));
    }
    Ok(tags)
}
