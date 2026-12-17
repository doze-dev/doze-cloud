//! Taking over the capacity providers and task sets an older doze-cloud kept for ECS while their operations were not built here
//! (the gateway held them). They are put in this service's own records once, under the names, ids and ARNs they were made with.

use aws_wire::ApiError;
use serde_json::{Map, Value};

use crate::Ecs;
use crate::capacity::{self, CapacityProvider};
use crate::core::{Core, Request};
use crate::tasksets::TaskSet;

/// The families of held resources this service takes over, as the gateway names them.
pub const FAMILIES: [&str; 2] = ["CapacityProvider", "TaskSet"];

/// One resource an older build held.
#[derive(Clone, Debug)]
pub struct Older {
    pub account: String,
    pub family: String,
    /// The input it was made with, by member name, and the ids made for it.
    pub fields: Map<String, Value>,
    pub tags: Vec<(String, String)>,
    pub created_ms: i64,
    pub updated_ms: i64,
}

impl Ecs {
    /// Takes over what was held for `region`, answering once it is on disk: for each of `older`, whether this service has it now.
    /// One that cannot be read is not taken. What is already here is left as it is, so asking twice changes nothing.
    ///
    /// # Errors
    /// The region's records could not be opened or written.
    pub async fn take_over(&self, region: &str, older: Vec<Older>) -> Result<Vec<bool>, ApiError> {
        let taken = self.ask(region, Request::TakeOver(older)).await?;
        serde_json::from_value(taken).map_err(|e| ApiError::internal(e.to_string()))
    }
}

impl Core {
    pub(crate) fn take_over(&mut self, older: &[Older]) -> Value {
        let taken: Vec<bool> = older
            .iter()
            .map(|o| {
                let taken = match o.family.as_str() {
                    "CapacityProvider" => self.take_provider(o),
                    "TaskSet" => self.take_task_set(o),
                    _ => None,
                };
                if taken.is_none() {
                    tracing::warn!(
                        account = o.account,
                        family = o.family,
                        "ecs: a resource an earlier doze-cloud stored cannot be read, and is left where it is"
                    );
                }
                taken.is_some()
            })
            .collect();
        Value::from(taken)
    }

    fn take_provider(&mut self, o: &Older) -> Option<()> {
        let name = text(o, "name").filter(|n| !n.contains('/'))?;
        let key = capacity::key(&o.account, name);
        if self.providers.get(&key).is_none() {
            let body = only(o, &["autoScalingGroupProvider", "managedInstancesProvider"]);
            let p = CapacityProvider {
                account: o.account.clone(),
                name: name.to_owned(),
                body,
                tags: o.tags.clone(),
            };
            self.providers.insert(key, p);
        }
        Some(())
    }

    fn take_task_set(&mut self, o: &Older) -> Option<()> {
        let id = text(o, "id")?;
        let service = last_part(text(o, "service")?);
        let cluster = last_part(text(o, "cluster").unwrap_or("default"));
        let named = text(o, "taskDefinition")?;
        let (family, revision) = match self.find_def(&o.account, named) {
            Some(d) => (d.family.clone(), d.revision),
            None => {
                let (family, revision) = last_part(named).split_once(':')?;
                (family.to_owned(), revision.parse().ok()?)
            }
        };
        let key = format!("{}/{cluster}/{service}/{id}", o.account);
        if self.task_sets.get(&key).is_none() {
            let t = TaskSet {
                id: id.to_owned(),
                arn: text(o, "taskSetArn").unwrap_or_default().to_owned(),
                family,
                revision,
                primary: false,
                created_ms: o.created_ms,
                updated_ms: o.updated_ms,
                body: only(o, crate::tasksets::KEPT),
                tags: o.tags.clone(),
            };
            self.task_sets.insert(key, t);
        }
        Some(())
    }
}

fn text<'a>(o: &'a Older, member: &str) -> Option<&'a str> {
    o.fields.get(member)?.as_str().filter(|s| !s.is_empty())
}

/// A resource's name from its name or its ARN.
fn last_part(named: &str) -> &str {
    named.rsplit_once('/').map_or(named, |(_, name)| name)
}

/// The members of what was held that the record keeps as given, as JSON text.
fn only(o: &Older, members: &[&str]) -> String {
    let kept: Map<String, Value> = members
        .iter()
        .filter_map(|m| Some(((*m).to_owned(), o.fields.get(*m)?.clone())))
        .collect();
    Value::Object(kept).to_string()
}
