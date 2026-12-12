//! What the registry's data plane asks the actor: whether a repository exists, whether a push may land, and what a push, a
//! delete or a pull changed. A refusal is an [`ApiError`] whose code is the registry API's (`NAME_UNKNOWN`, `TAG_INVALID`), which
//! the data plane writes as the registry's error document.

use aws_wire::ApiError;
use serde_json::{Value, json};

use crate::core::{Core, Request};
use crate::images::Wanted;
use crate::model::{image_key, images_of, repo_key};

/// How often a pull is written down: ECR refreshes `lastRecordedPullTime` "at least once every 24 hours"; an hour is closer.
const PULL_EVERY_MS: i64 = 60 * 60 * 1000;

/// (memory) The registry API's refusal of a repository that does not exist, in ECR's words.
pub(crate) fn name_unknown(repo: &str, account: &str) -> ApiError {
    ApiError::new(
        404,
        "NAME_UNKNOWN",
        format!(
            "The repository with name '{repo}' does not exist in the registry with id '{account}'"
        ),
    )
}

impl Core {
    /// Answers the data plane.
    pub(crate) fn plane(&mut self, req: Request) -> Result<Value, ApiError> {
        match req {
            Request::Admit {
                account,
                repo,
                tag,
                digest,
            } => self
                .admit(&account, &repo, tag.as_deref(), &digest)
                .map(|()| Value::Null),
            Request::Exists { account, repo } => self
                .repos
                .get(&repo_key(&account, &repo))
                .map(|_| Value::Null)
                .ok_or_else(|| name_unknown(&repo, &account)),
            Request::Pushed(p) => {
                self.record(&p);
                Ok(Value::Null)
            }
            Request::Removed {
                account,
                repo,
                reference,
            } => {
                self.removed(&account, &repo, &reference);
                Ok(Value::Null)
            }
            Request::Pulled {
                account,
                repo,
                reference,
            } => {
                self.pulled(&account, &repo, &reference);
                Ok(Value::Null)
            }
            Request::Catalog { account } => {
                let prefix = format!("{account}/");
                let names: Vec<&str> = self
                    .repos
                    .with_prefix(&prefix)
                    .map(|(_, r)| r.name.as_str())
                    .collect();
                Ok(json!(names))
            }
            Request::Live => {
                let live: Vec<Value> = self
                    .repos
                    .iter()
                    .flat_map(|(_, r)| {
                        self.images_in(&r.account, &r.name)
                            .into_iter()
                            .map(|(_, i)| json!([r.account, r.name, i.digest]))
                    })
                    .collect();
                Ok(Value::Array(live))
            }
            Request::Call(_) | Request::Data(_) => Ok(Value::Null),
        }
    }

    /// Whether a manifest with `digest` may be pushed to `repo` under `tag`.
    pub(crate) fn admit(
        &self,
        account: &str,
        repo: &str,
        tag: Option<&str>,
        digest: &str,
    ) -> Result<(), ApiError> {
        let found = self
            .repos
            .get(&repo_key(account, repo))
            .ok_or_else(|| name_unknown(repo, account))?;
        let Some(tag) = tag else { return Ok(()) };
        if !found.tag_is_immutable(tag) {
            return Ok(());
        }
        let taken = self
            .images
            .with_prefix(&images_of(account, repo))
            .any(|(_, i)| i.digest != digest && i.tags.iter().any(|t| t == tag));
        if taken {
            // (memory) what `docker push` prints as `tag invalid: ...`.
            return Err(ApiError::new(
                400,
                "TAG_INVALID",
                format!(
                    "The image tag '{tag}' already exists in the '{repo}' repository and cannot be overwritten because the tag is immutable."
                ),
            ));
        }
        Ok(())
    }

    /// A manifest deleted by digest, or a tag deleted, through the registry API.
    fn removed(&mut self, account: &str, repo: &str, reference: &str) {
        if reference.contains(':') {
            self.images.remove(&image_key(account, repo, reference));
            return;
        }
        let wanted = Wanted {
            digest: None,
            tag: Some(reference.to_owned()),
        };
        if let Ok(image) = self.find(account, repo, &wanted)
            && let Some(i) = self
                .images
                .get_mut(&image_key(account, repo, &image.digest))
        {
            i.tags.retain(|t| t != reference);
        }
    }

    fn pulled(&mut self, account: &str, repo: &str, reference: &str) {
        let wanted = if reference.contains(':') {
            Wanted {
                digest: Some(reference.to_owned()),
                tag: None,
            }
        } else {
            Wanted {
                digest: None,
                tag: Some(reference.to_owned()),
            }
        };
        let now = self.now_ms();
        if let Ok(image) = self.find(account, repo, &wanted)
            && image
                .last_pull_ms
                .is_none_or(|t| now.saturating_sub(t) >= PULL_EVERY_MS)
            && let Some(i) = self
                .images
                .get_mut(&image_key(account, repo, &image.digest))
        {
            i.last_pull_ms = Some(now);
        }
    }
}
