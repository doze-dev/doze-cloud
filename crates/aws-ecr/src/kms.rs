//! The KMS key a repository is made with: it must exist, as on ECR, which answers KMS's own refusal wrapped in its
//! `KmsException` (recorded 2026-12-17). Nothing is encrypted with it. `alias/aws/ecr` is ECR's own key, which AWS makes on first
//! use and is not asked after; neither is any key when doze-cloud serves no KMS.

use aws_wire::input::In;
use aws_wire::service::Call;
use aws_wire::{ApiError, RequestId};
use serde_json::json;

use crate::core::Core;
use crate::model::repo_key;
use crate::registry::registry;

/// ECR's own key, by the end of its alias name or ARN.
const OWN_KEY: &str = "alias/aws/ecr";

impl Core {
    /// Refuses a `CreateRepository` that names a key KMS does not know. A repository that is there already is left to say so.
    pub(crate) async fn kms_key_exists(&self, call: &Call) -> Result<(), ApiError> {
        let r = In::of(&aws_model_ecr::tables::TABLES, call);
        let Some(key) = r
            .get("encryptionConfiguration")
            .and_then(|e| e.opt("kmsKey"))
            .filter(|k| !k.is_empty() && !k.ends_with(OWN_KEY))
        else {
            return Ok(());
        };
        let with_kms = r
            .pointer("/encryptionConfiguration/encryptionType")
            .is_some_and(|t| matches!(t.as_str(), Some("KMS" | "KMS_DSSE")));
        let taken = self
            .repos
            .get(&repo_key(registry(&r), r.s("repositoryName")))
            .is_some();
        let Some(peers) = self.peers.clone() else {
            return Ok(());
        };
        if !with_kms || taken || peers.tables_of("kms").is_none() {
            return Ok(());
        }
        let asked = peers
            .call(
                "ecr",
                &call.caller,
                "kms",
                "DescribeKey",
                &json!({ "KeyId": key }),
            )
            .await;
        match asked {
            Ok(_) => Ok(()),
            Err(e) if e.status >= 500 => Ok(()),
            Err(e) => Err(ApiError::modeled(
                "KmsException",
                format!(
                    "The Amazon ECR action failed due to a KMS exception: {} (Service: AWSKMS; Status Code: {}; Error Code: {}; Request ID: {}; Proxy: null)",
                    e.message,
                    e.status,
                    e.code,
                    RequestId::new()
                ),
            )),
        }
    }
}
