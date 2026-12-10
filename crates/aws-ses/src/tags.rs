//! v2's tags, on the resources that carry them here: identities, configuration sets, templates and contact lists, named by ARN
//! (`arn:aws:ses:<region>:<account>:<kind>/<name>`).

use std::collections::BTreeMap;

use aws_wire::ApiError;
use serde_json::{Value, json};

use crate::core::Core;
use crate::ids::key;
use crate::req::{Api, Req, invalid, not_found, tag_list, tags_of};

/// (doc) The most tags a resource carries.
const MAX_TAGS: usize = 50;

fn no_resource(arn: &str) -> ApiError {
    not_found(Api::V2, "", format!("Resource not found: {arn}"))
}

/// The region, kind and name an ARN names.
fn split(arn: &str) -> Option<(String, String, String)> {
    let parts: Vec<&str> = arn.splitn(6, ':').collect();
    let [_, _, "ses", region, _, rest] = parts.as_slice() else {
        return None;
    };
    let (kind, name) = rest.split_once('/')?;
    Some(((*region).to_owned(), kind.to_owned(), name.to_owned()))
}

impl Core {
    /// The tags of the resource `arn` names.
    fn tags_mut(&mut self, arn: &str) -> Result<&mut BTreeMap<String, String>, ApiError> {
        let (region, kind, name) =
            split(arn).ok_or_else(|| invalid(Api::V2, format!("Invalid ARN: {arn}")))?;
        let k = key(&region, &name);
        let tags = match kind.as_str() {
            "identity" => self.identities.get_mut(&k).map(|i| &mut i.tags),
            "configuration-set" => self.sets.get_mut(&k).map(|s| &mut s.tags),
            "template" => self.templates.get_mut(&k).map(|t| &mut t.tags),
            "contact-list" => self.lists.get_mut(&k).map(|l| &mut l.tags),
            _ => None,
        };
        tags.ok_or_else(|| no_resource(arn))
    }

    pub(crate) fn v2_tag(&mut self, r: &Req<'_>) -> Result<Value, ApiError> {
        let given = tags_of(r.get("Tags"), "Key");
        let tags = self.tags_mut(r.s("ResourceArn"))?;
        let mut next = tags.clone();
        next.extend(given);
        if next.len() > MAX_TAGS {
            return Err(invalid(Api::V2, "A resource can have at most 50 tags."));
        }
        *tags = next;
        Ok(json!({}))
    }

    pub(crate) fn v2_untag(&mut self, r: &Req<'_>) -> Result<Value, ApiError> {
        let keys = r.strings("TagKeys");
        let tags = self.tags_mut(r.s("ResourceArn"))?;
        tags.retain(|k, _| !keys.contains(k));
        Ok(json!({}))
    }

    pub(crate) fn v2_list_tags(&mut self, r: &Req<'_>) -> Result<Value, ApiError> {
        let tags = self.tags_mut(r.s("ResourceArn"))?;
        Ok(json!({"Tags": tag_list(tags)}))
    }
}
