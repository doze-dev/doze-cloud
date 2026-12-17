//! Images: `DescribeImages`, `ListImages`, `BatchGetImage`, `BatchDeleteImage` and `PutImage`, answered from the image records;
//! and what a manifest that reached the content store becomes in them.

use aws_wire::ApiError;
use aws_wire::input::In;
use doze_oci::Manifest;
use serde_json::{Map, Value, json};

use crate::answer::{page, secs, with_token};
use crate::core::{Core, Effect, Pushed};
use crate::errors::constraint;
use crate::model::{Image, image_key, images_of};
use crate::registry::registry;

/// How an `imageIds` entry names an image.
pub(crate) struct Wanted {
    pub(crate) digest: Option<String>,
    pub(crate) tag: Option<String>,
}

impl Wanted {
    pub(crate) fn of(v: &In<'_>) -> Self {
        let text = |k: &str| v.opt(k).filter(|s| !s.is_empty()).map(str::to_owned);
        Self {
            digest: text("imageDigest"),
            tag: text("imageTag"),
        }
    }

    /// The id as ECR prints it in a refusal.
    pub(crate) fn printed(&self) -> String {
        format!(
            "{{imageDigest:'{}', imageTag:'{}'}}",
            self.digest.as_deref().unwrap_or("null"),
            self.tag.as_deref().unwrap_or("null"),
        )
    }

    pub(crate) fn id(&self) -> Value {
        let mut out = Map::new();
        if let Some(d) = &self.digest {
            out.insert("imageDigest".into(), json!(d));
        }
        if let Some(t) = &self.tag {
            out.insert("imageTag".into(), json!(t));
        }
        Value::Object(out)
    }
}

impl Core {
    /// Every image of a repository, by key.
    pub(crate) fn images_in(&self, account: &str, repo: &str) -> Vec<(String, Image)> {
        self.images
            .with_prefix(&images_of(account, repo))
            .map(|(k, i)| (k.to_owned(), i.clone()))
            .collect()
    }

