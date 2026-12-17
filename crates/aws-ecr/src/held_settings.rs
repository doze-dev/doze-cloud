//! Registry settings saved before ECR answered for them. Up to 0.3.13 the gateway accepted these calls and kept what they gave
//! (`aws-gateway`'s held book, `<data dir>/held/held.redb`); the first open of a region's records takes its settings over, once,
//! and from then on ECR's own records are the only ones read. The book is the gateway's file and may be open there, so it is read
//! from a copy and never written.

use std::collections::BTreeMap;
use std::path::Path;

use doze_store::{Db, record, scan};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crate::core::{Core, home_of};
use crate::policy;
use crate::settings::{TEMPLATE_MEMBERS, new_template};

/// Among the settings once the book was taken over (every other key starts with an account and a `/`).
pub(crate) const TAKEN: &str = "held:taken";
const TABLE: &str = "held";
const COPY: &str = "held-settings.redb";

/// A record of the book, in the shape 0.3.13 wrote it (version 1).
#[derive(Serialize, Deserialize)]
struct Held {
    /// What the call gave, by member name: a JSON object.
    fields: String,
    created_ms: i64,
    updated_ms: i64,
}

impl Core {
    /// Takes over the settings the gateway held for the region whose records are in `dir`, unless that was done before. A book
    /// that cannot be read is left for the next open and a record that cannot be read is left out: neither stops ECR.
    pub(crate) fn take_held_settings(&mut self, dir: &Path) {
        if self.settings.get(TAKEN).is_some() {
            return;
        }
        let home = home_of(dir);
        let Some(book) = home.parent().map(|d| d.join("held").join("held.redb")) else {
            return;
        };
        if !book.exists() {
            return;
        }
        let region = aws_actor::key_of(dir, aws_core::regions::HOME);
        match from_copy(&book, dir, &region) {
            Ok(found) => {
                for (key, (_, value)) in found {
                    if self.settings.get(&key).is_none() {
                        self.set(key, &value);
                    }
                }
                self.set(TAKEN.to_owned(), &json!(true));
            }
            Err(why) => tracing::warn!(
                %why,
                book = %book.display(),
                "the ECR settings saved by an older doze-cloud could not be read; trying again at the next start"
            ),
        }
    }
}

/// The newest value of each setting, by ECR's key for it, with when it was last written. (The gateway kept a second put of an
/// unnamed setting beside the first.)
type Found = BTreeMap<String, (i64, Value)>;

fn from_copy(book: &Path, dir: &Path, region: &str) -> Result<Found, String> {
    let copy = dir.join(COPY);
    std::fs::copy(book, &copy).map_err(|e| e.to_string())?;
    let found = settings_in(dir, region);
    if let Err(e) = std::fs::remove_file(&copy) {
        tracing::debug!(%e, "the copy of the held book was not removed");
    }
    found
}

fn settings_in(dir: &Path, region: &str) -> Result<Found, String> {
    let db = Db::open(dir, COPY, &[TABLE]).map_err(|e| e.to_string())?;
    let read = db.read().map_err(|e| e.to_string())?;
    let mut found = Found::new();
    let scanned = scan(&read, TABLE, "", |key, bytes| {
        match record::decode::<Held>("held", 1, bytes) {
            Ok(held) => {
                if let Some((at, value)) = setting(key, region, &held)
                    && found.get(&at).is_none_or(|(ms, _)| *ms <= held.updated_ms)
                {
                    found.insert(at, (held.updated_ms, value));
                }
            }
            Err(why) => tracing::warn!(%why, key, "a held record could not be read; left out"),
        }
        true
    });
    drop(read);
    db.close();
    scanned.map_err(|e| e.to_string())?;
    Ok(found)
}

/// ECR's key and value for one record of the book, when it is a registry setting of `region`.
fn setting(key: &str, region: &str, held: &Held) -> Option<(String, Value)> {
    let mut parts = key.split('\u{1f}');
    let (account, of, api, family) = (parts.next()?, parts.next()?, parts.next()?, parts.next()?);
    if of != region || api != aws_model_ecr::meta::META.sdk_id {
        return None;
    }
    let Ok(Value::Object(fields)) = serde_json::from_str::<Value>(&held.fields) else {
        tracing::warn!(key, "a held record could not be read; left out");
        return None;
    };
    let object = |member: &str| fields.get(member).filter(|v| v.is_object()).cloned();
    let text = |member: &str| fields.get(member).and_then(Value::as_str);
    let (what, value) = match family {
        "RegistryPolicy" => {
            let given = text("policyText")?;
            let kept = policy::kept(given).unwrap_or_else(|| given.to_owned());
            ("policy".to_owned(), json!(kept))
        }
        "SigningConfiguration" => ("signing".to_owned(), object("signingConfiguration")?),
        "ReplicationConfiguration" => (
            "replication".to_owned(),
            object("replicationConfiguration")?,
        ),
        "RegistryScanningConfiguration" => (
            "scanning".to_owned(),
            json!({
                "scanType": text("scanType").unwrap_or("BASIC"),
                "rules": fields.get("rules").cloned().unwrap_or_else(|| json!([])),
            }),
        ),
        "AccountSetting" => (format!("setting/{}", text("name")?), json!(text("value")?)),
        "RepositoryCreationTemplate" => {
            let prefix = text("prefix")?;
            (
                format!("template/{prefix}"),
                template(prefix, &fields, held),
            )
        }
        _ => return None,
    };
    Some((format!("{account}/{what}"), value))
}

fn template(prefix: &str, fields: &Map<String, Value>, held: &Held) -> Value {
    let mut template = new_template(prefix, held.created_ms);
    for member in TEMPLATE_MEMBERS {
        if let Some(given) = fields.get(member).filter(|v| !v.is_null()) {
            template.insert(member.to_owned(), given.clone());
        }
    }
    template.insert("updatedAt".to_owned(), crate::answer::secs(held.updated_ms));
    Value::Object(template)
}
