//! Capacity providers: `FARGATE` and `FARGATE_SPOT`, which every account has, and the ones a developer makes, kept as given. Every
//! task runs on the local container engine whichever it names, so none of them starts or scales anything.

use aws_wire::ApiError;
use aws_wire::input::In;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crate::answer::{page, with_token};
use crate::cluster_status::ClusterStatus;
use crate::core::Core;
use crate::errors::{client, invalid};
use crate::tags::{given, tags_json};

/// The capacity providers AWS has made for every account.
const BUILT_IN: [&str; 2] = ["FARGATE", "FARGATE_SPOT"];

/// A capacity provider a developer made. Keyed `<account>/<name>`.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub(crate) struct CapacityProvider {
    pub(crate) account: String,
    pub(crate) name: String,
    /// `CreateCapacityProvider`'s input less `name` and `tags`, as JSON text.
    pub(crate) body: String,
    pub(crate) tags: Vec<(String, String)>,
}

pub(crate) fn key(account: &str, name: &str) -> String {
    format!("{account}/{name}")
}

fn arn(region: &str, account: &str, name: &str) -> String {
    format!("arn:aws:ecs:{region}:{account}:capacity-provider/{name}")
}

/// A provider's name from a name or its ARN.
fn name_of(text: &str) -> &str {
    text.split_once(":capacity-provider/")
        .map_or(text, |(_, name)| name)
}

fn missing() -> &'static str {
    "The specified capacity provider does not exist. Specify a valid name or ARN and try again."
}

fn view(region: &str, p: &CapacityProvider, tags: bool) -> Value {
    let mut out: Map<String, Value> = serde_json::from_str(&p.body).unwrap_or_default();
    let kind = if out.contains_key("managedInstancesProvider") {
        "MANAGED_INSTANCES"
    } else {
        "EC2_AUTOSCALING"
    };
    out.insert(
        "capacityProviderArn".into(),
        json!(arn(region, &p.account, &p.name)),
    );
    out.insert("name".into(), json!(p.name));
    out.insert("status".into(), json!("ACTIVE"));
    out.insert("type".into(), json!(kind));
    let tags = if tags { tags_json(&p.tags) } else { json!([]) };
    out.insert("tags".into(), tags);
    Value::Object(out)
}

fn built_in_view(r: &In<'_>, name: &str) -> Value {
    json!({
        "capacityProviderArn": arn(r.region(), r.account(), name),
        "name": name,
        "status": "ACTIVE",
        "type": name,
        "tags": [],
    })
}

impl Core {
    fn provider_exists(&self, account: &str, named: &str) -> bool {
        let name = name_of(named);
        BUILT_IN.contains(&name) || self.providers.get(&key(account, name)).is_some()
    }

    /// Refuses a cluster's capacity providers when one is not there, or its default strategy names one that is not among them.
    ///
    /// # Errors
    /// `InvalidParameterException` in AWS's words.
    pub(crate) fn check_providers(&self, r: &In<'_>, providers: &[String]) -> Result<(), ApiError> {
        if !providers
            .iter()
            .all(|p| self.provider_exists(r.account(), p))
        {
            return Err(invalid(
                "The specified capacity provider was not found. Specify a valid capacity provider and try again.",
            ));
        }
        let associated = |named: &str| providers.iter().any(|p| name_of(p) == name_of(named));
        if !r
            .list("defaultCapacityProviderStrategy")
            .iter()
            .all(|item| associated(item.s("capacityProvider")))
        {
            return Err(invalid(
                "The specified capacity provider strategy cannot contain a capacity provider that is not associated with the cluster. Associate the capacity provider with the cluster or specify a valid capacity provider and try again.",
            ));
        }
        Ok(())
    }