    /// The image `wanted` names, or why not (`ImageFailureCode`).
    pub(crate) fn find(
        &self,
        account: &str,
        repo: &str,
        wanted: &Wanted,
    ) -> Result<Image, &'static str> {
        let by_tag = |tag: &str| {
            self.images
                .with_prefix(&images_of(account, repo))
                .find(|(_, i)| i.tags.iter().any(|t| t == tag))
                .map(|(_, i)| i.clone())
        };
        match (&wanted.digest, &wanted.tag) {
            (Some(d), tag) => {
                let image = self
                    .images
                    .get(&image_key(account, repo, d))
                    .cloned()
                    .ok_or("ImageNotFound")?;
                match tag {
                    Some(t) if !image.tags.contains(t) => Err("ImageTagDoesNotMatchDigest"),
                    _ => Ok(image),
                }
            }
            (None, Some(t)) => by_tag(t).ok_or("ImageNotFound"),
            (None, None) => Err("MissingDigestAndTag"),
        }
    }

    fn detail(&self, r: &In<'_>, repo: &str, i: &Image) -> Value {
        let mut out = Map::new();
        out.insert("registryId".into(), json!(registry(r)));
        out.insert("repositoryName".into(), json!(repo));
        out.insert("imageDigest".into(), json!(i.digest));
        if !i.tags.is_empty() {
            out.insert("imageTags".into(), json!(i.tags));
        }
        out.insert("imageSizeInBytes".into(), json!(i.size));
        out.insert("imagePushedAt".into(), secs(i.pushed_ms));
        out.insert("imageManifestMediaType".into(), json!(i.media_type));
        if let Some(a) = &i.artifact_type {
            out.insert("artifactMediaType".into(), json!(a));
        }
        if let Some(t) = i.last_pull_ms {
            out.insert("lastRecordedPullTime".into(), secs(t));
        }
        if let Some(s) = &i.subject {
            out.insert("subjectManifestDigest".into(), json!(s));
        }
        out.insert("imageStatus".into(), json!("ACTIVE"));
        Value::Object(out)
    }

    pub(crate) fn describe_images(&mut self, r: &In<'_>) -> Result<Value, ApiError> {
        let (account, repo) = (registry(r).to_owned(), r.s("repositoryName").to_owned());
        self.repo(&account, &repo)?;
        let ids = r.list("imageIds");
        if !ids.is_empty() {
            let mut details = Vec::new();
            for id in ids {
                let wanted = Wanted::of(&id);
                let image = self
                    .find(&account, &repo, &wanted)
                    .map_err(|_| not_found(&wanted, &repo, &account))?;
                details.push(self.detail(r, &repo, &image));
            }
            return Ok(json!({ "imageDetails": details }));
        }
        let status = r
            .pointer("/filter/tagStatus")
            .and_then(|v| v.as_str())
            .unwrap_or("ANY");
        let rows = self
            .images_in(&account, &repo)
            .into_iter()
            .filter(|(_, i)| tag_status(i, status));
        let (images, token) = page(rows, r, 100)?;
        let details: Vec<Value> = images.iter().map(|i| self.detail(r, &repo, i)).collect();
        Ok(with_token(json!({ "imageDetails": details }), token))
    }

    pub(crate) fn list_images(&mut self, r: &In<'_>) -> Result<Value, ApiError> {
        let (account, repo) = (registry(r).to_owned(), r.s("repositoryName").to_owned());
        self.repo(&account, &repo)?;
        let status = r
            .pointer("/filter/tagStatus")
            .and_then(|v| v.as_str())
            .unwrap_or("ANY");
        let mut rows = Vec::new();
        for (key, i) in self.images_in(&account, &repo) {
            if i.tags.is_empty() && status != "TAGGED" {
                rows.push((key.clone(), json!({"imageDigest": i.digest})));
            }
            if status != "UNTAGGED" {
                for t in &i.tags {
                    rows.push((
                        format!("{key}:{t}"),
                        json!({"imageDigest": i.digest, "imageTag": t}),
                    ));
                }
            }
        }
        let (ids, token) = page(rows.into_iter(), r, 100)?;
        Ok(with_token(json!({ "imageIds": ids }), token))
    }

    pub(crate) fn batch_get_image(&mut self, r: &In<'_>) -> Result<Value, ApiError> {
        let (account, repo) = (registry(r).to_owned(), r.s("repositoryName").to_owned());
        self.repo(&account, &repo)?;
        let (mut images, mut failures) = (Vec::new(), Vec::new());
        for id in r.list("imageIds") {
            let wanted = Wanted::of(&id);
            match self.find(&account, &repo, &wanted) {
                Ok(i) => {
                    let mut image_id = json!({"imageDigest": i.digest});
                    if let (Some(t), Some(o)) = (&wanted.tag, image_id.as_object_mut()) {
                        o.insert("imageTag".into(), json!(t));
                    }
                    images.push(json!({
                        "registryId": account, "repositoryName": repo, "imageId": image_id,
                        "imageManifest": i.manifest, "imageManifestMediaType": i.media_type,
                    }));
                }
                Err(code) => failures.push(failure(&wanted, code)),
            }
        }
        Ok(json!({ "images": images, "failures": failures }))
    }

    pub(crate) fn batch_delete_image(&mut self, r: &In<'_>) -> Result<Value, ApiError> {
        let (account, repo) = (registry(r).to_owned(), r.s("repositoryName").to_owned());
        self.repo(&account, &repo)?;
        let (mut deleted, mut failures) = (Vec::new(), Vec::new());
        for id in r.list("imageIds") {
            let wanted = Wanted::of(&id);
            match self.delete_one(&account, &repo, &wanted) {
                Ok(ids) => deleted.extend(ids),
                Err(code) => failures.push(failure(&wanted, code)),
            }
        }
        Ok(json!({ "imageIds": deleted, "failures": failures }))
    }

    /// Removes a tag (and the image with its last tag), or an image by digest with all its tags. Answers the ids removed.
    pub(crate) fn delete_one(
        &mut self,
        account: &str,
        repo: &str,
        wanted: &Wanted,
    ) -> Result<Vec<Value>, &'static str> {
        let image = self.find(account, repo, wanted)?;
        let key = image_key(account, repo, &image.digest);
        if let (Some(tag), None) = (&wanted.tag, &wanted.digest)
            && image.tags.len() > 1
        {
            if let Some(i) = self.images.get_mut(&key) {
                i.tags.retain(|t| t != tag);
            }
            let effect = Effect::Untag {
                account: account.to_owned(),
                repo: repo.to_owned(),
                tag: tag.clone(),
            };
            self.effects.push(effect);
            return Ok(vec![json!({"imageDigest": image.digest, "imageTag": tag})]);
        }
        if self.referenced(account, repo, &image.digest) {
            return Err("ImageReferencedByManifestList");
        }
        self.images.remove(&key);
        let effect = Effect::Delete {
            account: account.to_owned(),
            repo: repo.to_owned(),
            digest: image.digest.clone(),
        };
        self.effects.push(effect);
        if image.tags.is_empty() {
            return Ok(vec![json!({"imageDigest": image.digest})]);
        }
        Ok(image
            .tags
            .iter()
            .map(|t| json!({"imageDigest": image.digest, "imageTag": t}))
            .collect())
    }

    /// Whether an index in the repository names the manifest.
    pub(crate) fn referenced(&self, account: &str, repo: &str, digest: &str) -> bool {
        self.images
            .with_prefix(&images_of(account, repo))
            .any(|(_, i)| i.children.iter().any(|c| c == digest))
    }

    /// `PutImage`: checked here; the manifest goes to the content store as an [`Effect::Push`], and the answer waits for it.
    pub(crate) fn put_image(&mut self, r: &In<'_>) -> Result<Value, ApiError> {
        let (account, repo) = (registry(r).to_owned(), r.s("repositoryName").to_owned());
        let tag = r.opt("imageTag").map(str::to_owned);
        if tag.as_deref().is_some_and(|t| !is_tag(t)) {
            return Err(constraint(
                "imageTag",
                "must satisfy regular expression '^[a-zA-Z0-9-_.]{1,300}$'",
            ));
        }
        let manifest = r.s("imageManifest").to_owned();
        let digest = doze_oci::Digest::of(manifest.as_bytes()).to_string();
        if let Some(claimed) = r.opt("imageDigest").filter(|d| !d.is_empty())
            && claimed != digest
        {
            // (memory)
            return Err(ApiError::modeled(
                "ImageDigestDoesNotMatchException",
                format!(
                    "Invalid parameter at 'imageDigest' failed to satisfy constraint: 'The calculated digest {digest} does not match the provided digest {claimed}'"
                ),
            ));
        }
        let declared = r.opt("imageManifestMediaType");
        // ECR says this of any manifest it cannot read, one of an unknown schema version too.
        let parsed = Manifest::parse_any(manifest.as_bytes(), declared)
            .map_err(|_| constraint("ImageManifest", "Invalid JSON syntax"))?;
        let media_type = declared.map_or_else(|| media_type_of(&parsed, &manifest), str::to_owned);
        if let Err(e) = self.admit(&account, &repo, tag.as_deref(), &digest) {
            if &*e.code != "TAG_INVALID" {
                return Err(crate::errors::no_repo(&repo, &account));
            }
            let push = Box::new(Pushed {
                account,
                repo,
                tag,
                digest,
                media_type,
                manifest,
            });
            self.effects.push(Effect::Immutable {
                push,
                refusal: e.message,
            });
            return Ok(Value::Null);
        }
        let existing = self.images.get(&image_key(&account, &repo, &digest));
        if existing.is_some_and(|i| tag.as_ref().is_none_or(|t| i.tags.contains(t))) {
            // (memory)
            return Err(ApiError::modeled(
                "ImageAlreadyExistsException",
                format!(
                    "Image with digest '{digest}' and tag '{}' already exists in the repository with name '{repo}' in registry with id '{account}'",
                    tag.as_deref().unwrap_or("null")
                ),
            ));
        }
        let pushed = Pushed {
            account,
            repo,
            tag,
            digest,
            media_type,
            manifest,
        };
        self.effects.push(Effect::Push(Box::new(pushed)));
        Ok(Value::Null)
    }

    /// The answer of a `PutImage` whose manifest is now recorded.
    pub(crate) fn put_answer(p: &Pushed) -> Value {
        let mut id = json!({"imageDigest": p.digest});
        if let (Some(t), Some(o)) = (&p.tag, id.as_object_mut()) {
            o.insert("imageTag".into(), json!(t));
        }
        json!({"image": {
            "registryId": p.account, "repositoryName": p.repo, "imageId": id,
            "imageManifest": p.manifest, "imageManifestMediaType": p.media_type,
        }})
    }

    /// Records a manifest that reached the content store: its image, and its tag moved to it. Then the repository's lifecycle
    /// policy runs, as a push is what makes an image count.
    pub(crate) fn record(&mut self, p: &Pushed) {
        let key = image_key(&p.account, &p.repo, &p.digest);
        if let Some(tag) = &p.tag {
            let prefix = images_of(&p.account, &p.repo);
            let holders: Vec<String> = self
                .images
                .with_prefix(&prefix)
                .filter(|(_, i)| i.tags.contains(tag))
                .map(|(k, _)| k.to_owned())
                .collect();
            for k in holders {
                if let Some(i) = self.images.get_mut(&k) {
                    i.tags.retain(|t| t != tag);
                }
            }
        }
        let (size, children, subject, artifact) = self.shape_of(p);
        let now = self.now_ms();
        let mut image = self.images.get(&key).cloned().unwrap_or(Image {
            digest: p.digest.clone(),
            tags: Vec::new(),
            pushed_ms: now,
            size,
            media_type: p.media_type.clone(),
            artifact_type: artifact,
            manifest: p.manifest.clone(),
            children,
            subject,
            last_pull_ms: None,
        });
        if let Some(tag) = &p.tag {
            image.tags.push(tag.clone());
            image.pushed_ms = now;
        }
        self.images.insert(key, image);
        self.apply_lifecycle(&crate::model::repo_key(&p.account, &p.repo));
    }

    /// An image's size, the manifests it names, its subject and its artifact type.
    fn shape_of(&self, p: &Pushed) -> (u64, Vec<String>, Option<String>, Option<String>) {
        match Manifest::parse_any(p.manifest.as_bytes(), Some(&p.media_type)) {
            Ok(Manifest::Image(m)) => {
                // ECR's size is the config's and the layers' (recorded 2026-12-17).
                let size = m
                    .layers
                    .iter()
                    .fold(m.config.size, |s, l| s.saturating_add(l.size));
                let artifact = m
                    .artifact_type
                    .clone()
                    .or_else(|| Some(m.config.media_type.clone()));
                (
                    size,
                    Vec::new(),
                    m.subject.map(|s| s.digest.to_string()),
                    artifact,
                )
            }
            Ok(Manifest::Index(ix)) => {
                let children: Vec<String> =
                    ix.manifests.iter().map(|d| d.digest.to_string()).collect();
                let size = children
                    .iter()
                    .filter_map(|c| self.images.get(&image_key(&p.account, &p.repo, c)))
                    .map(|i| i.size)
                    .max()
                    .unwrap_or(0);
                (
                    size,
                    children,
                    ix.subject.map(|s| s.digest.to_string()),
                    ix.artifact_type,
                )
            }
            Err(_) => (0, Vec::new(), None, None),
        }
    }
}

