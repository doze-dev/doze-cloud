//! What ECS keeps: clusters, task definitions (each revision as it was registered), the last revision of each family, and
//! tasks and services once they run. Records are postcard behind a version byte, keyed `<account>/<name>` so one region's
//! file holds every account's.

use serde::{Deserialize, Serialize};

/// A cluster. Keyed `<account>/<name>`.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub(crate) struct Cluster {
    pub(crate) account: String,
    pub(crate) name: String,
    /// `ACTIVE`, or `INACTIVE` once deleted (still described, as AWS keeps it a while).
    pub(crate) status: String,
    pub(crate) created_ms: i64,
    pub(crate) tags: Vec<(String, String)>,
    /// `containerInsights` and the like, as given.
    pub(crate) settings: Vec<(String, String)>,
    /// `configuration` (execute command, managed storage) as JSON text: stored and shown.
    pub(crate) configuration: Option<String>,
    pub(crate) capacity_providers: Vec<String>,
    /// `defaultCapacityProviderStrategy` as JSON text.
    pub(crate) strategy: Option<String>,
    /// `serviceConnectDefaults.namespace`, as given.
    pub(crate) namespace: Option<String>,
}

/// One revision of a task definition. Keyed `<account>/<family>:<revision, 10 digits>` so revisions sort in order.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub(crate) struct TaskDef {
    pub(crate) account: String,
    pub(crate) family: String,
    pub(crate) revision: u32,
    /// `ACTIVE`, `INACTIVE` (deregistered) or `DELETE_IN_PROGRESS` (deleted; AWS removes it later).
    pub(crate) status: String,
    pub(crate) registered_ms: i64,
    pub(crate) deregistered_ms: Option<i64>,
    pub(crate) registered_by: String,
    /// The definition as registered (`RegisterTaskDefinition`'s input less `family` and `tags`), as JSON text.
    pub(crate) body: String,
    pub(crate) tags: Vec<(String, String)>,
}

/// A family's last revision, so a revision number is never given twice. Keyed `<account>/<family>`.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub(crate) struct Family {
    pub(crate) last: u32,
}

pub(crate) fn cluster_key(account: &str, name: &str) -> String {
    format!("{account}/{name}")
}

pub(crate) fn def_key(account: &str, family: &str, revision: u32) -> String {
    format!("{account}/{family}:{revision:010}")
}

/// The prefix every revision of a family starts with.
pub(crate) fn family_prefix(account: &str, family: &str) -> String {
    format!("{account}/{family}:")
}

pub(crate) fn cluster_arn(region: &str, account: &str, name: &str) -> String {
    format!("arn:aws:ecs:{region}:{account}:cluster/{name}")
}

pub(crate) fn def_arn(region: &str, account: &str, family: &str, revision: u32) -> String {
    format!("arn:aws:ecs:{region}:{account}:task-definition/{family}:{revision}")
}

/// The resource an ARN names: (`cluster`, `orders`), (`task-definition`, `web:3`), (`service`, `orders/web`), (`task`,
/// `orders/0f1e...`). `None` for an ARN that is not ECS's.
pub(crate) fn arn_parts(arn: &str) -> Option<(String, String, String, String)> {
    let mut it = arn.splitn(6, ':');
    let (Some("arn"), Some(_), Some("ecs"), Some(region), Some(account), Some(rest)) = (
        it.next(),
        it.next(),
        it.next(),
        it.next(),
        it.next(),
        it.next(),
    ) else {
        return None;
    };
    let (kind, name) = rest.split_once('/')?;
    Some((
        region.to_owned(),
        account.to_owned(),
        kind.to_owned(),
        name.to_owned(),
    ))
}

/// A name for a cluster, family, service or container: 1 to 255 letters, digits, hyphens and underscores.
pub(crate) fn is_name(name: &str) -> bool {
    (1..=255).contains(&name.len())
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arns_are_read_back_and_names_checked() {
        assert_eq!(
            arn_parts("arn:aws:ecs:us-east-1:000000000000:task-definition/web:3"),
            Some((
                "us-east-1".into(),
                "000000000000".into(),
                "task-definition".into(),
                "web:3".into()
            ))
        );
        assert_eq!(arn_parts("arn:aws:sqs:us-east-1:0:q"), None);
        assert!(is_name("web_1-a"));
        assert!(!is_name("web.1"));
        assert!(!is_name(""));
        assert!(def_key("a", "web", 2) < def_key("a", "web", 10));
    }
}
