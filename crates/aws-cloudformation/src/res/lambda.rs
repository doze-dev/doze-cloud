//! `AWS::Lambda::Function`: made with Lambda's own `CreateFunction` (code from S3, or inline `ZipFile` source packaged as `index.js` or
//! `index.py` with the `cfn-response` module beside it, as CloudFormation packages it), updated in place with
//! `UpdateFunctionConfiguration` and `UpdateFunctionCode`. The Lambda types beside a function (`create_non_function`):
//! `Permission`, `Version`, `Alias`, `EventSourceMapping`, `Url`, `LayerVersion`, `LayerVersionPermission` and `EventInvokeConfig`.

use serde_json::{Map, Value, json};

use super::{Done, Made, Rc, gone, merged_tags, text};
use crate::j::J;
use crate::model::Res;

pub(super) const SVC: &str = "lambda";

/// The cfn-response modules CloudFormation adds to inline code.
const CFN_RESPONSE_PY: &str = include_str!("cfnresponse.py");
const CFN_RESPONSE_JS: &str = include_str!("cfn-response.js");

/// Configuration members passed through to `CreateFunction` and `UpdateFunctionConfiguration` as written.
const CONFIG: &[&str] = &[
    "Runtime",
    "Role",
    "Handler",
    "Description",
    "Timeout",
    "MemorySize",
    "VpcConfig",
    "DeadLetterConfig",
    "Environment",
    "KMSKeyArn",
    "TracingConfig",
    "Layers",
    "FileSystemConfigs",
    "ImageConfig",
    "Architectures",
    "EphemeralStorage",
    "SnapStart",
    "LoggingConfig",
];

fn config(p: &Value) -> Map<String, Value> {
    CONFIG
        .iter()
        .filter_map(|k| {
            p.get(*k)
                .filter(|v| !v.is_null())
                .map(|v| ((*k).to_owned(), v.clone()))
        })
        .collect()
}

/// The `Code` member: S3 and image code as given, inline source as a one-file package.
fn code(p: &Value) -> Value {
    let c = p.at("Code");
    let Some(source) = c.get("ZipFile").and_then(Value::as_str) else {
        let mut out = c.clone();
        if let Some(o) = out.as_object_mut() {
            o.retain(|k, _| {
                matches!(
                    k.as_str(),
                    "S3Bucket" | "S3Key" | "S3ObjectVersion" | "ImageUri"
                )
            });
        }
        return out;
    };
    let runtime = text(p, "Runtime").unwrap_or_default();
    let zip = if runtime.starts_with("python") {
        crate::zip::stored(&[
            ("index.py", source.as_bytes(), 0o644),
            ("cfnresponse.py", CFN_RESPONSE_PY.as_bytes(), 0o644),
        ])
    } else {
        crate::zip::stored(&[
            ("index.js", source.as_bytes(), 0o644),
            (
                "node_modules/cfn-response/index.js",
                CFN_RESPONSE_JS.as_bytes(),
                0o644,
            ),
        ])
    };
    json!({"ZipFile": aws_core::base64::encode(&zip)})
}

fn arn(rc: &Rc, name: &str) -> String {
    format!(
        "arn:aws:lambda:{}:{}:function:{name}",
        rc.caller.region, rc.caller.account_id
    )
}

pub(super) async fn create(rc: &Rc, p: &Value) -> Done {
    if rc.ty != "AWS::Lambda::Function" {
        return create_non_function(rc, p).await;
    }
    let name = text(p, "FunctionName").map_or_else(|| super::generated_name(rc, 64, false), Ok)?;
    if rc
        .call(SVC, "GetFunction", json!({"FunctionName": name}))
        .await
        .is_ok()
    {
        return Err(rc.taken(&name));
    }
    let mut body = Value::Object(config(p));
    body.put("FunctionName", name.clone().into());
    body.put("Code", code(p));
    if let Some(t) = text(p, "PackageType") {
        body.put("PackageType", t.into());
    }
    let tags: Map<String, Value> = merged_tags(rc, p)
        .into_iter()
        .map(|(k, v)| (k, Value::String(v)))
        .collect();
    if !tags.is_empty() {
        body.put("Tags", Value::Object(tags));
    }
    let made = rc
        .call(SVC, "CreateFunction", body)
        .await
        .map_err(|e| rc.fail(SVC, &e))?;
    rc.holds(&name);
    settings(rc, &name, &Value::Null, p).await?;
    Ok(described(&made, &name))
}