/// Whether an image passes a `tagStatus` filter.
fn tag_status(i: &Image, status: &str) -> bool {
    match status {
        "TAGGED" => !i.tags.is_empty(),
        "UNTAGGED" => i.tags.is_empty(),
        _ => true,
    }
}

/// The manifest's own media type, or the one its shape says.
fn media_type_of(parsed: &Manifest, text: &str) -> String {
    let own = serde_json::from_str::<Value>(text).ok().and_then(|v| {
        v.get("mediaType")
            .and_then(Value::as_str)
            .map(str::to_owned)
    });
    own.unwrap_or_else(|| match parsed {
        Manifest::Image(_) => doze_oci::OCI_MANIFEST.to_owned(),
        Manifest::Index(_) => doze_oci::OCI_INDEX.to_owned(),
    })
}

/// (memory) The reason ECR gives with each failure code.
fn failure(wanted: &Wanted, code: &str) -> Value {
    let reason = match code {
        "ImageNotFound" => "Requested image not found",
        "ImageTagDoesNotMatchDigest" => "Invalid image tag for image digest",
        "MissingDigestAndTag" => "Invalid request parameters: both tag and digest cannot be null",
        "ImageReferencedByManifestList" => "Requested image referenced by manifest list",
        _ => "",
    };
    json!({"imageId": wanted.id(), "failureCode": code, "failureReason": reason})
}

/// Whether `PutImage` takes `tag`: `^[a-zA-Z0-9-_.]{1,300}$`, which is ECR's rule and not in its model.
fn is_tag(tag: &str) -> bool {
    (1..=300).contains(&tag.len())
        && tag
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
}

pub(crate) fn not_found(wanted: &Wanted, repo: &str, account: &str) -> ApiError {
    ApiError::modeled(
        "ImageNotFoundException",
        format!(
            "The image with imageId {} does not exist within the repository with name '{repo}' in the registry with id '{account}'",
            wanted.printed()
        ),
    )
}
