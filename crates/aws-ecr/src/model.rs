//! What ECR keeps beside the registry's content store: repositories and their settings, and one record per image (its manifest
//! text, tags, size and push time). Records are postcard behind a version byte; the registry holds the bytes of every blob.

use serde::{Deserialize, Serialize};

/// A repository. Keyed `<account>/<name>`.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct Repo {
    pub(crate) account: String,
    pub(crate) name: String,
    pub(crate) created_ms: i64,
    /// `MUTABLE`, `IMMUTABLE`, `IMMUTABLE_WITH_EXCLUSION` or `MUTABLE_WITH_EXCLUSION`.
    pub(crate) mutability: String,
    /// The wildcard filters of the two `_WITH_EXCLUSION` settings.
    pub(crate) exclusions: Vec<String>,
    /// Stored and reported; nothing is scanned.
    pub(crate) scan_on_push: bool,
    pub(crate) encryption: String,
    pub(crate) kms_key: Option<String>,
    pub(crate) tags: Vec<(String, String)>,
    /// The repository policy, as given. Stored, not evaluated.
    pub(crate) policy: Option<String>,
    /// The lifecycle policy, as given. Applied (`lifecycle.rs`).
    pub(crate) lifecycle: Option<String>,
    /// When the lifecycle policy was last applied.
    pub(crate) lifecycle_ran_ms: Option<i64>,
}

/// An image: one manifest in a repository. Keyed `<account>/<repo>@<digest>` (a repository name has no `@`).
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub(crate) struct Image {
    pub(crate) digest: String,
    pub(crate) tags: Vec<String>,
    pub(crate) pushed_ms: i64,
    /// ECR's `imageSizeInBytes`: the config's size and the layers' compressed sizes; for an index, the largest of its manifests'.
    pub(crate) size: u64,
    pub(crate) media_type: String,
    /// The config's media type (ECR's `artifactMediaType`), or an artifact's `artifactType`.
    pub(crate) artifact_type: Option<String>,
    pub(crate) manifest: String,
    /// The manifests an index names.
    pub(crate) children: Vec<String>,
    /// A referrer's subject.
    pub(crate) subject: Option<String>,
    pub(crate) last_pull_ms: Option<i64>,
}

pub(crate) fn repo_key(account: &str, name: &str) -> String {
    format!("{account}/{name}")
}

pub(crate) fn image_key(account: &str, repo: &str, digest: &str) -> String {
    format!("{account}/{repo}@{digest}")
}

/// The prefix every image key of a repository starts with.
pub(crate) fn images_of(account: &str, repo: &str) -> String {
    format!("{account}/{repo}@")
}

pub(crate) fn repo_arn(region: &str, account: &str, name: &str) -> String {
    format!("arn:aws:ecr:{region}:{account}:repository/{name}")
}

impl Repo {
    /// Whether pushing `tag` over another image is refused: an immutable repository, or a tag an exclusion filter turns around.
    pub(crate) fn tag_is_immutable(&self, tag: &str) -> bool {
        let excluded = self.exclusions.iter().any(|f| wildcard(f, tag));
        match self.mutability.as_str() {
            "IMMUTABLE" => true,
            "IMMUTABLE_WITH_EXCLUSION" => !excluded,
            "MUTABLE_WITH_EXCLUSION" => excluded,
            _ => false,
        }
    }
}

/// Whether `text` matches `pattern`, where `*` stands for any run of characters (ECR's `WILDCARD` filters and lifecycle tag
/// patterns).
pub(crate) fn wildcard(pattern: &str, text: &str) -> bool {
    let parts: Vec<&str> = pattern.split('*').collect();
    let [first, middle @ .., last] = parts.as_slice() else {
        return pattern == text;
    };
    let Some(mut rest) = text.strip_prefix(first) else {
        return false;
    };
    for part in middle {
        match rest.find(part) {
            Some(at) => rest = rest.get(at + part.len()..).unwrap_or_default(),
            None => return false,
        }
    }
    rest.len() >= last.len() && rest.ends_with(last)
}

#[cfg(test)]
mod tests {
    use super::wildcard;

    #[test]
    fn wildcards_match_runs() {
        assert!(wildcard("v*", "v1.2"));
        assert!(wildcard("*-rc", "1.0-rc"));
        assert!(wildcard("a*b*c", "aXbYc"));
        assert!(wildcard("latest", "latest"));
        assert!(wildcard("*", ""));
        assert!(!wildcard("v*", "x1"));
        assert!(!wildcard("a*a", "a"));
        assert!(!wildcard("prod", "prod1"));
    }
}
