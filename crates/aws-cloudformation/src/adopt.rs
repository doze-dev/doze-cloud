//! `ImportExistingResources`: a resource of the template whose custom name already exists is adopted by the stack rather than made.
//! As AWS's guide to automatic import says, the name must be static in the template, the resource must have a `DeletionPolicy` of
//! `Retain` or `RetainExceptOnCreate`, and it must not belong to another stack. An adopted resource is not changed: the stack takes
//! its identity and attributes as the service reports them, and the change set shows it as `Import`.
//!
//! The types that can be adopted are the named types drift detection reads back. A candidate of another named type is refused by
//! name (501), never created over the top of what exists.

use serde_json::{Map, Value, json};

use aws_wire::ApiError;

use crate::drift::Probe;
use crate::j::J;
use crate::res::{Made, gone, name_property};
use crate::status::Status;

/// The types a change set can adopt.
const ADOPTABLE: &[&str] = &[
    "AWS::SQS::Queue",
    "AWS::SNS::Topic",
    "AWS::SSM::Parameter",
    "AWS::Logs::LogGroup",
    "AWS::S3::Bucket",
    "AWS::DynamoDB::Table",
    "AWS::IAM::Role",
    "AWS::Lambda::Function",
    "AWS::SecretsManager::Secret",
    "AWS::Events::Rule",
    "AWS::Events::EventBus",
    "AWS::KMS::Alias",
    "AWS::StepFunctions::StateMachine",
];

/// The static custom name of a declared resource that may be imported: a named type, a literal name and a retaining deletion
/// policy. `None` for a resource that is simply created. A rule on a bus of its own is found by both names, so its bus must be
/// a literal too.
pub(crate) fn candidate(declared: &Value) -> Option<(String, String)> {
    let ty = declared.get("Type")?.as_str()?;
    let policy = declared.get("DeletionPolicy").and_then(Value::as_str);
    if !matches!(policy, Some("Retain" | "RetainExceptOnCreate")) {
        return None;
    }
    let name = declared
        .get("Properties")?
        .get(name_property(ty)?)?
        .as_str()?;
    let bus = declared.pointer("/Properties/EventBusName");
    if ty == "AWS::Events::Rule" && bus.is_some_and(|b| !b.is_string()) {
        return None;
    }
    Some((ty.to_owned(), name.to_owned()))
}

/// The refusal of a candidate whose type cannot be adopted here.
pub(crate) fn refuse(ty: &str, logical: &str) -> Result<(), ApiError> {
    if ADOPTABLE.contains(&ty) {
        return Ok(());
    }
    Err(ApiError::new(
        501,
        "NotImplemented",
        format!(
            "ImportExistingResources cannot adopt {logical} ({ty}) in doze-cloud: only {} are adopted.",
            ADOPTABLE.join(", ")
        ),
    ))
}

