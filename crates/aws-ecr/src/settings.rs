//! What is set for a whole registry (one account in one region): its policy, scanning and replication configuration, signing
//! configuration, account settings and repository creation templates. Kept and answered, as ECR answers them before and after
//! they are set; nothing acts on them (no image is scanned, copied or signed, and no repository is made from a template).

use aws_model_ecr::Operation;
use aws_wire::ApiError;
use aws_wire::input::In;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crate::answer::{page, secs, with_token};
use crate::core::Core;
use crate::errors::{constraint, not_built};
use crate::policy;

/// One kept setting: the JSON the wire carries. Keyed `<account>/<what>`; a template `<account>/template/<prefix>`.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct Setting {
    json: String,
}

/// The account settings ECR has: name, what it is before it is set (`BASIC_SCAN_TYPE_VERSION` recorded 2026-12-17, the others
/// from ECR's documentation), and the values it takes.
const ACCOUNT_SETTINGS: [(&str, &str, [&str; 2]); 3] = [
    (
        "BASIC_SCAN_TYPE_VERSION",
        "AWS_NATIVE",
        ["AWS_NATIVE", "CLAIR"],
    ),
    ("REGISTRY_POLICY_SCOPE", "V2", ["V1", "V2"]),
    ("BLOB_MOUNTING", "DISABLED", ["DISABLED", "ENABLED"]),
];

/// The members of a template a create gives and an update replaces.
pub(crate) const TEMPLATE_MEMBERS: [&str; 9] = [
    "description",
    "encryptionConfiguration",
    "resourceTags",
    "imageTagMutability",
    "imageTagMutabilityExclusionFilters",
    "repositoryPolicy",
    "lifecyclePolicy",
    "appliedFor",
    "customRoleArn",
];

/// Whether `op` reads or writes a registry's settings.
pub(crate) fn serves(op: Operation) -> bool {
    use Operation as O;
    matches!(
        op,
        O::DescribeRegistry
            | O::PutReplicationConfiguration
            | O::GetRegistryPolicy
            | O::PutRegistryPolicy
            | O::DeleteRegistryPolicy
            | O::GetRegistryScanningConfiguration
            | O::PutRegistryScanningConfiguration
            | O::GetAccountSetting
            | O::PutAccountSetting
            | O::GetSigningConfiguration
            | O::PutSigningConfiguration
            | O::DeleteSigningConfiguration
            | O::DescribeRepositoryCreationTemplates
            | O::CreateRepositoryCreationTemplate
            | O::UpdateRepositoryCreationTemplate
            | O::DeleteRepositoryCreationTemplate
    )
}

fn key(r: &In<'_>, what: &str) -> String {
    format!("{}/{what}", r.account())
}

fn template_key(r: &In<'_>, prefix: &str) -> String {
    key(r, &format!("template/{prefix}"))
}

fn not_found(code: &'static str, what: &str, account: &str) -> ApiError {
    ApiError::modeled(
        code,
        format!("{what} does not exist in the registry with id '{account}'"),
    )
}

fn no_policy(r: &In<'_>) -> ApiError {
    not_found(
        "RegistryPolicyNotFoundException",
        "Registry policy",
        r.account(),
    )
}

fn no_signing(r: &In<'_>) -> ApiError {
    not_found(
        "SigningConfigurationNotFoundException",
        "The signing configuration",
        r.account(),
    )
}

/// (memory) ECR's refusal of a template that is not there.
fn no_template(prefix: &str, account: &str) -> ApiError {
    not_found(
        "TemplateNotFoundException",
        &format!("The repository creation template with prefix '{prefix}'"),
        account,
    )
}

impl Core {
    fn setting(&self, key: &str) -> Option<Value> {
        let kept = self.settings.get(key)?;
        serde_json::from_str(&kept.json).ok()
    }

    pub(crate) fn set(&mut self, key: String, value: &Value) {
        let json = value.to_string();
        self.settings.insert(key, Setting { json });
    }

    /// Answers an operation on the registry's settings.
    pub(crate) fn registry_settings(
        &mut self,
        op: Operation,
        r: &In<'_>,
    ) -> Result<Value, ApiError> {
        use Operation as O;
        match op {
            O::GetRegistryPolicy | O::PutRegistryPolicy | O::DeleteRegistryPolicy => {
                self.registry_policy(op, r)
            }
            O::GetSigningConfiguration
            | O::PutSigningConfiguration
            | O::DeleteSigningConfiguration => self.signing(op, r),
            O::GetAccountSetting | O::PutAccountSetting => self.account_setting(op, r),
            O::DescribeRegistry | O::PutReplicationConfiguration => Ok(self.replication(op, r)),
            O::GetRegistryScanningConfiguration | O::PutRegistryScanningConfiguration => {
                Ok(self.scanning(op, r))
            }
            O::DescribeRepositoryCreationTemplates => self.describe_templates(r),
            O::CreateRepositoryCreationTemplate
            | O::UpdateRepositoryCreationTemplate
            | O::DeleteRepositoryCreationTemplate => self.template(op, r),
            _ => Err(not_built()),
        }
    }

    fn registry_policy(&mut self, op: Operation, r: &In<'_>) -> Result<Value, ApiError> {
        let at = key(r, "policy");
        let text = match op {
            Operation::PutRegistryPolicy => {
                let text = policy::kept(r.s("policyText"))
                    .ok_or_else(|| constraint("PolicyText", "Invalid registry policy provided"))?;
                self.set(at, &json!(text));
                json!(text)
            }
            Operation::GetRegistryPolicy => self.setting(&at).ok_or_else(|| no_policy(r))?,
            _ => {
                let text = self.setting(&at).ok_or_else(|| no_policy(r))?;
                self.settings.remove(&at);
                text
            }
        };
        Ok(json!({"registryId": r.account(), "policyText": text}))
    }