    pub(crate) fn create_provider(&mut self, r: &In<'_>) -> Result<Value, ApiError> {
        let name = r.s("name").to_owned();
        let lower = name.to_ascii_lowercase();
        if ["aws", "ecs", "fargate"]
            .iter()
            .any(|p| lower.starts_with(p))
        {
            // (unrecorded)
            return Err(invalid(
                "The specified capacity provider name is reserved: a name cannot begin with aws, ecs or fargate.",
            ));
        }
        let tags = given(r)?;
        let k = key(r.account(), &name);
        if self.providers.get(&k).is_some() {
            // (unrecorded)
            return Err(client("The specified capacity provider already exists."));
        }
        let Value::Object(mut body) = r.to_json() else {
            return Err(client("The capacity provider is not an object."));
        };
        body.remove("name");
        body.remove("tags");
        let p = CapacityProvider {
            account: r.account().to_owned(),
            name,
            body: Value::Object(body).to_string(),
            tags,
        };
        let out = view(r.region(), &p, true);
        self.providers.insert(k, p);
        Ok(json!({"capacityProvider": out}))
    }

    pub(crate) fn describe_providers(&self, r: &In<'_>) -> Result<Value, ApiError> {
        let tags = crate::answer::includes(r, "TAGS");
        let named = r.strings("capacityProviders");
        if named.is_empty() {
            let mut all: Vec<(String, Value)> = BUILT_IN
                .iter()
                .map(|n| ((*n).to_owned(), built_in_view(r, n)))
                .collect();
            all.extend(
                self.providers
                    .with_prefix(&format!("{}/", r.account()))
                    .map(|(_, p)| (p.name.clone(), view(r.region(), p, tags))),
            );
            all.sort_by(|a, b| a.0.cmp(&b.0));
            let (found, token) = page(all.into_iter(), r, (10, 10))?;
            return Ok(with_token(
                json!({"capacityProviders": found, "failures": []}),
                token,
            ));
        }
        let (mut found, mut failures) = (Vec::new(), Vec::new());
        for asked in named {
            let name = name_of(&asked);
            if BUILT_IN.contains(&name) {
                found.push(built_in_view(r, name));
            } else if let Some(p) = self.providers.get(&key(r.account(), name)) {
                found.push(view(r.region(), p, tags));
            } else {
                failures.push(json!({"arn": asked, "reason": missing()}));
            }
        }
        Ok(json!({"capacityProviders": found, "failures": failures}))
    }

    pub(crate) fn update_provider(&mut self, r: &In<'_>) -> Result<Value, ApiError> {
        let k = key(r.account(), name_of(r.s("name")));
        let p = self
            .providers
            .get_mut(&k)
            .ok_or_else(|| client(missing()))?;
        let mut body: Map<String, Value> = serde_json::from_str(&p.body).unwrap_or_default();
        let Value::Object(changes) = r.to_json() else {
            return Err(client("The capacity provider is not an object."));
        };
        for member in ["autoScalingGroupProvider", "managedInstancesProvider"] {
            let Some(Value::Object(new)) = changes.get(member) else {
                continue;
            };
            let slot = body.entry(member).or_insert_with(|| json!({}));
            if let Some(kept) = slot.as_object_mut() {
                kept.extend(new.clone());
            }
        }
        p.body = Value::Object(body).to_string();
        Ok(json!({"capacityProvider": view(r.region(), p, true)}))
    }

    pub(crate) fn delete_provider(&mut self, r: &In<'_>) -> Result<Value, ApiError> {
        let name = name_of(r.s("capacityProvider")).to_owned();
        let k = key(r.account(), &name);
        if self.providers.get(&k).is_none() {
            return Err(client("Failed to get info for provided CapacityProvider"));
        }
        let used = self
            .clusters
            .with_prefix(&format!("{}/", r.account()))
            .filter(|(_, c)| c.status == ClusterStatus::Active)
            .any(|(_, c)| c.capacity_providers.iter().any(|p| name_of(p) == name));
        if used {
            // (unrecorded)
            return Err(client(
                "The capacity provider is in use and cannot be removed. Remove it from every cluster first.",
            ));
        }
        let p = self
            .providers
            .remove(&k)
            .ok_or_else(|| client("Failed to get info for provided CapacityProvider"))?;
        Ok(json!({"capacityProvider": view(r.region(), &p, true)}))
    }
}