/// The resource of `ty` named `name` as the stack takes it over, or `None` when there is none. `props` are the properties it is
/// declared with: a rule is looked for on the bus they name.
///
/// # Errors
/// The service's error, other than not found.
pub(crate) async fn existing(
    p: &Probe,
    ty: &str,
    name: &str,
    props: &Value,
) -> Result<Option<Made>, String> {
    let (region, account) = (&p.caller.region, &p.caller.account_id);
    let got = match ty {
        "AWS::Events::Rule" => return rule(p, name, props).await,
        "AWS::Events::EventBus" => {
            p.call("events", "DescribeEventBus", json!({"Name": name}))
                .await
        }
        // An alias is there when a key answers to it.
        "AWS::KMS::Alias" => p.call("kms", "DescribeKey", json!({"KeyId": name})).await,
        "AWS::StepFunctions::StateMachine" => {
            let arn = format!("arn:aws:states:{region}:{account}:stateMachine:{name}");
            p.call(
                "states",
                "DescribeStateMachine",
                json!({"stateMachineArn": arn}),
            )
            .await
        }
        "AWS::SQS::Queue" => {
            p.call("sqs", "GetQueueUrl", json!({"QueueName": name}))
                .await
        }
        "AWS::SNS::Topic" => {
            let arn = format!("arn:aws:sns:{region}:{account}:{name}");
            p.call("sns", "GetTopicAttributes", json!({"TopicArn": arn}))
                .await
                .map(|_| json!({"TopicArn": arn}))
        }
        "AWS::SSM::Parameter" => p.call("ssm", "GetParameter", json!({"Name": name})).await,
        "AWS::Logs::LogGroup" => return log_group(p, name).await,
        "AWS::S3::Bucket" => p.rest("s3", "HeadBucket", json!({"Bucket": name})).await,
        "AWS::DynamoDB::Table" => {
            p.call("dynamodb", "DescribeTable", json!({"TableName": name}))
                .await
        }
        "AWS::IAM::Role" => p.call("iam", "GetRole", json!({"RoleName": name})).await,
        "AWS::Lambda::Function" => {
            p.call("lambda", "GetFunction", json!({"FunctionName": name}))
                .await
        }
        "AWS::SecretsManager::Secret" => {
            p.call(
                "secretsmanager",
                "DescribeSecret",
                json!({"SecretId": name}),
            )
            .await
        }
        _ => return Ok(None),
    };
    match got {
        Ok(v) => Ok(Some(made(ty, name, &v, region, account))),
        Err(e) if gone(&e) || e.code.contains("NonExistent") => Ok(None),
        Err(e) => Err(format!("{}: {}", e.code, e.message)),
    }
}

/// The identity and attributes the stack keeps, as the type's handler gives them when it makes one.
fn made(ty: &str, name: &str, v: &Value, region: &str, account: &str) -> Made {
    let text = |p: &str| v.pointer(p).cloned().unwrap_or(Value::Null);
    match ty {
        "AWS::SQS::Queue" => {
            let url = v.at("QueueUrl").as_str().unwrap_or_default().to_owned();
            Made::new(&url)
                .with("Arn", format!("arn:aws:sqs:{region}:{account}:{name}"))
                .with("QueueName", name)
                .with("QueueUrl", url)
        }
        "AWS::SNS::Topic" => {
            let arn = v.at("TopicArn").as_str().unwrap_or_default().to_owned();
            Made::new(&arn)
                .with("TopicArn", arn)
                .with("TopicName", name)
        }
        "AWS::SSM::Parameter" => Made::new(name)
            .with("Type", text("/Parameter/Type"))
            .with("Value", text("/Parameter/Value")),
        "AWS::S3::Bucket" => Made::new(name)
            .with("Arn", format!("arn:aws:s3:::{name}"))
            .with("DomainName", format!("{name}.s3.amazonaws.com"))
            .with(
                "RegionalDomainName",
                format!("{name}.s3.{region}.amazonaws.com"),
            )
            .with(
                "DualStackDomainName",
                format!("{name}.s3.dualstack.{region}.amazonaws.com"),
            )
            .with(
                "WebsiteURL",
                format!("http://{name}.s3-website-{region}.amazonaws.com"),
            ),
        "AWS::DynamoDB::Table" => {
            let mut m = Made::new(name)
                .with("Arn", text("/Table/TableArn"))
                .with("TableId", text("/Table/TableId"));
            if let Some(s) = v
                .pointer("/Table/LatestStreamArn")
                .filter(|s| s.is_string())
            {
                m = m.with("StreamArn", s.clone());
            }
            m
        }
        "AWS::IAM::Role" => Made::new(name)
            .with("Arn", text("/Role/Arn"))
            .with("RoleId", text("/Role/RoleId")),
        "AWS::Lambda::Function" => Made::new(name).with("Arn", text("/Configuration/FunctionArn")),
        "AWS::SecretsManager::Secret" => {
            let arn = v.at("ARN").as_str().unwrap_or_default().to_owned();
            Made::new(&arn).with("Id", arn)
        }
        "AWS::Events::EventBus" => Made::new(name).with("Arn", text("/Arn")).with("Name", name),
        "AWS::StepFunctions::StateMachine" => {
            let arn = v
                .at("stateMachineArn")
                .as_str()
                .unwrap_or_default()
                .to_owned();
            Made::new(&arn)
                .with("Arn", arn)
                .with("Name", name)
                .with("StateMachineRevisionId", text("/revisionId"))
        }
        _ => Made::new(name),
    }
}

