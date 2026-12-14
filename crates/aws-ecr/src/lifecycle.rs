//! Lifecycle policies: kept, previewed and applied. A policy's rules are read in priority order (lowest number first); each picks
//! the images its `selection` names among those no earlier rule picked ("an image that matches the tagging requirements of a rule
//! cannot be expired by a rule with a lower priority"), and expires those past its count: beyond the newest `countNumber`
//! (`imageCountMoreThan`), or pushed more than `countNumber` days ago (`sinceImagePushed`). Several prefixes or patterns in one
//! rule must all match a tag of the image. A manifest an index in the repository names is never expired while the index stays.
//!
//! AWS applies a policy within 24 hours; doze-cloud applies it when it is put, after each push, and every ten minutes while ECR
//! is answering calls, so a rule's effect is seen at once.

use aws_model_ecr::Operation;
use aws_wire::ApiError;
use aws_wire::input::In;
use serde_json::{Value, json};

use crate::answer::secs;
use crate::core::{Core, Effect};
use crate::errors::invalid;
use crate::model::{Image, repo_key, wildcard};
use crate::registry::registry;

const DAY_MS: i64 = 24 * 60 * 60 * 1000;

/// One rule.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Rule {
    pub(crate) priority: i64,
    status: Status,
    prefixes: Vec<String>,
    patterns: Vec<String>,
    count: Count,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Status {
    Tagged,
    Untagged,
    Any,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Count {
    MoreThan(usize),
    OlderThanDays(i64),
}

/// A preview's results, kept until the next one.
#[derive(Clone, Debug)]
pub(crate) struct Preview {
    pub(crate) policy: String,
    pub(crate) expiring: Vec<(Image, i64)>,
}

/// (memory) AWS's wording of a policy it refuses.
fn refuse(why: &str) -> ApiError {
    invalid(format!(
        "Invalid parameter at 'LifecyclePolicyText' failed to satisfy constraint: 'Lifecycle policy validation failure: {why}'"
    ))
}

/// Reads a policy's rules, sorted by priority.
///
/// # Errors
/// What makes it a policy ECR would refuse.
pub(crate) fn parse(text: &str) -> Result<Vec<Rule>, ApiError> {
    let v: Value =
        serde_json::from_str(text).map_err(|_| refuse("could not parse the policy as JSON"))?;
    let rules = v
        .get("rules")
        .and_then(Value::as_array)
        .ok_or_else(|| refuse("object has missing required properties ([\"rules\"])"))?;
    let mut out: Vec<Rule> = rules.iter().map(rule).collect::<Result<_, _>>()?;
    out.sort_by_key(|r| r.priority);
    if out
        .windows(2)
        .any(|w| matches!(w, [a, b] if a.priority == b.priority))
    {
        return Err(refuse("rulePriority must be unique"));
    }
    let any_at = out.iter().position(|r| r.status == Status::Any);
    if any_at.is_some_and(|at| at + 1 != out.len()) {
        return Err(refuse(
            "a rule with tagStatus 'any' must have the highest value for rulePriority",
        ));
    }
    Ok(out)
}

fn rule(v: &Value) -> Result<Rule, ApiError> {
    let priority = v
        .get("rulePriority")
        .and_then(Value::as_i64)
        .filter(|p| *p >= 1)
        .ok_or_else(|| refuse("rulePriority must be an integer of at least 1"))?;
    let s = v
        .get("selection")
        .ok_or_else(|| refuse("object has missing required properties ([\"selection\"])"))?;
    let text = |k: &str| s.get(k).and_then(Value::as_str).unwrap_or_default();
    let list = |k: &str| -> Vec<String> {
        s.get(k)
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default()
    };
    let status = match text("tagStatus") {
        "tagged" => Status::Tagged,
        "untagged" => Status::Untagged,
        "any" => Status::Any,
        other => {
            return Err(refuse(&format!(
                "tagStatus '{other}' is not one of tagged, untagged, any"
            )));
        }
    };
    let (prefixes, patterns) = (list("tagPrefixList"), list("tagPatternList"));
    if status == Status::Tagged && prefixes.is_empty() == patterns.is_empty() {
        return Err(refuse(
            "a rule with tagStatus 'tagged' needs exactly one of tagPrefixList and tagPatternList",
        ));
    }
    let count = count_of(s)?;
    let action = v
        .pointer("/action/type")
        .and_then(Value::as_str)
        .unwrap_or_default();
    if action != "expire" {
        return Err(refuse("action type must be 'expire'"));
    }
    Ok(Rule {
        priority,
        status,
        prefixes,
        patterns,
        count,
    })
}

/// A selection's count: how many to keep, or how many days old an image may be.
fn count_of(s: &Value) -> Result<Count, ApiError> {
    let text = |k: &str| s.get(k).and_then(Value::as_str).unwrap_or_default();
    let n = s
        .get("countNumber")
        .and_then(Value::as_i64)
        .filter(|n| *n >= 1)
        .ok_or_else(|| refuse("countNumber must be an integer of at least 1"))?;
    let count = match (text("countType"), text("countUnit")) {
        ("imageCountMoreThan", "") => Count::MoreThan(usize::try_from(n).unwrap_or(usize::MAX)),
        ("sinceImagePushed", "days") => Count::OlderThanDays(n),
        ("sinceImagePushed", _) => {
            return Err(refuse(
                "countUnit 'days' is required with countType 'sinceImagePushed'",
            ));
        }
        ("imageCountMoreThan", _) => {
            return Err(refuse(
                "countUnit is not allowed with countType 'imageCountMoreThan'",
            ));
        }
        (other, _) => {
            return Err(refuse(&format!(
                "countType '{other}' is not one of imageCountMoreThan, sinceImagePushed"
            )));
        }
    };
    Ok(count)
}

impl Rule {
    fn selects(&self, i: &Image) -> bool {
        match self.status {
            Status::Any => true,
            Status::Untagged => i.tags.is_empty(),
            Status::Tagged => {
                let prefix = |p: &String| i.tags.iter().any(|t| t.starts_with(p.as_str()));
                let pattern = |p: &String| i.tags.iter().any(|t| wildcard(p, t));
                !i.tags.is_empty()
                    && self.prefixes.iter().all(prefix)
                    && self.patterns.iter().all(pattern)
            }
        }
    }
}

/// The images a policy expires, with the priority of the rule that expires each.
pub(crate) fn expiring(rules: &[Rule], images: &[Image], now_ms: i64) -> Vec<(Image, i64)> {
    let protected = |i: &Image| {
        images
            .iter()
            .any(|other| other.children.contains(&i.digest))
    };
    let mut claimed: Vec<&str> = Vec::new();
    let mut out = Vec::new();
    for rule in rules {
        let mut picked: Vec<&Image> = images
            .iter()
            .filter(|i| !claimed.contains(&i.digest.as_str()) && rule.selects(i))
            .collect();
        claimed.extend(picked.iter().map(|i| i.digest.as_str()));
        picked.sort_by(|a, b| {
            b.pushed_ms
                .cmp(&a.pushed_ms)
                .then_with(|| a.digest.cmp(&b.digest))
        });
        let gone: Vec<&Image> = match rule.count {
            Count::MoreThan(n) => picked.into_iter().skip(n).collect(),
            Count::OlderThanDays(d) => picked
                .into_iter()
                .filter(|i| now_ms.saturating_sub(i.pushed_ms) > d.saturating_mul(DAY_MS))
                .collect(),
        };
        out.extend(
            gone.into_iter()
                .filter(|i| !protected(i))
                .map(|i| (i.clone(), rule.priority)),
        );
    }
    out
}

impl Core {
    /// Applies the repository's policy now: the images it expires are removed.
    pub(crate) fn apply_lifecycle(&mut self, key: &str) {
        let Some(repo) = self.repos.get(key).cloned() else {
            return;
        };
        let Some(Ok(rules)) = repo.lifecycle.as_deref().map(parse) else {
            return;
        };
        let now = self.now_ms();
        let images: Vec<Image> = self
            .images_in(&repo.account, &repo.name)
            .into_iter()
            .map(|(_, i)| i)
            .collect();
        for (image, _) in expiring(&rules, &images, now) {
            self.images.remove(&crate::model::image_key(
                &repo.account,
                &repo.name,
                &image.digest,
            ));
            self.effects.push(Effect::Delete {
                account: repo.account.clone(),
                repo: repo.name.clone(),
                digest: image.digest,
            });
        }
        if let Some(r) = self.repos.get_mut(key) {
            r.lifecycle_ran_ms = Some(now);
        }
    }

    pub(crate) fn lifecycle_policy(
        &mut self,
        op: Operation,
        r: &In<'_>,
    ) -> Result<Value, ApiError> {
        let (account, name) = (registry(r).to_owned(), r.s("repositoryName").to_owned());
        let key = repo_key(&account, &name);
        let repo = self.repo_mut(&account, &name)?;
        let (text, ran) = match op {
            Operation::PutLifecyclePolicy => {
                let text = r.s("lifecyclePolicyText").to_owned();
                parse(&text)?;
                repo.lifecycle = Some(text.clone());
                self.apply_lifecycle(&key);
                return Ok(
                    json!({"registryId": account, "repositoryName": name, "lifecyclePolicyText": text}),
                );
            }
            Operation::GetLifecyclePolicy => (repo.lifecycle.clone(), repo.lifecycle_ran_ms),
            _ => (repo.lifecycle.take(), repo.lifecycle_ran_ms),
        };
        let text = text.ok_or_else(|| no_policy(&name, &account))?;
        let mut out =
            json!({"registryId": account, "repositoryName": name, "lifecyclePolicyText": text});
        if let (Some(t), Some(o)) = (ran, out.as_object_mut()) {
            o.insert("lastEvaluatedAt".into(), secs(t));
        }
        Ok(out)
    }

    pub(crate) fn start_preview(&mut self, r: &In<'_>) -> Result<Value, ApiError> {
        let (account, name) = (registry(r).to_owned(), r.s("repositoryName").to_owned());
        let repo = self.repo(&account, &name)?;
        let text = r
            .opt("lifecyclePolicyText")
            .map(str::to_owned)
            .or_else(|| repo.lifecycle.clone())
            .ok_or_else(|| no_policy(&name, &account))?;
        let rules = parse(&text)?;
        let images: Vec<Image> = self
            .images_in(&account, &name)
            .into_iter()
            .map(|(_, i)| i)
            .collect();
        let expiring = expiring(&rules, &images, self.now_ms());
        self.previews.insert(
            repo_key(&account, &name),
            Preview {
                policy: text.clone(),
                expiring,
            },
        );
        // AWS answers IN_PROGRESS and finishes later; here it is finished when the call answers, and Get says COMPLETE.
        Ok(
            json!({"registryId": account, "repositoryName": name, "lifecyclePolicyText": text, "status": "IN_PROGRESS"}),
        )
    }

    pub(crate) fn get_preview(&mut self, r: &In<'_>) -> Result<Value, ApiError> {
        let (account, name) = (registry(r).to_owned(), r.s("repositoryName").to_owned());
        self.repo(&account, &name)?;
        let preview = self.previews.get(&repo_key(&account, &name)).ok_or_else(|| {
            // (memory)
            ApiError::modeled("LifecyclePolicyPreviewNotFoundException", format!("There is no preview result for the repository with name '{name}' in the registry with id '{account}'"))
        })?;
        let results: Vec<Value> = preview
            .expiring
            .iter()
            .map(|(i, priority)| {
                let mut v = json!({"imageDigest": i.digest, "imagePushedAt": secs(i.pushed_ms), "action": {"type": "EXPIRE"}, "appliedRulePriority": priority});
                if let (false, Some(o)) = (i.tags.is_empty(), v.as_object_mut()) {
                    o.insert("imageTags".into(), json!(i.tags));
                }
                v
            })
            .collect();
        Ok(json!({
            "registryId": account, "repositoryName": name, "lifecyclePolicyText": preview.policy,
            "status": "COMPLETE", "previewResults": results, "summary": {"expiringImageTotalCount": results.len()},
        }))
    }
}

/// (memory)
fn no_policy(name: &str, account: &str) -> ApiError {
    ApiError::modeled(
        "LifecyclePolicyNotFoundException",
        format!(
            "Lifecycle policy does not exist for the repository with name '{name}' in the registry with id '{account}'"
        ),
    )
}

#[cfg(test)]
mod tests;
