//! Configuration sets, both APIs: kept in v2's shape (option groups and event destinations as v2 spells them); v1's calls are read
//! into it and written out of it (`v1_sets.rs`).

use std::collections::BTreeMap;

use aws_wire::ApiError;
use aws_wire::input::In;
use serde_json::{Map, Value, json};

use crate::api::Api;
use crate::core::Core;
use crate::errors::{exists, invalid, not_found};
use crate::ids::key;
use crate::model::ConfigSet;
use crate::page::page;

/// The option groups `CreateConfigurationSet` takes and `GetConfigurationSet` gives back.
pub(crate) const GROUPS: &[&str] = &[
    "TrackingOptions",
    "DeliveryOptions",
    "ReputationOptions",
    "SendingOptions",
    "SuppressionOptions",
    "VdmOptions",
    "ArchivingOptions",
    "MessageSecurityOptions",
];

/// Whether `name` is a configuration set name: letters, digits, `_` and `-`, 1 to 64.
pub(crate) fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

/// The error for a set that is not there, in the API's words.
pub(crate) fn no_set(api: Api, name: &str) -> ApiError {
    not_found(
        api,
        "ConfigurationSetDoesNotExistException",
        format!("Configuration set <{name}> does not exist."),
    )
}

impl Core {
    pub(crate) fn set(&self, region: &str, name: &str) -> Option<&ConfigSet> {
        self.sets.get(&key(region, name))
    }

    pub(crate) fn set_or(
        &mut self,
        api: Api,
        region: &str,
        name: &str,
    ) -> Result<&mut ConfigSet, ApiError> {
        self.sets
            .get_mut(&key(region, name))
            .ok_or_else(|| no_set(api, name))
    }

    /// Makes a set with the option groups given.
    pub(crate) fn make_set(
        &mut self,
        api: Api,
        region: &str,
        name: &str,
        options: BTreeMap<String, Value>,
        tags: BTreeMap<String, String>,
    ) -> Result<(), ApiError> {
        if !valid_name(name) {
            return Err(match api {
                Api::V1 => ApiError::modeled(
                    "InvalidConfigurationSetException",
                    format!("Configuration set name <{name}> is not valid."),
                ),
                Api::V2 => invalid(
                    api,
                    format!("Configuration set name <{name}> is not valid."),
                ),
            });
        }
        if self.set(region, name).is_some() {
            return Err(exists(
                api,
                "ConfigurationSetAlreadyExistsException",
                format!("Configuration set <{name}> already exists."),
            ));
        }
        let set = ConfigSet {
            name: name.to_owned(),
            created_ms: self.now_ms(),
            options,
            destinations: Vec::new(),
            tags,
        };
        self.sets.insert(key(region, name), set);
        Ok(())
    }

    /// Removes a set; identities that named it as their default forget it.
    pub(crate) fn remove_set(
        &mut self,
        api: Api,
        region: &str,
        name: &str,
    ) -> Result<(), ApiError> {
        self.sets
            .remove(&key(region, name))
            .ok_or_else(|| no_set(api, name))?;
        let prefix = format!("{region}/");
        let named: Vec<String> = self
            .identities
            .with_prefix(&prefix)
            .filter(|(_, i)| i.configuration_set.as_deref() == Some(name))
            .map(|(k, _)| k.to_owned())
            .collect();
        for k in named {
            if let Some(i) = self.identities.get_mut(&k) {
                i.configuration_set = None;
            }
        }
        Ok(())
    }

    /// Adds or replaces (`replace`) event destination `dest` (v2's shape, with its `Name`).
    pub(crate) fn put_destination(
        &mut self,
        api: Api,
        (region, set): (&str, &str),
        dest: Value,
        replace: bool,
    ) -> Result<(), ApiError> {
        let name = dest
            .get("Name")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        let s = self.set_or(api, region, set)?;
        let at = s
            .destinations
            .iter()
            .position(|d| d.get("Name").and_then(Value::as_str) == Some(&name));
        match (at, replace) {
            (Some(_), false) => Err(exists(
                api,
                "EventDestinationAlreadyExistsException",
                format!("Event destination {name} already exists."),
            )),
            (None, true) => Err(no_destination(api, &name)),
            (Some(i), true) => {
                if let Some(slot) = s.destinations.get_mut(i) {
                    *slot = dest;
                }
                Ok(())
            }
            (None, false) => {
                s.destinations.push(dest);
                Ok(())
            }
        }
    }