fn described(made: &Value, name: &str) -> Made {
    let mut m = Made::new(name).with("Arn", made.at("FunctionArn").clone());
    if let Some(s) = made.get("SnapStart") {
        m = m.with("SnapStartResponse", s.clone());
        if let Some(v) = s.get("ApplyOn") {
            m = m.with("SnapStartResponse.ApplyOn", v.clone());
        }
        if let Some(v) = s.get("OptimizationStatus") {
            m = m.with("SnapStartResponse.OptimizationStatus", v.clone());
        }
    }
    m
}

/// Reserved concurrency and recursion settings, which have operations of their own.
async fn settings(rc: &Rc, name: &str, before: &Value, p: &Value) -> Result<(), String> {
    let (then, now) = (
        text(before, "ReservedConcurrentExecutions"),
        text(p, "ReservedConcurrentExecutions"),
    );
    if then != now {
        let r = match now {
            Some(n) => {
                let body = json!({"FunctionName": name, "ReservedConcurrentExecutions": n});
                rc.call(SVC, "PutFunctionConcurrency", body).await
            }
            None => {
                rc.call(
                    SVC,
                    "DeleteFunctionConcurrency",
                    json!({"FunctionName": name}),
                )
                .await
            }
        };
        r.map_err(|e| rc.fail(SVC, &e))?;
    }
    if let Some(loop_setting) =
        text(p, "RecursiveLoop").filter(|r| Some(r) != text(before, "RecursiveLoop").as_ref())
    {
        let body = json!({"FunctionName": name, "RecursiveLoop": loop_setting});
        rc.call(SVC, "PutFunctionRecursionConfig", body)
            .await
            .map_err(|e| rc.fail(SVC, &e))?;
    }
    if let Some(m) = p
        .get("RuntimeManagementConfig")
        .filter(|m| Some(*m) != before.get("RuntimeManagementConfig"))
    {
        let mut body = m.clone();
        body.put("FunctionName", name.into());
        rc.call(SVC, "PutRuntimeManagementConfig", body)
            .await
            .map_err(|e| rc.fail(SVC, &e))?;
    }
    Ok(())
}

pub(super) async fn update(rc: &Rc, old: &Res, p: &Value) -> Done {
    if rc.ty != "AWS::Lambda::Function" {
        return update_non_function(rc, old, p).await;
    }
    let name = old.physical.clone().unwrap_or_default();
    let before = old.props_value();
    if config(&before) != config(p) {
        let mut body = Value::Object(config(p));
        body.put("FunctionName", name.clone().into());
        rc.call(SVC, "UpdateFunctionConfiguration", body)
            .await
            .map_err(|e| rc.fail(SVC, &e))?;
    }
    if before.get("Code") != p.get("Code") {
        let mut body = code(p);
        body.put("FunctionName", name.clone().into());
        rc.call(SVC, "UpdateFunctionCode", body)
            .await
            .map_err(|e| rc.fail(SVC, &e))?;
    }
    settings(rc, &name, &before, p).await?;
    let (then, now) = (merged_tags(rc, &before), merged_tags(rc, p));
    if then != now {
        let resource = arn(rc, &name);
        let removed: Vec<&String> = then
            .iter()
            .map(|(k, _)| k)
            .filter(|k| !now.iter().any(|(n, _)| n == *k))
            .collect();
        if !removed.is_empty() {
            rc.call(
                SVC,
                "UntagResource",
                json!({"Resource": resource, "TagKeys": removed}),
            )
            .await
            .map_err(|e| rc.fail(SVC, &e))?;
        }
        let tags: Map<String, Value> = now
            .into_iter()
            .map(|(k, v)| (k, Value::String(v)))
            .collect();
        if !tags.is_empty() {
            rc.call(
                SVC,
                "TagResource",
                json!({"Resource": resource, "Tags": tags}),
            )
            .await
            .map_err(|e| rc.fail(SVC, &e))?;
        }
    }
    let got = rc
        .call(
            SVC,
            "GetFunctionConfiguration",
            json!({"FunctionName": name}),
        )
        .await
        .map_err(|e| rc.fail(SVC, &e))?;
    Ok(described(&got, &name))
}

