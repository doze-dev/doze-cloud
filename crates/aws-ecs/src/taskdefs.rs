//! Task definitions: register (a new revision of its family each time, numbers never reused), describe by family (its latest
//! active revision), `family:revision` or ARN, list, list families, deregister (`INACTIVE`), delete (`DELETE_IN_PROGRESS`, only
//! once inactive). What a definition says is checked as ECS checks it before anything runs (`defcheck.rs`).

use aws_wire::ApiError;
use aws_wire::input::In;
use serde_json::{Map, Value, json};

use crate::answer::{page, secs, with_token};
use crate::core::Core;
use crate::errors::client;
use crate::model::{Family, TaskDef, arn_parts, def_arn, def_key, family_prefix, is_name};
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
        out.insert("compatibilities".into(), json!(compatibilities(&out)));
        out.insert("registeredAt".into(), secs(d.registered_ms));
        out.insert("registeredBy".into(), json!(d.registered_by));
        if let Some(ms) = d.deregistered_ms {
            out.insert("deregisteredAt".into(), secs(ms));
        }
        Value::Object(out)
    }

    pub(crate) fn register(&mut self, r: &In<'_>) -> Result<Value, ApiError> {
        let family = r.s("family").to_owned();
        if !is_name(&family) {
            // (memory)
            return Err(client(
                "Family contains invalid characters or is too long. Up to 255 letters (uppercase and lowercase), numbers, hyphens, and underscores are allowed.",
            ));
        }
        let Value::Object(mut body) = r.to_json() else {
            return Err(client("The task definition is not an object."));
        };
        for k in NOT_BODY {
            body.remove(k);
        }
        crate::defcheck::check(&body)?;
        crate::defcheck::fill(&mut body);
        let account = r.account().to_owned();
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
            tags: r.key_values("tags", "key", "value"),
        };
        let view = Self::def_view(r.region(), &d);
        let tags = tags_json(&d.tags);
        self.defs.insert(def_key(&account, &family, revision), d);
        Ok(json!({"taskDefinition": view, "tags": tags}))
    }

    pub(crate) fn describe_def(&self, r: &In<'_>) -> Result<Value, ApiError> {
        let d = self
            .find_def(r.account(), r.s("taskDefinition"))
            // (memory)
            .ok_or_else(|| client("Unable to describe task definition."))?;
        let mut out = json!({"taskDefinition": Self::def_view(r.region(), d)});
        if crate::answer::includes(r, "TAGS")
            && let Some(o) = out.as_object_mut()
        {
            o.insert("tags".into(), tags_json(&d.tags));
        }
        Ok(out)
    }

    pub(crate) fn list_defs(&self, r: &In<'_>) -> Result<Value, ApiError> {
        let status = r.nonempty("status").unwrap_or("ACTIVE");
        let prefix = r.nonempty("familyPrefix");
        let mut arns: Vec<String> = self
            .defs
            .with_prefix(&format!("{}/", r.account()))
            .map(|(_, d)| d)
            .filter(|d| d.status.as_str() == status)
            .filter(|d| prefix.is_none_or(|p| d.family == p))
            .map(|d| def_arn(r.region(), &d.account, &d.family, d.revision))
            .collect();
        if r.nonempty("sort") == Some("DESC") {
            arns.reverse();
        }
        let items = arns
            .into_iter()
            .enumerate()
            .map(|(i, a)| (format!("{i:010}"), a));
        let (arns, token) = page(items, r, (100, 100))?;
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
        let text = r.s("taskDefinition");
        let key = self
            .exact_def(r.account(), text)
            // (memory)
            .ok_or_else(|| client("The specified task definition does not exist."))?;
        let now = self.now_ms();
        let d = self
            .defs
            .get_mut(&key)
            .ok_or_else(|| client("The specified task definition does not exist."))?;
        if d.status == TaskDefStatus::Active {
            d.status = TaskDefStatus::Inactive;
            d.deregistered_ms = Some(now);
        }
        Ok(json!({"taskDefinition": Self::def_view(r.region(), d)}))
    }

    pub(crate) fn delete_defs(&mut self, r: &In<'_>) -> Value {
        let (mut done, mut failures) = (Vec::new(), Vec::new());
        for text in r.strings("taskDefinitions") {
            let failed = |reason: &str| json!({"arn": text, "reason": reason});
            let Some(key) = self.exact_def(r.account(), &text) else {
                // (memory)
                failures.push(failed("TASK_DEFINITION_NOT_FOUND"));
                continue;
            };
            let Some(d) = self.defs.get_mut(&key) else {
                continue;
            };
            if d.status == TaskDefStatus::Active {
                // (memory)
                failures.push(failed(
                    "The specified task definition must be INACTIVE before deletion.",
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

/// What a definition can run on: `EC2` always, `FARGATE` too when it uses `awsvpc` and gives the task's cpu and memory.
fn compatibilities(body: &Map<String, Value>) -> Vec<&'static str> {
    let text = |k: &str| body.get(k).and_then(Value::as_str).unwrap_or_default();
    let mut out = vec!["EC2"];
    if text("networkMode") == "awsvpc" && !text("cpu").is_empty() && !text("memory").is_empty() {
        out.push("FARGATE");
    }
    out
}
