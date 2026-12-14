//! Repositories: make, describe, delete; tag mutability and scan-on-push (stored); the repository policy (stored, not
//! evaluated); tags; and the login token.

use aws_model_ecr::Operation;
use aws_wire::ApiError;
use aws_wire::input::In;
use serde_json::{Map, Value, json};

use crate::answer::{page, secs, with_token};
use crate::core::{Core, Effect};
use crate::errors::{invalid, no_repo};
use crate::model::{Repo, images_of, repo_arn, repo_key};
use crate::registry::registry;

/// The most tags a repository holds (AWS's limit for tagged resources).
const MAX_TAGS: usize = 50;
const MUTABILITY: [&str; 4] = [
    "MUTABLE",
    "IMMUTABLE",
    "IMMUTABLE_WITH_EXCLUSION",
    "MUTABLE_WITH_EXCLUSION",
];

impl Core {
    /// The repository a call names, or ECR's refusal.
    pub(crate) fn repo(&self, account: &str, name: &str) -> Result<&Repo, ApiError> {
        self.repos
            .get(&repo_key(account, name))
            .ok_or_else(|| no_repo(name, account))
    }

    pub(crate) fn repo_mut(&mut self, account: &str, name: &str) -> Result<&mut Repo, ApiError> {
        self.repos
            .get_mut(&repo_key(account, name))
            .ok_or_else(|| no_repo(name, account))
    }

    /// A repository as `DescribeRepositories` and the calls that answer one show it.
    pub(crate) fn repo_view(&self, r: &In<'_>, repo: &Repo) -> Value {
        let mut out = Map::new();
        out.insert(
            "repositoryArn".into(),
            json!(repo_arn(r.region(), &repo.account, &repo.name)),
        );
        out.insert("registryId".into(), json!(repo.account));
        out.insert("repositoryName".into(), json!(repo.name));
        let uri =
            crate::uri::repository(&r.caller().endpoint, &repo.account, r.region(), &repo.name);
        out.insert("repositoryUri".into(), json!(uri));
        out.insert("createdAt".into(), secs(repo.created_ms));
        out.insert("imageTagMutability".into(), json!(repo.mutability));
        if !repo.exclusions.is_empty() {
            let filters: Vec<Value> = repo
                .exclusions
                .iter()
                .map(|f| json!({"filterType": "WILDCARD", "filter": f}))
                .collect();
            out.insert(
                "imageTagMutabilityExclusionFilters".into(),
                Value::Array(filters),
            );
        }
        out.insert(
            "imageScanningConfiguration".into(),
            json!({"scanOnPush": repo.scan_on_push}),
        );
        let mut enc = json!({"encryptionType": repo.encryption});
        if let (Some(key), Some(o)) = (&repo.kms_key, enc.as_object_mut()) {
            o.insert("kmsKey".into(), json!(key));
        }
        out.insert("encryptionConfiguration".into(), enc);
        Value::Object(out)
    }

    pub(crate) fn create_repository(&mut self, r: &In<'_>) -> Result<Value, ApiError> {
        let (account, name) = (registry(r).to_owned(), r.s("repositoryName").to_owned());
        if !crate::uri::is_repository_name(&name) {
            return Err(invalid(
                "Invalid parameter at 'repositoryName' failed to satisfy constraint: 'must satisfy regular expression '(?:[a-z0-9]+(?:[._-][a-z0-9]+)*/)*[a-z0-9]+(?:[._-][a-z0-9]+)*''",
            ));
        }
        if self.repos.get(&repo_key(&account, &name)).is_some() {
            // (memory)
            return Err(ApiError::modeled(
                "RepositoryAlreadyExistsException",
                format!(
                    "The repository with name '{name}' already exists in the registry with id '{account}'"
                ),
            ));
        }
        let (mutability, exclusions) = mutability_of(r)?;
        let tags = r.key_values("tags", "Key", "Value");
        check_tags(&tags)?;
        let enc = r.get("encryptionConfiguration");
        let text = |v: Option<In<'_>>, k: &str| v.and_then(|e| e.opt(k)).map(str::to_owned);
        let repo = Repo {
            account: account.clone(),
            name: name.clone(),
            created_ms: self.now_ms(),
            mutability,
            exclusions,
            scan_on_push: r
                .pointer("/imageScanningConfiguration/scanOnPush")
                .and_then(|v| v.as_bool())
                .unwrap_or(false),
            encryption: text(enc, "encryptionType").unwrap_or_else(|| "AES256".to_owned()),
            kms_key: text(enc, "kmsKey"),
            tags,
            policy: None,
            lifecycle: None,
            lifecycle_ran_ms: None,
        };
        let view = self.repo_view(r, &repo);
        self.repos.insert(repo_key(&account, &name), repo);
        self.effects.push(Effect::Create {
            account,
            repo: name,
        });
        Ok(json!({ "repository": view }))
    }