pub(super) async fn delete(rc: &Rc, res: &Res) -> Result<(), String> {
    if rc.ty != "AWS::Lambda::Function" {
        return delete_non_function(rc, res).await;
    }
    let name = res.physical.clone().unwrap_or_default();
    match rc
        .call(SVC, "DeleteFunction", json!({"FunctionName": name}))
        .await
    {
        Ok(_) => Ok(()),
        Err(e) if gone(&e) => Ok(()),
        Err(e) => Err(rc.fail(SVC, &e)),
    }
}

/// The members a template's properties give an operation as they are, plus the ones named.
fn pick(p: &Value, keys: &[&str]) -> Value {
    let mut out = json!({});
    for k in keys {
        if let Some(v) = p.get(*k).filter(|v| !v.is_null()) {
            out.put(k, v.clone());
        }
    }
    out
}

async fn call(rc: &Rc, op: &str, body: Value) -> Result<Value, String> {
    rc.call(SVC, op, body).await.map_err(|e| rc.fail(SVC, &e))
}

async fn call_or_gone(rc: &Rc, op: &str, body: Value) -> Result<(), String> {
    match rc.call(SVC, op, body).await {
        Ok(_) => Ok(()),
        Err(e) if gone(&e) => Ok(()),
        Err(e) => Err(rc.fail(SVC, &e)),
    }
}

const PERMISSION: &[&str] = &[
    "FunctionName",
    "Action",
    "Principal",
    "SourceArn",
    "SourceAccount",
    "EventSourceToken",
    "PrincipalOrgID",
    "FunctionUrlAuthType",
];

const ALIAS: &[&str] = &[
    "FunctionName",
    "Name",
    "FunctionVersion",
    "Description",
    "RoutingConfig",
];

const MAPPING: &[&str] = &[
    "FunctionName",
    "EventSourceArn",
    "Enabled",
    "BatchSize",
    "FilterCriteria",
    "MaximumBatchingWindowInSeconds",
    "ParallelizationFactor",
    "StartingPosition",
    "StartingPositionTimestamp",
    "DestinationConfig",
    "MaximumRecordAgeInSeconds",
    "BisectBatchOnFunctionError",
    "MaximumRetryAttempts",
    "TumblingWindowInSeconds",
    "Topics",
    "Queues",
    "SourceAccessConfigurations",
    "SelfManagedEventSource",
    "FunctionResponseTypes",
    "ScalingConfig",
    "DocumentDBEventSourceConfig",
    "KMSKeyArn",
    "MetricsConfig",
    "ProvisionedPollerConfig",
];

