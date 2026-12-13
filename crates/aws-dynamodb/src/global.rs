//! Global tables (version 2019.11.21), stored and shown: `UpdateTable`'s `ReplicaUpdates`, `GlobalTableWitnessUpdates` and
//! `MultiRegionConsistency`, and `GlobalTableSettingsReplicationMode` of `CreateTable` and `UpdateTable`. A replica is listed in
//! `DescribeTable`'s `Replicas` as `ACTIVE`, as AWS lists one once it is made, and goes with a `Delete` update; the table's stream
//! is turned on (`NEW_AND_OLD_IMAGES`) by the first replica, as AWS turns it on. **No data is copied**: the replica's region does
//! not get the table or its items. Real cross-region replication is not built yet.
//!
//! What is kept is a record of its own beside the table (`global/<table>` among the side records), so the table record keeps its shape.
//! Messages here are `(memory)`: not yet recorded.

use aws_wire::ApiError;
use serde::{Deserialize, Serialize};
use serde_json::{Value as Json, json};

use crate::core::{Core, Cx};
use crate::meta::Table;
use crate::req::{array_of, str_of, validation};
use crate::side_records::SideRecord;

/// A table's global-table settings.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub(crate) struct Global {
    /// The replicas' regions, each with the settings its update gave (as JSON text).
    pub(crate) replicas: Vec<(String, String)>,
    pub(crate) witnesses: Vec<String>,
    pub(crate) consistency: Option<String>,
    pub(crate) settings_mode: Option<String>,
}

pub(crate) fn global_key(table: &str) -> String {
    format!("global/{table}")
}

/// The settings a replica keeps: what its create or update gave, but its region.
fn settings(action: &Json) -> String {
    let mut a = action.clone();
    if let Json::Object(m) = &mut a {
        m.remove("RegionName");
    }
    a.to_string()
}

impl Core {
    fn global_of(&self, table: &str) -> Global {
        match self.side_records.get(&global_key(table)) {
            Some(SideRecord::Global(g)) => g.clone(),
            _ => Global::default(),
        }
    }

    /// The global-table members of an `UpdateTable` (or a `CreateTable`'s settings mode), applied. Returns whether anything changed.
    pub(crate) fn update_global(&mut self, t: &mut Table, cx: &Cx<'_>) -> Result<bool, ApiError> {
        let body = &cx.body;
        let mut g = self.global_of(&t.name);
        let before = serde_json::to_string(&json!([
            g.replicas,
            g.witnesses,
            g.consistency,
            g.settings_mode
        ]));
        for u in array_of(body, "ReplicaUpdates") {
            replica_update(&mut g, u, cx.region(), &t.name)?;
        }
        for u in array_of(body, "GlobalTableWitnessUpdates") {
            if let Some(region) = u.pointer("/Create/RegionName").and_then(Json::as_str)
                && !g.witnesses.iter().any(|w| w == region)
            {
                g.witnesses.push(region.to_owned());
            }
            if let Some(region) = u.pointer("/Delete/RegionName").and_then(Json::as_str) {
                g.witnesses.retain(|w| w != region);
            }
        }
        if let Some(c) = str_of(body, "MultiRegionConsistency") {
            g.consistency = Some(c.to_owned());
        }
        if let Some(m) = str_of(body, "GlobalTableSettingsReplicationMode") {
            g.settings_mode = Some(m.to_owned());
        }
        let after = serde_json::to_string(&json!([
            g.replicas,
            g.witnesses,
            g.consistency,
            g.settings_mode
        ]));
        if before.ok() == after.ok() {
            return Ok(false);
        }
        if !g.replicas.is_empty() && t.stream.as_ref().is_none_or(|s| !s.enabled) {
            let spec = json!({"StreamEnabled": true, "StreamViewType": "NEW_AND_OLD_IMAGES"});
            t.stream = crate::tables::new_stream(&spec, cx.now_ms)?;
        }
        let key = global_key(&t.name);
        if g.replicas.is_empty() && g.witnesses.is_empty() && g.settings_mode.is_none() {
            self.side_records.remove(&key);
        } else {
            self.side_records.insert(key, SideRecord::Global(g));
        }
        Ok(true)
    }

    /// Adds what a table's global settings show to its description.
    pub(crate) fn show_global(&self, table: &str, account: &str, shown: &mut Json) {
        let g = self.global_of(table);
        let set = |shown: &mut Json, k: &str, v: Json| crate::req::set(shown, k, v);
        if !g.replicas.is_empty() {
            let replicas: Vec<Json> = g
                .replicas
                .iter()
                .map(|(r, s)| {
                    let mut out: Json = serde_json::from_str(s).unwrap_or_else(|_| json!({}));
                    if let Some(class) = out
                        .as_object_mut()
                        .and_then(|m| m.remove("TableClassOverride"))
                    {
                        set(
                            &mut out,
                            "ReplicaTableClassSummary",
                            json!({"TableClass": class}),
                        );
                    }
                    set(&mut out, "RegionName", json!(r));
                    set(&mut out, "ReplicaStatus", json!("ACTIVE"));
                    set(
                        &mut out,
                        "ReplicaArn",
                        json!(crate::req::table_arn(r, account, table)),
                    );
                    out
                })
                .collect();
            set(shown, "Replicas", Json::Array(replicas));
            set(shown, "GlobalTableVersion", json!("2019.11.21"));
            set(
                shown,
                "MultiRegionConsistency",
                json!(g.consistency.as_deref().unwrap_or("EVENTUAL")),
            );
        }
        if !g.witnesses.is_empty() {
            let w: Vec<Json> = g
                .witnesses
                .iter()
                .map(|r| json!({"RegionName": r, "WitnessStatus": "ACTIVE"}))
                .collect();
            set(shown, "GlobalTableWitnesses", Json::Array(w));
        }
        if let Some(m) = &g.settings_mode {
            set(shown, "GlobalTableSettingsReplicationMode", json!(m));
        }
    }
}

/// One `ReplicaUpdates` action.
fn replica_update(g: &mut Global, u: &Json, home: &str, table: &str) -> Result<(), ApiError> {
    if let Some(c) = u.get("Create") {
        let region = str_of(c, "RegionName").unwrap_or_default();
        if region == home || g.replicas.iter().any(|(r, _)| r == region) {
            return Err(validation(format!(
                "Failed to create a the new replica of table with name: '{table}' because one or more replicas already existed as tables."
            )));
        }
        g.replicas.push((region.to_owned(), settings(c)));
    }
    if let Some(c) = u.get("Update") {
        let region = str_of(c, "RegionName").unwrap_or_default();
        let Some(slot) = g.replicas.iter_mut().find(|(r, _)| r == region) else {
            return Err(validation(format!(
                "Update global table operation failed because one or more replicas were not part of the global table: {region}"
            )));
        };
        slot.1 = settings(c);
    }
    if let Some(d) = u.get("Delete") {
        let region = str_of(d, "RegionName").unwrap_or_default();
        if !g.replicas.iter().any(|(r, _)| r == region) {
            return Err(validation(format!(
                "Update global table operation failed because one or more replicas were not part of the global table: {region}"
            )));
        }
        g.replicas.retain(|(r, _)| r != region);
    }
    Ok(())
}