    pub(crate) fn describe_repositories(&mut self, r: &In<'_>) -> Result<Value, ApiError> {
        let account = registry(r).to_owned();
        let names: Vec<&str> = r
            .list("repositoryNames")
            .iter()
            .filter_map(In::as_str)
            .collect();
        for name in &names {
            self.repo(&account, name)?;
        }
        let prefix = format!("{account}/");
        let rows = self
            .repos
            .with_prefix(&prefix)
            .filter(|(_, repo)| names.is_empty() || names.contains(&repo.name.as_str()))
            .map(|(k, repo)| (k.to_owned(), repo.clone()));
        let (repos, token) = page(rows, r, 100)?;
        let views: Vec<Value> = repos.iter().map(|repo| self.repo_view(r, repo)).collect();
        Ok(with_token(json!({ "repositories": views }), token))
    }

    pub(crate) fn delete_repository(&mut self, r: &In<'_>) -> Result<Value, ApiError> {
        let (account, name) = (registry(r).to_owned(), r.s("repositoryName").to_owned());
        let repo = self.repo(&account, &name)?.clone();
        let prefix = images_of(&account, &name);
        let digests: Vec<String> = self
            .images
            .with_prefix(&prefix)
            .map(|(_, i)| i.digest.clone())
            .collect();
        let force = r.flag("force").unwrap_or(false);
        if !digests.is_empty() && !force {
            // (memory)
            return Err(ApiError::modeled(
                "RepositoryNotEmptyException",
                format!(
                    "The repository with name '{name}' in registry with id '{account}' cannot be deleted because it still contains images"
                ),
            ));
        }
        for digest in digests {
            self.images
                .remove(&crate::model::image_key(&account, &name, &digest));
            self.effects.push(Effect::Delete {
                account: account.clone(),
                repo: name.clone(),
                digest,
            });
        }
        self.previews.remove(&repo_key(&account, &name));
        let view = self.repo_view(r, &repo);
        self.repos.remove(&repo_key(&account, &name));
        Ok(json!({ "repository": view }))
    }

    pub(crate) fn put_mutability(&mut self, r: &In<'_>) -> Result<Value, ApiError> {
        let (mutability, exclusions) = mutability_of(r)?;
        let repo = self.repo_mut(registry(r), r.s("repositoryName"))?;
        repo.mutability.clone_from(&mutability);
        repo.exclusions.clone_from(&exclusions);
        let mut out = json!({
            "registryId": registry(r),
            "repositoryName": r.s("repositoryName"),
            "imageTagMutability": mutability,
        });
        if let (false, Some(o)) = (exclusions.is_empty(), out.as_object_mut()) {
            o.insert(
                "imageTagMutabilityExclusionFilters".into(),
                r.json("imageTagMutabilityExclusionFilters")
                    .unwrap_or(Value::Null),
            );
        }
        Ok(out)
    }

    pub(crate) fn put_scanning(&mut self, r: &In<'_>) -> Result<Value, ApiError> {
        let scan = r
            .pointer("/imageScanningConfiguration/scanOnPush")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        self.repo_mut(registry(r), r.s("repositoryName"))?
            .scan_on_push = scan;
        Ok(json!({
            "registryId": registry(r),
            "repositoryName": r.s("repositoryName"),
            "imageScanningConfiguration": {"scanOnPush": scan},
        }))
    }

    pub(crate) fn repository_policy(
        &mut self,
        op: Operation,
        r: &In<'_>,
    ) -> Result<Value, ApiError> {
        let (account, name) = (registry(r).to_owned(), r.s("repositoryName").to_owned());
        let repo = self.repo_mut(&account, &name)?;
        let policy = match op {
            Operation::SetRepositoryPolicy => {
                let text = r.s("policyText").to_owned();
                if serde_json::from_str::<Map<String, Value>>(&text).is_err() {
                    // (memory)
                    return Err(invalid(
                        "Invalid parameter at 'PolicyText' failed to satisfy constraint: 'Invalid repository policy provided'",
                    ));
                }
                repo.policy = Some(text.clone());
                text
            }
            Operation::GetRepositoryPolicy => repo
                .policy
                .clone()
                .ok_or_else(|| no_policy(&name, &account))?,
            _ => repo
                .policy
                .take()
                .ok_or_else(|| no_policy(&name, &account))?,
        };
        Ok(json!({"registryId": account, "repositoryName": name, "policyText": policy}))
    }

