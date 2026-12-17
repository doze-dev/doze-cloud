//! What AWS does to an image after it is pushed, asked about: its scan and its replication. doze-cloud scans and copies nothing,
//! so the answers are the true ones for that: no scan exists, and the image is replicated nowhere. A repository or an image that
//! is not there is refused as everywhere else.

use aws_wire::ApiError;
use aws_wire::input::In;
use serde_json::{Value, json};

use crate::core::Core;
use crate::images::{Wanted, not_found};
use crate::model::Image;
use crate::registry::registry;

impl Core {
    /// The image a call's `imageId` names, with the account and repository it is in.
    fn image_asked(&self, r: &In<'_>) -> Result<(String, String, Wanted, Image), ApiError> {
        let (account, repo) = (registry(r).to_owned(), r.s("repositoryName").to_owned());
        self.repo(&account, &repo)?;
        let wanted = r.get("imageId").map_or(
            Wanted {
                digest: None,
                tag: None,
            },
            |id| Wanted::of(&id),
        );
        let image = self
            .find(&account, &repo, &wanted)
            .map_err(|_| not_found(&wanted, &repo, &account))?;
        Ok((account, repo, wanted, image))
    }

    pub(crate) fn describe_scan_findings(&self, r: &In<'_>) -> Result<Value, ApiError> {
        let (account, repo, wanted, _) = self.image_asked(r)?;
        Err(ApiError::modeled(
            "ScanNotFoundException",
            format!(
                "Image scan does not exist for the image with '{}' in the repository with name '{repo}' in the registry with id '{account}'",
                wanted.printed()
            ),
        ))
    }

    pub(crate) fn describe_replication_status(&self, r: &In<'_>) -> Result<Value, ApiError> {
        let (_, repo, wanted, image) = self.image_asked(r)?;
        let mut id = json!({"imageDigest": image.digest});
        if let (Some(tag), Some(o)) = (&wanted.tag, id.as_object_mut()) {
            o.insert("imageTag".into(), json!(tag));
        }
        Ok(json!({"repositoryName": repo, "imageId": id, "replicationStatuses": []}))
    }
}
