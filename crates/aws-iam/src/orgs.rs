//! The account-administration operations whose subject does not exist locally, answered as AWS answers an account in that
//! position, and the account's properties.
//!
//! - **Organizations.** The local account belongs to no organization. The centralized-root-access operations answer the model's
//!   `OrganizationNotFoundException` ("no organization is associated with your account"). An Organizations access report is a job:
//!   `GenerateOrganizationsAccessReport` starts one, and `GetOrganizationsAccessReport` reports it `FAILED`, its `ErrorDetails`
//!   saying the account is not in an organization (memory: AWS's code and words for this were not recorded).
//! - **Role templates.** None exist locally: `AcquireRole` and `GetRoleTemplateVersion` answer `NoSuchEntity` for any template.
//! - **Account properties** (`Get/PutAccountProperties`) are kept as given, after the model's checks of the keys: each is
//!   `Namespace/PropertyName` with exactly one `/`, and one request's keys share a namespace. AWS also checks each value against the
//!   property's type; the properties and their types are not published, so a value is kept as text.

use std::collections::BTreeMap;

use aws_wire::ApiError;
use serde_json::{Value, json};

use crate::core::Core;
use crate::errors::invalid_input;
use crate::held::Pref;
use crate::req::{Req, secs};

const PROPERTIES: &str = "account-properties";
const REPORT: &str = "org-report/";

fn no_organization() -> ApiError {
    ApiError::modeled(
        "OrganizationNotFoundException",
        "The request was rejected because no organization is associated with your account.",
    )
}

impl Core {
    /// `ListOrganizationsFeatures` and the four that enable or disable centralized root access.
    pub(crate) fn organizations_feature() -> Result<Value, ApiError> {
        Err(no_organization())
    }

    /// `GenerateOrganizationsAccessReport`: a job, which fails.
    pub(crate) fn generate_org_report(&mut self) -> Result<Value, ApiError> {
        let id = aws_seal::uuid_v4().ok_or_else(|| ApiError::internal("no randomness"))?;
        let now = self.now_ms();
        self.held
            .prefs
            .insert(format!("{REPORT}{id}"), Pref::OrgReport(now));
        Ok(json!({"JobId": id}))
    }

    /// `GetOrganizationsAccessReport`.
    pub(crate) fn get_org_report(&self, r: &Req<'_>) -> Result<Value, ApiError> {
        let id = r.s("JobId");
        let Some(Pref::OrgReport(at)) = self.held.prefs.get(&format!("{REPORT}{id}")) else {
            return Err(ApiError::modeled(
                "NoSuchEntityException",
                format!("No report job with id {id} was found."),
            ));
        };
        Ok(json!({
            "JobStatus": "FAILED", "JobCreationDate": secs(*at), "JobCompletionDate": secs(*at),
            "ErrorDetails": {"Code": "AWSOrganizationsNotInUseException", "Message": "Your account is not a member of an organization."},
        }))
    }

    /// `AcquireRole` and `GetRoleTemplateVersion`: there are no role templates locally.
    pub(crate) fn no_role_template(r: &Req<'_>) -> Result<Value, ApiError> {
        Err(ApiError::modeled(
            "NoSuchEntityException",
            format!(
                "The role template with ARN {} cannot be found.",
                r.s("TemplateArn")
            ),
        ))
    }

    fn properties(&self) -> BTreeMap<String, String> {
        match self.held.prefs.get(PROPERTIES) {
            Some(Pref::Properties(p)) => p.clone(),
            _ => BTreeMap::new(),
        }
    }

    /// `GetAccountProperties`.
    pub(crate) fn get_account_properties(&self) -> Value {
        json!({"Properties": self.properties()})
    }

    /// `PutAccountProperties`: the keys checked, the values kept.
    pub(crate) fn put_account_properties(&mut self, r: &Req<'_>) -> Result<Value, ApiError> {
        let given: BTreeMap<String, String> =
            r.v.get("Properties")
                .and_then(Value::as_object)
                .map(|o| {
                    o.iter()
                        .map(|(k, v)| (k.clone(), v.as_str().unwrap_or_default().to_owned()))
                        .collect()
                })
                .unwrap_or_default();
        let mut namespace: Option<&str> = None;
        for key in given.keys() {
            let ns = match key.split_once('/') {
                Some((ns, name)) if !ns.is_empty() && !name.is_empty() && !name.contains('/') => ns,
                _ => {
                    return Err(invalid_input(format!(
                        "The property key {key} is invalid: it must be Namespace/PropertyName, with exactly one /."
                    )));
                }
            };
            if namespace.is_some_and(|n| n != ns) {
                return Err(invalid_input(
                    "All properties in a request must belong to the same namespace.",
                ));
            }
            namespace = Some(ns);
        }
        let mut kept = self.properties();
        kept.extend(given);
        self.held
            .prefs
            .insert(PROPERTIES.to_owned(), Pref::Properties(kept));
        Ok(Value::Null)
    }
}