    /// The repository an ARN names, in this region.
    fn by_arn(&mut self, r: &In<'_>) -> Result<&mut Repo, ApiError> {
        let arn = r.s("resourceArn");
        let prefix = format!("arn:aws:ecr:{}:", r.region());
        let found = arn
            .strip_prefix(&prefix)
            .and_then(|rest| rest.split_once(":repository/"))
            .map(|(account, name)| repo_key(account, name));
        found
            .and_then(|key| self.repos.get_mut(&key))
            // (memory)
            .ok_or_else(|| invalid(format!("Invalid parameter at 'resourceArn' failed to satisfy constraint: 'Invalid ARN: {arn}'")))
    }

    pub(crate) fn tag_resource(&mut self, r: &In<'_>) -> Result<Value, ApiError> {
        let new = r.key_values("tags", "Key", "Value");
        let repo = self.by_arn(r)?;
        let mut tags = repo.tags.clone();
        for (k, v) in new {
            match tags.iter_mut().find(|(key, _)| *key == k) {
                Some(slot) => slot.1 = v,
                None => tags.push((k, v)),
            }
        }
        check_tags(&tags)?;
        repo.tags = tags;
        Ok(json!({}))
    }

    pub(crate) fn untag_resource(&mut self, r: &In<'_>) -> Result<Value, ApiError> {
        let keys = r.strings("tagKeys");
        self.by_arn(r)?.tags.retain(|(k, _)| !keys.contains(k));
        Ok(json!({}))
    }

    pub(crate) fn list_tags(&mut self, r: &In<'_>) -> Result<Value, ApiError> {
        let tags: Vec<Value> = self
            .by_arn(r)?
            .tags
            .iter()
            .map(aws_wire::tags::entry)
            .collect();
        Ok(json!({ "tags": tags }))
    }

    /// `GetAuthorizationToken`: one token for the caller's registry, good for 12 hours ([`crate::token`]).
    pub(crate) fn authorization_token(&mut self, r: &In<'_>) -> Result<Value, ApiError> {
        let account = r.account();
        let (token, expires) = self
            .tokens
            .mint(account, self.now_ms())
            .map_err(ApiError::internal)?;
        let proxy = crate::uri::proxy_endpoint(&r.caller().endpoint, account, r.region());
        Ok(json!({"authorizationData": [{
            "authorizationToken": token,
            "expiresAt": secs(expires),
            "proxyEndpoint": proxy,
        }]}))
    }
}

/// (memory)
fn no_policy(name: &str, account: &str) -> ApiError {
    ApiError::modeled(
        "RepositoryPolicyNotFoundException",
        format!(
            "Repository policy does not exist for the repository with name '{name}' in the registry with id '{account}'"
        ),
    )
}

/// The tag mutability a create or `PutImageTagMutability` asks for, and its exclusion filters.
fn mutability_of(r: &In<'_>) -> Result<(String, Vec<String>), ApiError> {
    let mutability = r.opt("imageTagMutability").unwrap_or("MUTABLE").to_owned();
    if !MUTABILITY.contains(&mutability.as_str()) {
        return Err(invalid(format!(
            "Invalid parameter at 'imageTagMutability' failed to satisfy constraint: 'Member must satisfy enum value set: [{}]'",
            MUTABILITY.join(", ")
        )));
    }
    let exclusions: Vec<String> = r
        .list("imageTagMutabilityExclusionFilters")
        .iter()
        .filter_map(|f| f.opt("filter"))
        .map(str::to_owned)
        .collect();
    let wants = mutability.ends_with("_WITH_EXCLUSION");
    if wants == exclusions.is_empty() {
        // (memory)
        return Err(invalid(if wants {
            "Image tag mutability exclusion filters are required when imageTagMutability is IMMUTABLE_WITH_EXCLUSION or MUTABLE_WITH_EXCLUSION."
        } else {
            "Image tag mutability exclusion filters can only be used with IMMUTABLE_WITH_EXCLUSION or MUTABLE_WITH_EXCLUSION."
        }));
    }
    Ok((mutability, exclusions))
}

fn check_tags(tags: &[(String, String)]) -> Result<(), ApiError> {
    if tags.len() > MAX_TAGS {
        // (memory)
        return Err(ApiError::modeled(
            "TooManyTagsException",
            "The number of tags on a resource cannot exceed 50.",
        ));
    }
    if tags.iter().any(|(k, _)| k.is_empty()) {
        return Err(ApiError::modeled(
            "InvalidTagParameterException",
            "A tag key cannot be empty.",
        ));
    }
    Ok(())
}
