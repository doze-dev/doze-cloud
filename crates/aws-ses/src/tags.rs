//! v2's tags, on the resources that carry them here: identities, configuration sets, templates and contact lists, named by ARN
//! (`arn:aws:ses:<region>:<account>:<kind>/<name>`).

use std::collections::BTreeMap;

use aws_wire::ApiError;
use aws_wire::input::In;
use serde_json::{Value, json};

use crate::api::Api;
use crate::core::Core;
use crate::errors::{invalid, not_found};
use crate::ids::key;

/// (doc) The most tags a resource carries.
const MAX_TAGS: usize = 50;

fn no_resource(kind: &str, name: &str, arn: &str) -> ApiError {
    let message = match kind {
        "identity" => format!("No EmailIdentity present with name: {name}"),
        _ => format!("Resource not found: {arn}"),
    };
    not_found(Api::V2, "", message)
}

/// The region, kind and name an ARN names.
fn split(arn: &str) -> Option<(String, String, String)> {
    let arn = aws_core::arn::Arn::parse(arn).filter(|a| a.service == "ses")?;
    let (kind, name) = arn.resource.split_once('/')?;
    Some((arn.region.to_owned(), kind.to_owned(), name.to_owned()))
}

impl Core {
    /// The tags of the resource `arn` names.
    fn tags_mut(&mut self, arn: &str) -> Result<&mut BTreeMap<String, String>, ApiError> {
        let (region, kind, name) =
            split(arn).ok_or_else(|| invalid(Api::V2, "ResourceArn is not the expected format"))?;
        let k = key(&region, &name);
        let tags = match kind.as_str() {
            "identity" => self.identities.get_mut(&k).map(|i| &mut i.tags),
            "configuration-set" => self.sets.get_mut(&k).map(|s| &mut s.tags),
            "template" => self.templates.get_mut(&k).map(|t| &mut t.tags),
            "contact-list" => self.lists.get_mut(&k).map(|l| &mut l.tags),
            _ => None,
        };
        tags.ok_or_else(|| no_resource(&kind, &name, arn))
    }

    pub(crate) fn v2_tag(&mut self, r: &In<'_>) -> Result<Value, ApiError> {
        let pairs = r.key_values("Tags", "Key", "Value");
        let count = pairs.len();
        let given: BTreeMap<String, String> = pairs.into_iter().collect();
        let tags = self.tags_mut(r.s("ResourceArn"))?;
        if given.len() < count {
            return Err(invalid(
                Api::V2,
                "Cannot provide multiple tags with the same key",
            ));
        }
        // `aws:` keys are AWS's own to set.
        if given
            .keys()
            .any(|k| k.to_ascii_lowercase().starts_with("aws:"))
        {
            return Err(invalid(Api::V2, "Failed to tag resource"));
        }
        let mut next = tags.clone();
        next.extend(given);
        if next.len() > MAX_TAGS {
            return Err(invalid(Api::V2, "A resource can have at most 50 tags."));
        }
        *tags = next;
        Ok(json!({}))
    }

    pub(crate) fn v2_untag(&mut self, r: &In<'_>) -> Result<Value, ApiError> {
        let keys = r.strings("TagKeys");
        let tags = self.tags_mut(r.s("ResourceArn"))?;
        tags.retain(|k, _| !keys.contains(k));
        Ok(json!({}))
    }

    pub(crate) fn v2_list_tags(&mut self, r: &In<'_>) -> Result<Value, ApiError> {
        let tags = self.tags_mut(r.s("ResourceArn"))?;
        Ok(json!({"Tags": aws_wire::tags::list(&*tags)}))
    }
}
