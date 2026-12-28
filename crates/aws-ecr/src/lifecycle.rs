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
use crate::errors::constraint;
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

const TEXT: &str = "LifecyclePolicyText";

/// A policy ECR reads and refuses, in its words.
fn refuse(why: &str) -> ApiError {
    constraint(TEXT, &format!("Lifecycle policy validation failure: {why}"))
}

/// A policy that does not fit ECR's JSON schema: its validator ends what it says with a newline (recorded 2026-12-17).
fn misshapen(why: &str) -> ApiError {
    refuse(&format!("{why}\n"))
}

fn unreadable() -> ApiError {
    constraint(
        TEXT,
        "Lifecycle policy parsing failure: Could not map policyString into LifecyclePolicy.",
    )
}

/// Refuses an object that lacks any of `members` (given in alphabetical order, as the validator lists them).
fn required(v: &Value, members: &[&str]) -> Result<(), ApiError> {
    let missing: Vec<String> = members
        .iter()
        .filter(|m| v.get(**m).is_none())
        .map(|m| format!("\"{m}\""))
        .collect();
    if missing.is_empty() {
        return Ok(());
    }
    Err(misshapen(&format!(
        "object has missing required properties ([{}])",
        missing.join(",")
    )))
}

fn at_least_one(v: &Value, member: &str) -> Result<i64, ApiError> {
    let n = v
        .get(member)
        .and_then(Value::as_i64)
        .ok_or_else(unreadable)?;
    if n < 1 {
        return Err(misshapen(&format!(
            "numeric instance is lower than the required minimum (minimum: 1, found: {n})"
        )));
    }
    Ok(n)
}

/// A policy's text as ECR keeps and answers it: the same document, written again without its spacing.
fn kept(text: &str) -> Result<String, ApiError> {
    parse(text)?;
    let doc: Value = serde_json::from_str(text).map_err(|_| unreadable())?;
    Ok(doc.to_string())
}

/// Reads a policy's rules, sorted by priority.
///
/// # Errors
/// What makes it a policy ECR would refuse.
pub(crate) fn parse(text: &str) -> Result<Vec<Rule>, ApiError> {
    let v: Value = serde_json::from_str(text).map_err(|_| unreadable())?;
    if !v.is_object() {
        return Err(unreadable());
    }
    required(&v, &["rules"])?;
    let rules = v
        .get("rules")
        .and_then(Value::as_array)
        .ok_or_else(unreadable)?;
    if rules.is_empty() {
        return Err(misshapen(
            "array is too short: must have at least 1 elements but instance has 0 elements",
        ));
    }
    let mut out: Vec<Rule> = rules.iter().map(rule).collect::<Result<_, _>>()?;
    out.sort_by_key(|r| r.priority);
    if out
        .windows(2)
        .any(|w| matches!(w, [a, b] if a.priority == b.priority))
    {
        return Err(refuse("Duplicate priority in multiple rules"));
    }
    if out.iter().filter(|r| r.status == Status::Any).count() > 1 {
        return Err(refuse(
            "Only one rule can specify 'ANY' tags per storage class.",
        ));
    }
    let any_at = out.iter().position(|r| r.status == Status::Any);
    if any_at.is_some_and(|at| at + 1 != out.len()) {
        // (memory)
        return Err(refuse(
            "a rule with tagStatus 'any' must have the highest value for rulePriority",
        ));
    }
    Ok(out)
}

/// One rule: held against the schema first, then against what its members mean together.
fn rule(v: &Value) -> Result<Rule, ApiError> {
    required(v, &["action", "rulePriority", "selection"])?;
    let priority = at_least_one(v, "rulePriority")?;
    let s = v.get("selection").ok_or_else(unreadable)?;
    required(s, &["countNumber", "countType", "tagStatus"])?;
    let n = at_least_one(s, "countNumber")?;
    let text = |k: &str| s.get(k).and_then(Value::as_str).unwrap_or_default();
    // ECR's schema has four count types and two actions; doze-cloud applies the two count types and `expire`.
    if !matches!(text("countType"), "imageCountMoreThan" | "sinceImagePushed") {
        return Err(misshapen(
            "instance failed to match exactly one schema (matched 0 out of 4)",
        ));
    }
    if v.pointer("/action/type").and_then(Value::as_str) != Some("expire") {
        return Err(misshapen(
            "instance failed to match exactly one schema (matched 0 out of 2)",
        ));
    }
    let status = match text("tagStatus") {
        "tagged" => Status::Tagged,
        "untagged" => Status::Untagged,
        "any" => Status::Any,
        // (memory)
        other => {
            return Err(misshapen(&format!(
                "instance value (\"{other}\") not found in enum (possible values: [\"tagged\",\"untagged\",\"any\"])"
            )));
        }
    };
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
    let (prefixes, patterns) = (list("tagPrefixList"), list("tagPatternList"));
    tags_fit(status, !prefixes.is_empty(), !patterns.is_empty())?;
    Ok(Rule {
        priority,
        status,
        prefixes,
        patterns,
        count: count_of(text("countType"), text("countUnit"), n)?,
    })
}

/// Whether a rule names tags as its `tagStatus` needs.
fn tags_fit(status: Status, prefixes: bool, patterns: bool) -> Result<(), ApiError> {
    let named = match (prefixes, patterns) {
        (true, _) => Some("tagPrefixList"),
        (false, true) => Some("tagPatternList"),
        (false, false) => None,
    };
    match (status, named) {
        (Status::Tagged, None) => Err(refuse(
            "Must specify tagPrefixList or tagPatternList when tagStatus=TAGGED.",
        )),
        // (memory)
        (Status::Tagged, Some(_)) if prefixes && patterns => Err(refuse(
            "Cannot specify both tagPrefixList and tagPatternList",
        )),
        (Status::Untagged, Some(list)) => Err(refuse(&format!(
            "Cannot specify {list} when tagStatus=UNTAGGED"
        ))),
        (Status::Any, Some(list)) => {
            Err(refuse(&format!("Cannot specify {list} when tagStatus=ANY")))
        }
        _ => Ok(()),
    }
}

/// A selection's count: how many to keep, or how many days old an image may be.
fn count_of(count_type: &str, unit: &str, n: i64) -> Result<Count, ApiError> {
    match (count_type, unit) {
        ("imageCountMoreThan", "") => Ok(Count::MoreThan(usize::try_from(n).unwrap_or(usize::MAX))),
        ("sinceImagePushed", "days") => Ok(Count::OlderThanDays(n)),
        // (memory)
        ("sinceImagePushed", _) => Err(refuse(
            "countUnit 'days' is required with countType 'sinceImagePushed'",
        )),
        // (memory)
        _ => Err(refuse(
            "countUnit is not allowed with countType 'imageCountMoreThan'",
        )),
    }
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
        for (image, _) in expiring(&rules, &images, aws_core::expiry::by(now)) {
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
                let text = kept(r.s("lifecyclePolicyText"))?;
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
        let text = match r.opt("lifecyclePolicyText") {
            Some(given) => kept(given)?,
            None => repo
                .lifecycle
                .clone()
                .ok_or_else(|| no_policy(&name, &account))?,
        };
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
            ApiError::modeled("LifecyclePolicyPreviewNotFoundException", format!("Lifecycle policy preview does not exist for the repository with name '{name}' in the registry with id '{account}'"))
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
