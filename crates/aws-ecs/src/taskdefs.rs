//! Task definitions: register (a new revision of its family each time, numbers never reused), describe by family (its latest
//! active revision), `family:revision` or ARN, list, list families, deregister (`INACTIVE`), delete (`DELETE_IN_PROGRESS`, only
//! once inactive). What a definition says is checked as ECS checks it before anything runs (`defcheck.rs`).

use aws_wire::ApiError;
use aws_wire::input::In;
use serde_json::{Map, Value, json};

use crate::answer::{limit_of, page, secs, with_token};
use crate::capabilities;
use crate::core::Core;
use crate::errors::client;
use crate::model::{Family, TaskDef, arn_parts, def_arn, def_key, family_prefix};
use crate::tags::tags_json;
use crate::task_def_status::TaskDefStatus;

/// The members of `RegisterTaskDefinition` that are not the definition itself.
const NOT_BODY: [&str; 2] = ["family", "tags"];

impl Core {
    /// The revision `text` names, as ECS reads it: an ARN or `family:revision` names one revision whatever its status; a family
    /// alone names its latest active revision.
    pub(crate) fn find_def(&self, account: &str, text: &str) -> Option<&TaskDef> {
        let tail = match arn_parts(text) {
            Some((_, _, kind, name)) if kind == "task-definition" => name,
            Some(_) => return None,
            None => text.to_owned(),
        };
        match tail.rsplit_once(':') {
            Some((family, rev)) => {
                let rev: u32 = rev.parse().ok()?;
                self.defs.get(&def_key(account, family, rev))
            }
            None => {
                let prefix = family_prefix(account, &tail);
                let key = self
                    .defs
                    .with_prefix(&prefix)
                    .filter(|(_, d)| d.status == TaskDefStatus::Active)
                    .last()
                    .map(|(k, _)| k.to_owned())?;
                self.defs.get(&key)
            }
        }
    }

    /// A revision as `DescribeTaskDefinition` shows it.
    pub(crate) fn def_view(region: &str, d: &TaskDef) -> Value {
        let mut out: Map<String, Value> = serde_json::from_str(&d.body).unwrap_or_default();
        out.insert(
            "taskDefinitionArn".into(),
            json!(def_arn(region, &d.account, &d.family, d.revision)),
        );
        out.insert("family".into(), json!(d.family));
        out.insert("revision".into(), json!(d.revision));
        out.insert("status".into(), json!(d.status));
        out.insert(
            "compatibilities".into(),
            json!(capabilities::compatibilities(&out)),
        );
        let requires = capabilities::requires_attributes(&out);
        if !requires.is_empty() {
            out.insert("requiresAttributes".into(), Value::Array(requires));
        }
        out.insert("registeredAt".into(), secs(d.registered_ms));
        out.insert("registeredBy".into(), json!(d.registered_by));
        if let Some(ms) = d.deregistered_ms {
            out.insert("deregisteredAt".into(), secs(ms));
        }
        Value::Object(out)
    }

    pub(crate) fn register(&mut self, r: &In<'_>) -> Result<Value, ApiError> {
        let family = r.s("family").to_owned();
        crate::defcheck::family(&family)?;
        let Value::Object(mut body) = r.to_json() else {
            return Err(client("The task definition is not an object."));
        };
        for k in NOT_BODY {
            body.remove(k);
        }
        crate::defcheck::check(&body)?;
        crate::defcheck::fill(&mut body);
        let account = r.account().to_owned();
        for role in ["taskRoleArn", "executionRoleArn"] {
            roles_by_arn(&mut body, role, &account);
        }
        let fam_key = format!("{account}/{family}");
        let revision = self.families.get(&fam_key).map_or(0, |f| f.last) + 1;
        self.families.insert(fam_key, Family { last: revision });
        let d = TaskDef {
            account: account.clone(),
            family: family.clone(),
            revision,
            status: TaskDefStatus::Active,
            registered_ms: self.now_ms(),
            deregistered_ms: None,
            registered_by: format!("arn:aws:iam::{account}:root"),
            body: Value::Object(body).to_string(),
            tags: crate::tags::given(r)?,
        };
        let view = Self::def_view(r.region(), &d);
        let tags = tags_json(&d.tags);
        self.defs.insert(def_key(&account, &family, revision), d);
        let mut out = json!({"taskDefinition": view});
        if let Some(o) = out.as_object_mut()
            && tags.as_array().is_some_and(|t| !t.is_empty())
        {
            o.insert("tags".into(), tags);
        }
        Ok(out)
    }

    pub(crate) fn describe_def(&self, r: &In<'_>) -> Result<Value, ApiError> {
        let d = self
            .find_def(r.account(), r.s("taskDefinition"))
            // (memory)
            .ok_or_else(|| client("Unable to describe task definition."))?;
        let tags = if crate::answer::includes(r, "TAGS") {
            tags_json(&d.tags)
        } else {
            json!([])
        };
        Ok(json!({"taskDefinition": Self::def_view(r.region(), d), "tags": tags}))
    }