    fn signing(&mut self, op: Operation, r: &In<'_>) -> Result<Value, ApiError> {
        let at = key(r, "signing");
        let config = match op {
            Operation::PutSigningConfiguration => {
                let config = r.json("signingConfiguration").unwrap_or(Value::Null);
                self.set(at, &config);
                return Ok(json!({ "signingConfiguration": config }));
            }
            Operation::GetSigningConfiguration => self.setting(&at).ok_or_else(|| no_signing(r))?,
            _ => {
                let config = self.setting(&at).ok_or_else(|| no_signing(r))?;
                self.settings.remove(&at);
                config
            }
        };
        Ok(json!({"registryId": r.account(), "signingConfiguration": config}))
    }

    fn account_setting(&mut self, op: Operation, r: &In<'_>) -> Result<Value, ApiError> {
        let name = r.s("name");
        let (_, before, values) = ACCOUNT_SETTINGS
            .iter()
            .find(|(known, _, _)| *known == name)
            .ok_or_else(|| constraint("name", "Invalid account setting name provided"))?;
        let at = key(r, &format!("setting/{name}"));
        if op == Operation::PutAccountSetting {
            let value = r.s("value");
            if !values.contains(&value) {
                return Err(constraint(
                    "value",
                    "Invalid account setting value provided",
                ));
            }
            self.set(at.clone(), &json!(value));
        }
        let value = self.setting(&at).unwrap_or_else(|| json!(before));
        Ok(json!({"name": name, "value": value}))
    }

    fn replication(&mut self, op: Operation, r: &In<'_>) -> Value {
        let at = key(r, "replication");
        if op == Operation::PutReplicationConfiguration {
            let config = r.json("replicationConfiguration").unwrap_or(Value::Null);
            self.set(at, &config);
            return json!({ "replicationConfiguration": config });
        }
        let config = self.setting(&at).unwrap_or_else(|| json!({"rules": []}));
        json!({"registryId": r.account(), "replicationConfiguration": config})
    }

    fn scanning(&mut self, op: Operation, r: &In<'_>) -> Value {
        let at = key(r, "scanning");
        if op == Operation::PutRegistryScanningConfiguration {
            let config = json!({
                "scanType": r.opt("scanType").unwrap_or("BASIC"),
                "rules": r.json("rules").unwrap_or_else(|| json!([])),
            });
            self.set(at, &config);
            return json!({ "registryScanningConfiguration": config });
        }
        let config = self
            .setting(&at)
            .unwrap_or_else(|| json!({"scanType": "BASIC", "rules": []}));
        json!({"registryId": r.account(), "scanningConfiguration": config})
    }

    fn describe_templates(&self, r: &In<'_>) -> Result<Value, ApiError> {
        let prefixes = r.strings("prefixes");
        let under = template_key(r, "");
        let rows = self.settings.with_prefix(&under).filter_map(|(k, kept)| {
            let template: Value = serde_json::from_str(&kept.json).ok()?;
            let prefix = template.get("prefix")?.as_str()?.to_owned();
            let asked = prefixes.is_empty() || prefixes.contains(&prefix);
            asked.then(|| (k.to_owned(), template))
        });
        let (templates, token) = page(rows, r, 100)?;
        let answer = json!({"registryId": r.account(), "repositoryCreationTemplates": templates});
        Ok(with_token(answer, token))
    }

    fn template(&mut self, op: Operation, r: &In<'_>) -> Result<Value, ApiError> {
        let prefix = r.s("prefix");
        let at = template_key(r, prefix);
        let kept = self.setting(&at);
        let mut template = match (op, kept) {
            (Operation::CreateRepositoryCreationTemplate, Some(_)) => {
                // (memory)
                return Err(ApiError::modeled(
                    "TemplateAlreadyExistsException",
                    format!(
                        "The repository creation template with prefix '{prefix}' already exists in the registry with id '{}'",
                        r.account()
                    ),
                ));
            }
            (Operation::CreateRepositoryCreationTemplate, None) => {
                new_template(prefix, self.now_ms())
            }
            (_, None) => return Err(no_template(prefix, r.account())),
            (_, Some(Value::Object(t))) => t,
            (_, Some(_)) => return Err(ApiError::internal("a kept template is not an object")),
        };
        if op == Operation::DeleteRepositoryCreationTemplate {
            self.settings.remove(&at);
        } else {
            for member in TEMPLATE_MEMBERS {
                if let Some(given) = r.json(member) {
                    template.insert(member.to_owned(), given);
                }
            }
            template.insert("updatedAt".to_owned(), secs(self.now_ms()));
            self.set(at, &Value::Object(template.clone()));
        }
        Ok(json!({"registryId": r.account(), "repositoryCreationTemplate": template}))
    }
}

/// A template as ECR makes it, before what the call gave is put over it.
pub(crate) fn new_template(prefix: &str, created_ms: i64) -> Map<String, Value> {
    let mut template = Map::new();
    template.insert("prefix".to_owned(), json!(prefix));
    template.insert("imageTagMutability".to_owned(), json!("MUTABLE"));
    template.insert(
        "encryptionConfiguration".to_owned(),
        json!({"encryptionType": "AES256"}),
    );
    template.insert("createdAt".to_owned(), secs(created_ms));
    template
}
