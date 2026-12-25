//! Tags on objects and on buckets.

use aws_wire::ApiError;
use aws_wire::input::In;
use serde_json::{Value, json};

use crate::answer::{Answer, Out};
use crate::core::Core;
use crate::errors::{malformed_xml, no_config, no_such_key};
use crate::events::Kind;

/// S3's limits on tags: ten on an object, fifty on a bucket, keys to 128 characters, values to 256.
const MAX_TAGS: usize = 10;
const MAX_BUCKET_TAGS: usize = 50;
const MAX_KEY: usize = 128;
const MAX_VALUE: usize = 256;

fn invalid_tag(message: &str) -> ApiError {
    ApiError::new(400, "InvalidTag", message)
}

/// The pairs of a `Tagging` member, checked.
fn tag_set(tagging: &Value, limit: usize) -> Result<Vec<(String, String)>, ApiError> {
    let set = tagging
        .get("TagSet")
        .and_then(Value::as_array)
        .ok_or_else(malformed_xml)?;
    let text = |t: &Value, k: &str| t.get(k).and_then(Value::as_str).map(str::to_owned);
    let pairs: Option<Vec<_>> = set
        .iter()
        .map(|t| Some((text(t, "Key")?, text(t, "Value")?)))
        .collect();
    let pairs = pairs.ok_or_else(malformed_xml)?;
    check(&pairs, limit)?;
    Ok(pairs)
}

/// Refuses tags S3 would not keep.
fn check(tags: &[(String, String)], limit: usize) -> Result<(), ApiError> {
    if tags.len() > limit {
        // (memory) the words for a bucket.
        let of = if limit == MAX_TAGS {
            "Object tags"
        } else {
            "Bucket tag count"
        };
        return Err(invalid_tag(&format!("{of} cannot be greater than {limit}")));
    }
    for (at, (k, v)) in tags.iter().enumerate() {
        if k.is_empty() || k.chars().count() > MAX_KEY {
            return Err(invalid_tag("The TagKey you have provided is invalid"));
        }
        if v.chars().count() > MAX_VALUE {
            return Err(invalid_tag("The TagValue you have provided is invalid"));
        }
        if tags.iter().take(at).any(|(x, _)| x == k) {
            return Err(invalid_tag(
                "Cannot provide multiple Tags with the same key",
            ));
        }
    }
    Ok(())
}

pub(crate) fn tags_json(tags: &[(String, String)]) -> Vec<Value> {
    tags.iter().map(aws_wire::tags::entry).collect()
}

impl Core {
    /// A bucket's tags, none when it was never tagged.
    pub(crate) fn bucket_tags(&self, bucket: &str) -> Result<Vec<(String, String)>, ApiError> {
        match self.require(bucket)?.configs.get("tagging") {
            None => Ok(Vec::new()),
            Some(stored) => tag_set(
                &serde_json::from_str(stored).unwrap_or(Value::Null),
                usize::MAX,
            ),
        }
    }

    /// Keeps `tags` as the bucket's whole set, once checked; none leaves it untagged.
    pub(crate) fn set_bucket_tags(&mut self, bucket: &str, tags: &[(String, String)]) -> Answer {
        check(tags, MAX_BUCKET_TAGS)?;
        self.require(bucket)?;
        if let Some(b) = self.buckets.get_mut(bucket) {
            if tags.is_empty() {
                b.configs.remove("tagging");
            } else {
                let doc = json!({"TagSet": tags_json(tags)}).to_string();
                b.configs.insert("tagging".into(), doc);
            }
        }
        Out::no_content()
    }

    pub(crate) fn get_tagging(&self, req: &In<'_>, bucket_level: bool) -> Answer {
        if bucket_level {
            let b = self.require(req.s("Bucket"))?;
            let stored = b
                .configs
                .get("tagging")
                .ok_or_else(|| no_config("tagging"))?;
            return Out::json(serde_json::from_str(stored).unwrap_or(Value::Null));
        }
        let v = self.readable(req.s("Bucket"), req.s("Key"), req.opt("VersionId"))?;
        let mut out = json!({"TagSet": tags_json(&v.tags)});
        if v.version_id != "null"
            && let Some(o) = out.as_object_mut()
        {
            o.insert("VersionId".into(), json!(v.version_id));
        }
        Out::json(out)
    }

    pub(crate) fn put_tagging(&mut self, req: &In<'_>, bucket_level: bool) -> Answer {
        let tagging = req.json("Tagging").ok_or_else(malformed_xml)?;
        if bucket_level {
            let tags = tag_set(&tagging, MAX_BUCKET_TAGS)?;
            self.require(req.s("Bucket"))?;
            let doc = json!({"TagSet": tags_json(&tags)}).to_string();
            if let Some(b) = self.buckets.get_mut(req.s("Bucket")) {
                b.configs.insert("tagging".into(), doc);
            }
            return Out::no_content();
        }
        let tags = tag_set(&tagging, MAX_TAGS)?;
        let mut v = self.readable(req.s("Bucket"), req.s("Key"), req.opt("VersionId"))?;
        v.tags = tags;
        self.put_row(req.s("Bucket"), &v)?;
        self.note(req, Kind::Object("ObjectTagging:Put"), &v);
        let mut out = json!({});
        if v.version_id != "null"
            && let Some(o) = out.as_object_mut()
        {
            o.insert("VersionId".into(), json!(v.version_id));
        }
        Out::json(out)
    }

    pub(crate) fn delete_tagging(&mut self, req: &In<'_>, bucket_level: bool) -> Answer {
        if bucket_level {
            self.require(req.s("Bucket"))?;
            if let Some(b) = self.buckets.get_mut(req.s("Bucket")) {
                b.configs.remove("tagging");
            }
            return Out::empty();
        }
        let mut v = self
            .readable(req.s("Bucket"), req.s("Key"), req.opt("VersionId"))
            .map_err(|e| {
                if e.code == "NoSuchKey" {
                    no_such_key(req.s("Key"))
                } else {
                    e
                }
            })?;
        v.tags.clear();
        self.put_row(req.s("Bucket"), &v)?;
        self.note(req, Kind::Object("ObjectTagging:Delete"), &v);
        Out::empty()
    }
}