    pub(crate) fn remove_destination(
        &mut self,
        api: Api,
        region: &str,
        set: &str,
        name: &str,
    ) -> Result<(), ApiError> {
        let s = self.set_or(api, region, set)?;
        let before = s.destinations.len();
        s.destinations
            .retain(|d| d.get("Name").and_then(Value::as_str) != Some(name));
        if s.destinations.len() == before {
            return Err(no_destination(api, name));
        }
        Ok(())
    }
}

fn no_destination(api: Api, name: &str) -> ApiError {
    not_found(
        api,
        "EventDestinationDoesNotExistException",
        format!("Event destination {name} does not exist."),
    )
}

/// v2's calls.
impl Core {
    pub(crate) fn v2_create_set(&mut self, r: &In<'_>) -> Result<Value, ApiError> {
        let options = GROUPS
            .iter()
            .filter_map(|g| r.json(g).map(|v| ((*g).to_owned(), v)))
            .collect();
        let tags = r.key_values("Tags", "Key", "Value").into_iter().collect();
        self.make_set(
            Api::V2,
            r.region(),
            r.s("ConfigurationSetName"),
            options,
            tags,
        )?;
        Ok(json!({}))
    }

    pub(crate) fn v2_get_set(&mut self, r: &In<'_>) -> Result<Value, ApiError> {
        let s = self.set_or(Api::V2, r.region(), r.s("ConfigurationSetName"))?;
        let mut out = Map::new();
        out.insert("ConfigurationSetName".into(), json!(s.name));
        for (g, v) in &s.options {
            out.insert(g.clone(), v.clone());
        }
        // Always said, with its value: a set that was never paused sends.
        out.insert(
            "SendingOptions".into(),
            json!({"SendingEnabled": s.sending()}),
        );
        out.insert("Tags".into(), aws_wire::tags::list(&s.tags));
        Ok(Value::Object(out))
    }

    pub(crate) fn v2_list_sets(&mut self, r: &In<'_>) -> Result<Value, ApiError> {
        let prefix = format!("{}/", r.region());
        let names: Vec<String> = self
            .sets
            .with_prefix(&prefix)
            .map(|(_, s)| s.name.clone())
            .collect();
        let (shown, next) = page(Api::V2, &names, r.opt("NextToken"), r.int("PageSize"))?;
        Ok(json!({"ConfigurationSets": shown, "NextToken": next}))
    }

    /// `PutConfigurationSet*Options` and `UpdateConfigurationSet`: the members given replace the group's.
    pub(crate) fn v2_put_options(&mut self, r: &In<'_>, group: &str) -> Result<Value, ApiError> {
        let Value::Object(mut given) = r.to_json() else {
            return Ok(json!({}));
        };
        given.remove("ConfigurationSetName");
        let s = self.set_or(Api::V2, r.region(), r.s("ConfigurationSetName"))?;
        if group.is_empty() {
            for (g, v) in given {
                s.options.insert(g, v);
            }
        } else {
            s.options.insert(group.to_owned(), Value::Object(given));
        }
        Ok(json!({}))
    }

    pub(crate) fn v2_event_destinations(&mut self, r: &In<'_>) -> Result<Value, ApiError> {
        let s = self.set_or(Api::V2, r.region(), r.s("ConfigurationSetName"))?;
        Ok(json!({"EventDestinations": s.destinations}))
    }

    pub(crate) fn v2_put_destination(
        &mut self,
        r: &In<'_>,
        replace: bool,
    ) -> Result<Value, ApiError> {
        let mut dest = r.json("EventDestination").unwrap_or_else(|| json!({}));
        let name = r.s("EventDestinationName");
        crate::answer::put(&mut dest, "Name", json!(name));
        if dest.get("Enabled").is_none() {
            crate::answer::put(&mut dest, "Enabled", json!(false));
        }
        if dest.get("MatchingEventTypes").is_none() {
            crate::answer::put(&mut dest, "MatchingEventTypes", json!([]));
        }
        let set = r.s("ConfigurationSetName");
        self.put_destination(Api::V2, (r.region(), set), dest, replace)?;
        Ok(json!({}))
    }
}