async fn create_non_function(rc: &Rc, p: &Value) -> Done {
    match rc.ty.as_str() {
        "AWS::Lambda::Permission" => {
            let id = super::generated_name(rc, 100, false)?;
            let mut body = pick(p, PERMISSION);
            body.put("StatementId", id.clone().into());
            call(rc, "AddPermission", body).await?;
            Ok(Made::new(id))
        }
        "AWS::Lambda::Version" => {
            let made = call(
                rc,
                "PublishVersion",
                pick(p, &["FunctionName", "Description", "CodeSha256"]),
            )
            .await?;
            let arn = made
                .at("FunctionArn")
                .as_str()
                .unwrap_or_default()
                .to_owned();
            let function = arn
                .rsplit_once(':')
                .map_or(arn.clone(), |(f, _)| f.to_owned());
            Ok(Made::new(&arn)
                .with("Version", made.at("Version").clone())
                .with("FunctionArn", function))
        }
        "AWS::Lambda::Alias" => {
            let made = call(rc, "CreateAlias", pick(p, ALIAS)).await?;
            let arn = made.at("AliasArn").as_str().unwrap_or_default().to_owned();
            Ok(Made::new(&arn).with("AliasArn", arn.clone()))
        }
        "AWS::Lambda::EventSourceMapping" => {
            let made = call(rc, "CreateEventSourceMapping", pick(p, MAPPING)).await?;
            let id = made.at("UUID").as_str().unwrap_or_default().to_owned();
            Ok(Made::new(&id).with("Id", id.clone()).with(
                "EventSourceMappingArn",
                made.at("EventSourceMappingArn").clone(),
            ))
        }
        "AWS::Lambda::Url" => {
            let mut body = pick(p, &["Qualifier", "AuthType", "Cors", "InvokeMode"]);
            body.put("FunctionName", p.at("TargetFunctionArn").clone());
            let made = call(rc, "CreateFunctionUrlConfig", body).await?;
            let function = made
                .at("FunctionArn")
                .as_str()
                .unwrap_or_default()
                .to_owned();
            Ok(Made::new(&function)
                .with("FunctionArn", function.clone())
                .with("FunctionUrl", made.at("FunctionUrl").clone()))
        }
        _ => create_layer_or_config(rc, p).await,
    }
}

async fn create_layer_or_config(rc: &Rc, p: &Value) -> Done {
    match rc.ty.as_str() {
        "AWS::Lambda::LayerVersion" => {
            let name =
                text(p, "LayerName").map_or_else(|| super::generated_name(rc, 140, false), Ok)?;
            let mut body = pick(
                p,
                &[
                    "Description",
                    "Content",
                    "CompatibleRuntimes",
                    "CompatibleArchitectures",
                    "LicenseInfo",
                ],
            );
            body.put("LayerName", name.into());
            let made = call(rc, "PublishLayerVersion", body).await?;
            let arn = made
                .at("LayerVersionArn")
                .as_str()
                .unwrap_or_default()
                .to_owned();
            Ok(Made::new(&arn).with("LayerVersionArn", arn.clone()))
        }
        "AWS::Lambda::LayerVersionPermission" => {
            let arn = text(p, "LayerVersionArn").unwrap_or_default();
            let (layer, version) = layer_parts(&arn);
            let id = super::generated_name(rc, 100, false)?;
            let mut body = pick(p, &["Action", "Principal", "OrganizationId"]);
            for (k, v) in [
                ("LayerName", json!(layer)),
                ("VersionNumber", json!(version)),
                ("StatementId", json!(id)),
            ] {
                body.put(k, v);
            }
            call(rc, "AddLayerVersionPermission", body).await?;
            Ok(Made::new(format!("{arn}#{id}")))
        }
        "AWS::Lambda::EventInvokeConfig" => {
            let body = pick(
                p,
                &[
                    "FunctionName",
                    "Qualifier",
                    "MaximumRetryAttempts",
                    "MaximumEventAgeInSeconds",
                    "DestinationConfig",
                ],
            );
            call(rc, "PutFunctionEventInvokeConfig", body).await?;
            Ok(Made::new(super::generated_name(rc, 128, false)?))
        }
        other => Err(format!("{other} is not a type doze-cloud makes")),
    }
}

/// The layer name (or ARN without its version) and the version number of a layer version ARN.
fn layer_parts(arn: &str) -> (String, i64) {
    match arn.rsplit_once(':') {
        Some((layer, v)) => (layer.to_owned(), v.parse().unwrap_or(0)),
        None => (arn.to_owned(), 0),
    }
}