    pub(crate) fn list_defs(&self, r: &In<'_>) -> Result<Value, ApiError> {
        let status = r.nonempty("status").unwrap_or("ACTIVE");
        let prefix = r.nonempty("familyPrefix");
        let after = r.nonempty("nextToken").map(ended_on).transpose()?;
        let limit = limit_of(r, (100, 100))?;
        let descending = r.nonempty("sort") == Some("DESC");
        let mine = format!("{}/", r.account());
        let mut found: Vec<(&str, u32)> = self
            .defs
            .with_prefix(&mine)
            .map(|(_, d)| d)
            .filter(|d| d.status.as_str() == status)
            .filter(|d| prefix.is_none_or(|p| d.family == p))
            .map(|d| (d.family.as_str(), d.revision))
            .collect();
        found.sort_unstable();
        if descending {
            found.reverse();
        }
        if let Some((family, revision)) = &after {
            let last = (family.as_str(), *revision);
            found.retain(|at| if descending { *at < last } else { *at > last });
        }
        let token = found
            .get(limit.saturating_sub(1))
            .filter(|_| found.len() > limit)
            .map(|(family, revision)| format!("{family}::{revision:010}"));
        found.truncate(limit);
        let arns: Vec<String> = found
            .into_iter()
            .map(|(family, revision)| def_arn(r.region(), r.account(), family, revision))
            .collect();
        Ok(with_token(json!({"taskDefinitionArns": arns}), token))
    }

    pub(crate) fn list_families(&self, r: &In<'_>) -> Result<Value, ApiError> {
        let status = r.nonempty("status").unwrap_or("ACTIVE");
        let prefix = r.nonempty("familyPrefix").unwrap_or_default();
        let mut families: Vec<(String, bool)> = Vec::new();
        for (_, d) in self.defs.with_prefix(&format!("{}/", r.account())) {
            if !d.family.starts_with(prefix) || d.status == TaskDefStatus::DeleteInProgress {
                continue;
            }
            match families.last_mut() {
                Some((f, active)) if *f == d.family => *active |= d.status == TaskDefStatus::Active,
                _ => families.push((d.family.clone(), d.status == TaskDefStatus::Active)),
            }
        }
        let items = families
            .into_iter()
            .filter(|(_, active)| match status {
                "ALL" => true,
                "INACTIVE" => !active,
                _ => *active,
            })
            .map(|(f, _)| (f.clone(), f));
        let (families, token) = page(items, r, (100, 100))?;
        Ok(with_token(json!({"families": families}), token))
    }

    pub(crate) fn deregister(&mut self, r: &In<'_>) -> Result<Value, ApiError> {
        let missing = || client("Unable to describe task definition.");
        let key = self
            .exact_def(r.account(), r.s("taskDefinition"))
            .ok_or_else(missing)?;
        let now = self.now_ms();
        let d = self.defs.get_mut(&key).ok_or_else(missing)?;
        let was_active = d.status == TaskDefStatus::Active;
        if was_active {
            d.status = TaskDefStatus::Inactive;
            d.deregistered_ms = Some(now);
        }
        let mut view = Self::def_view(r.region(), d);
        // ECS says when it was deregistered from the next answer on, not in the one that deregisters it.
        if was_active && let Some(o) = view.as_object_mut() {
            o.remove("deregisteredAt");
        }
        Ok(json!({"taskDefinition": view}))
    }

    pub(crate) fn delete_defs(&mut self, r: &In<'_>) -> Value {
        let (mut done, mut failures) = (Vec::new(), Vec::new());
        for text in r.strings("taskDefinitions") {
            let failed = |reason: &str| json!({"arn": text, "reason": reason});
            let Some(key) = self.exact_def(r.account(), &text) else {
                failures.push(failed(
                    "The specified task definition does not exist. Specify a valid account, family, revision and try again.",
                ));
                continue;
            };
            let Some(d) = self.defs.get_mut(&key) else {
                continue;
            };
            if d.status == TaskDefStatus::Active {
                failures.push(failed(
                    "The specified task definition is still in ACTIVE status. Please deregister the target and try again.",
                ));
                continue;
            }
            d.status = TaskDefStatus::DeleteInProgress;
            done.push(Self::def_view(r.region(), d));
        }
        json!({"taskDefinitions": done, "failures": failures})
    }

    /// The key of the one revision `text` names (`family:revision` or an ARN); a family alone names none here.
    fn exact_def(&self, account: &str, text: &str) -> Option<String> {
        let d = self.find_def(account, text)?;
        let has_revision = arn_parts(text).is_some() || text.contains(':');
        has_revision.then(|| def_key(account, &d.family, d.revision))
    }
}

/// The revision a `nextToken` of `ListTaskDefinitions` says the last page ended on: `family::0000000002`.
fn ended_on(token: &str) -> Result<(String, u32), ApiError> {
    token
        .split_once("::")
        .and_then(|(family, revision)| Some((family.to_owned(), revision.parse().ok()?)))
        .ok_or_else(|| client("Invalid nextToken."))
}

/// A role given by its name is kept as the ARN of that role in the caller's account: ECS does not look at it until a task runs.
fn roles_by_arn(body: &mut Map<String, Value>, member: &str, account: &str) {
    if let Some(Value::String(role)) = body.get_mut(member)
        && !role.is_empty()
        && !role.starts_with("arn:")
    {
        *role = format!("arn:aws:iam::{account}:role/{role}");
    }
}