/// A rule, on the bus its properties name: its identity carries the bus when that is not the default one, as a made rule's does.
async fn rule(p: &Probe, name: &str, props: &Value) -> Result<Option<Made>, String> {
    let bus = props
        .at("EventBusName")
        .as_str()
        .filter(|b| *b != "default");
    let mut ask = json!({"Name": name});
    if let (Some(bus), Some(o)) = (bus, ask.as_object_mut()) {
        o.insert("EventBusName".into(), bus.into());
    }
    match p.call("events", "DescribeRule", ask).await {
        Ok(v) => {
            let id = bus.map_or_else(|| name.to_owned(), |b| format!("{b}|{name}"));
            Ok(Some(Made::new(id).with("Arn", v.at("Arn").clone())))
        }
        Err(e) if gone(&e) => Ok(None),
        Err(e) => Err(format!("{}: {}", e.code, e.message)),
    }
}

async fn log_group(p: &Probe, name: &str) -> Result<Option<Made>, String> {
    let got = p
        .call(
            "logs",
            "DescribeLogGroups",
            json!({"logGroupNamePrefix": name}),
        )
        .await
        .map_err(|e| format!("{}: {}", e.code, e.message))?;
    let found = got.at("logGroups").as_array().is_some_and(|a| {
        a.iter()
            .any(|g| g.at("logGroupName").as_str() == Some(name))
    });
    let arn = format!(
        "arn:aws:logs:{}:{}:log-group:{name}:*",
        p.caller.region, p.caller.account_id
    );
    Ok(found.then(|| Made::new(name).with("Arn", arn)))
}

/// Marks the `Add` records of `adopted` resources as `Import`, with the physical id each will have.
pub(crate) fn mark(changes: &mut [Value], adopted: &Map<String, Value>) {
    for c in changes {
        let Some(rc) = c.get_mut("ResourceChange").and_then(Value::as_object_mut) else {
            continue;
        };
        let id = rc
            .get("LogicalResourceId")
            .and_then(Value::as_str)
            .unwrap_or_default();
        if let Some(physical) = adopted.get(id).cloned() {
            rc.insert("Action".into(), "Import".into());
            rc.insert("PhysicalResourceId".into(), physical);
        }
    }
}

impl crate::core::Core {
    /// The resources of a change set's `Add` records that `ImportExistingResources` adopts: logical id to physical id. A candidate
    /// that does not exist, or belongs to another stack, is made as usual (and fails as AWS's create would, if it exists).
    ///
    /// # Errors
    /// A candidate of a type that cannot be adopted here (501), or a service that could not be asked.
    pub(crate) async fn adoptable(
        &self,
        r: &crate::req::Req<'_>,
        processed: &Value,
        changes: &[Value],
    ) -> Result<Map<String, Value>, ApiError> {
        let mut out = Map::new();
        for c in changes {
            let rc = c.at("ResourceChange");
            let id = rc.at("LogicalResourceId").as_str().unwrap_or_default();
            if rc.at("Action").as_str() != Some("Add") {
                continue;
            }
            let Some((ty, name)) = processed
                .pointer(&format!("/Resources/{id}"))
                .and_then(candidate)
            else {
                continue;
            };
            refuse(&ty, id)?;
            let Some(probe) = self.probe(r) else {
                continue;
            };
            let declared = processed
                .pointer(&format!("/Resources/{id}/Properties"))
                .unwrap_or(&Value::Null);
            let made = existing(&probe, &ty, &name, declared)
                .await
                .map_err(ApiError::internal)?;
            let Some(made) = made else { continue };
            let owned = self.stacks.iter().any(|(_, s)| {
                s.status != Status::DeleteComplete
                    && s.resources.values().any(|x| {
                        x.ty == ty && x.physical.as_deref() == Some(made.physical.as_str())
                    })
            });
            if !owned {
                out.insert(id.to_owned(), Value::String(made.physical));
            }
        }
        Ok(out)
    }
}