async fn update_non_function(rc: &Rc, old: &Res, p: &Value) -> Done {
    let physical = old.physical.clone().unwrap_or_default();
    match rc.ty.as_str() {
        "AWS::Lambda::Alias" => {
            call(rc, "UpdateAlias", pick(p, ALIAS)).await?;
        }
        "AWS::Lambda::EventSourceMapping" => {
            let mut body = pick(p, MAPPING);
            if let Some(o) = body.as_object_mut() {
                for k in [
                    "EventSourceArn",
                    "StartingPosition",
                    "StartingPositionTimestamp",
                    "Topics",
                    "Queues",
                    "SelfManagedEventSource",
                ] {
                    o.remove(k);
                }
            }
            body.put("UUID", physical.clone().into());
            call(rc, "UpdateEventSourceMapping", body).await?;
        }
        "AWS::Lambda::Url" => {
            let mut body = pick(p, &["Qualifier", "AuthType", "Cors", "InvokeMode"]);
            body.put("FunctionName", p.at("TargetFunctionArn").clone());
            call(rc, "UpdateFunctionUrlConfig", body).await?;
        }
        "AWS::Lambda::EventInvokeConfig" => {
            let body = pick(
                p,
                &[
                    "FunctionName",
                    "Qualifier",
                    "MaximumRetryAttempts",
                    "MaximumEventAgeInSeconds",
                    "DestinationConfig",
                ],
            );
            call(rc, "PutFunctionEventInvokeConfig", body).await?;
        }
        _ => return create(rc, p).await,
    }
    let mut made = Made::new(physical);
    made.attrs = old.attrs_map();
    Ok(made)
}

async fn delete_non_function(rc: &Rc, res: &Res) -> Result<(), String> {
    let id = res.physical.clone().unwrap_or_default();
    let p = res.props_value();
    match rc.ty.as_str() {
        "AWS::Lambda::Permission" => {
            call_or_gone(
                rc,
                "RemovePermission",
                json!({"FunctionName": p.at("FunctionName"), "StatementId": id}),
            )
            .await
        }
        "AWS::Lambda::Version" => {
            let (function, version) = id.rsplit_once(':').unwrap_or((&id, ""));
            call_or_gone(
                rc,
                "DeleteFunction",
                json!({"FunctionName": function, "Qualifier": version}),
            )
            .await
        }
        "AWS::Lambda::Alias" => {
            call_or_gone(
                rc,
                "DeleteAlias",
                json!({"FunctionName": p.at("FunctionName"), "Name": p.at("Name")}),
            )
            .await
        }
        "AWS::Lambda::EventSourceMapping" => {
            call_or_gone(rc, "DeleteEventSourceMapping", json!({"UUID": id})).await
        }
        "AWS::Lambda::Url" => {
            let mut body = pick(&p, &["Qualifier"]);
            body.put("FunctionName", p.at("TargetFunctionArn").clone());
            call_or_gone(rc, "DeleteFunctionUrlConfig", body).await
        }
        "AWS::Lambda::LayerVersion" => {
            let (layer, version) = layer_parts(&id);
            call_or_gone(
                rc,
                "DeleteLayerVersion",
                json!({"LayerName": layer, "VersionNumber": version}),
            )
            .await
        }
        "AWS::Lambda::LayerVersionPermission" => {
            let (arn, sid) = id.split_once('#').unwrap_or((&id, ""));
            let (layer, version) = layer_parts(arn);
            call_or_gone(
                rc,
                "RemoveLayerVersionPermission",
                json!({"LayerName": layer, "VersionNumber": version, "StatementId": sid}),
            )
            .await
        }
        "AWS::Lambda::EventInvokeConfig" => {
            call_or_gone(
                rc,
                "DeleteFunctionEventInvokeConfig",
                pick(&p, &["FunctionName", "Qualifier"]),
            )
            .await
        }
        _ => Ok(()),
    }
}
