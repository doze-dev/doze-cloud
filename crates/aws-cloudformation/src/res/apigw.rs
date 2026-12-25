//! `AWS::ApiGateway::*` (REST APIs): `RestApi` (from properties, or imported from an OpenAPI `Body`/`BodyS3Location`), `Resource`,
//! `Method` (with its integration and responses), `Deployment`, `Stage` (with method settings and access logs), `Authorizer`,
//! `ApiKey`, `UsagePlan`, `UsagePlanKey`, `Model`, `RequestValidator` and `GatewayResponse`, through API Gateway's own operations
//! (signing name `apigateway`; members are lower camel case). When API Gateway is not running, the resource fails and says so.

use serde_json::{Map, Value, json};

use super::logs::{camel_of, lower_first};
use super::{Done, Made, Rc, document, gone, text};
use crate::j::J;
use crate::model::Res;

pub(crate) const SVC: &str = "apigateway";

pub(super) async fn call(rc: &Rc, op: &str, body: Value) -> Result<Value, String> {
    rc.call(SVC, op, body).await.map_err(|e| rc.fail(SVC, &e))
}

/// The properties named, renamed to lower camel case, with `extra` added.
pub(super) fn body(p: &Value, keys: &[&str], extra: &[(&str, Value)]) -> Value {
    let mut out = Map::new();
    for k in keys {
        if let Some(v) = p.get(*k).filter(|v| !v.is_null()) {
            out.insert(lower_first(k), camel_of(k, v));
        }
    }
    for (k, v) in extra {
        out.insert((*k).to_owned(), v.clone());
    }
    Value::Object(out)
}

pub(super) fn tags(p: &Value) -> Value {
    let mut m = Map::new();
    for t in p
        .get("Tags")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        m.insert(
            text(t, "Key").unwrap_or_default(),
            Value::String(text(t, "Value").unwrap_or_default()),
        );
    }
    Value::Object(m)
}

pub(super) async fn create(rc: &Rc, p: &Value) -> Done {
    let api = json!(text(p, "RestApiId"));
    match rc.ty.as_str() {
        "AWS::ApiGateway::RestApi" => rest_api(rc, p).await,
        "AWS::ApiGateway::Resource" => {
            let made = call(
                rc,
                "CreateResource",
                body(p, &["ParentId", "PathPart"], &[("restApiId", api)]),
            )
            .await?;
            let id = made.at("id").as_str().unwrap_or_default().to_owned();
            Ok(Made::new(&id).with("ResourceId", id.clone()))
        }
        "AWS::ApiGateway::Method" => method(rc, p).await,
        "AWS::ApiGateway::Deployment" => {
            let made = call(
                rc,
                "CreateDeployment",
                body(
                    p,
                    &["Description", "StageName", "StageDescription"],
                    &[("restApiId", api)],
                ),
            )
            .await?;
            let id = made.at("id").as_str().unwrap_or_default().to_owned();
            Ok(Made::new(&id).with("DeploymentId", id.clone()))
        }
        "AWS::ApiGateway::Stage" => {
            let keys = [
                "StageName",
                "DeploymentId",
                "Description",
                "Variables",
                "TracingEnabled",
                "CacheClusterEnabled",
                "CacheClusterSize",
            ];
            call(
                rc,
                "CreateStage",
                body(p, &keys, &[("restApiId", api.clone()), ("tags", tags(p))]),
            )
            .await?;
            let name = text(p, "StageName").unwrap_or_default();
            stage_settings(rc, &api, &name, p).await?;
            Ok(Made::new(name))
        }
        _ => create_simple(rc, p, api).await,
    }
}

async fn rest_api(rc: &Rc, p: &Value) -> Done {
    let spec = match (p.get("Body"), p.get("BodyS3Location")) {
        (Some(b), _) => Some(b.as_str().map_or_else(|| b.to_string(), str::to_owned)),
        (None, Some(loc)) => {
            let (bucket, key) = (
                loc.at("Bucket").as_str().unwrap_or_default(),
                loc.at("Key").as_str().unwrap_or_default(),
            );
            let bytes = crate::transform::include::object(
                rc.peers.as_deref(),
                &rc.caller,
                bucket,
                key,
                1 << 22,
            )
            .await
            .map_err(|e| rc.handler(&e, "NotFound"))?;
            Some(String::from_utf8_lossy(&bytes).into_owned())
        }
        (None, None) => None,
    };
    let made = match spec {
        Some(s) => call(rc, "ImportRestApi", json!({"body": aws_core::base64::encode(s.as_bytes()), "failOnWarnings": text(p, "FailOnWarnings") == Some("true".into())})).await?,
        None => {
            let name = text(p, "Name").map_or_else(|| super::generated_name(rc, 128, false), Ok)?;
            let keys = ["Description", "BinaryMediaTypes", "MinimumCompressionSize", "ApiKeySourceType", "EndpointConfiguration", "DisableExecuteApiEndpoint", "CloneFrom"];
            let mut b = body(p, &keys, &[("name", json!(name)), ("tags", tags(p))]);
            if let Some(policy) = document(p, "Policy") {
                b.put("policy", policy.into());
            }
            if let Some(src) = b.as_object_mut().and_then(|o| o.remove("apiKeySourceType")) {
                b.put("apiKeySource", src);
            }
            call(rc, "CreateRestApi", b).await?
        }
    };
    let id = made.at("id").as_str().unwrap_or_default().to_owned();
    rc.holds(&id);
    let root = match made.get("rootResourceId") {
        Some(r) => r.clone(),
        None => {
            let resources = call(rc, "GetResources", json!({"restApiId": id})).await?;
            resources
                .at("items")
                .as_array()
                .into_iter()
                .flatten()
                .find(|r| r.at("path") == "/")
                .map(|r| r.at("id").clone())
                .unwrap_or(Value::Null)
        }
    };
    Ok(Made::new(&id)
        .with("RestApiId", id.clone())
        .with("RootResourceId", root))
}

const METHOD: &[&str] = &[
    "AuthorizationType",
    "AuthorizerId",
    "ApiKeyRequired",
    "OperationName",
    "RequestParameters",
    "RequestModels",
    "RequestValidatorId",
    "AuthorizationScopes",
];

const INTEGRATION: &[&str] = &[
    "Type",
    "Uri",
    "Credentials",
    "RequestParameters",
    "RequestTemplates",
    "PassthroughBehavior",
    "ContentHandling",
    "TimeoutInMillis",
    "CacheNamespace",
    "CacheKeyParameters",
    "ConnectionType",
    "ConnectionId",
];

pub(super) async fn method(rc: &Rc, p: &Value) -> Done {
    let (api, resource, verb) = (
        json!(text(p, "RestApiId")),
        json!(text(p, "ResourceId")),
        json!(text(p, "HttpMethod")),
    );
    let ids = [
        ("restApiId", api.clone()),
        ("resourceId", resource.clone()),
        ("httpMethod", verb.clone()),
    ];
    let mut m = body(p, METHOD, &ids);
    if m.get("authorizationType").is_none() {
        m.put("authorizationType", "NONE".into());
    }
    call(rc, "PutMethod", m).await?;
    for r in p
        .get("MethodResponses")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        call(
            rc,
            "PutMethodResponse",
            body(
                r,
                &["StatusCode", "ResponseParameters", "ResponseModels"],
                &ids,
            ),
        )
        .await?;
    }
    if let Some(i) = p.get("Integration") {
        // On the wire `PutIntegration` calls the method it belongs to `requestHttpMethod`, and the backend's `httpMethod`.
        let of = [
            ("restApiId", api.clone()),
            ("resourceId", resource.clone()),
            ("requestHttpMethod", verb.clone()),
        ];
        let mut b = body(i, INTEGRATION, &of);
        if let Some(backend) = text(i, "IntegrationHttpMethod") {
            b.put("httpMethod", backend.into());
        }
        call(rc, "PutIntegration", b).await?;
        let keys = [
            "StatusCode",
            "SelectionPattern",
            "ResponseParameters",
            "ResponseTemplates",
            "ContentHandling",
        ];
        for r in i
            .get("IntegrationResponses")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            call(rc, "PutIntegrationResponse", body(r, &keys, &ids)).await?;
        }
    }
    let s = |v: &Value| v.as_str().unwrap_or_default().to_owned();
    Ok(Made::new(format!(
        "{}|{}|{}",
        s(&api),
        s(&resource),
        s(&verb)
    )))
}

/// A stage's access log and method settings, as `UpdateStage` patch operations (memory: the paths API Gateway documents).
pub(super) async fn stage_settings(
    rc: &Rc,
    api: &Value,
    stage: &str,
    p: &Value,
) -> Result<(), String> {
    let mut ops: Vec<Value> = Vec::new();
    if let Some(a) = p.get("AccessLogSetting") {
        ops.push(json!({"op": "replace", "path": "/accessLogSettings/destinationArn", "value": a.at("DestinationArn")}));
        ops.push(
            json!({"op": "replace", "path": "/accessLogSettings/format", "value": a.at("Format")}),
        );
    }
    for s in p
        .get("MethodSettings")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let path = text(s, "ResourcePath")
            .unwrap_or_else(|| "/*".into())
            .replace('/', "~1");
        let method = text(s, "HttpMethod").unwrap_or_else(|| "*".into());
        for (key, setting) in [
            ("LoggingLevel", "logging/loglevel"),
            ("DataTraceEnabled", "logging/dataTrace"),
            ("MetricsEnabled", "metrics/enabled"),
            ("ThrottlingBurstLimit", "throttling/burstLimit"),
            ("ThrottlingRateLimit", "throttling/rateLimit"),
            ("CachingEnabled", "caching/enabled"),
        ] {
            if let Some(v) = text(s, key) {
                let base = if path == "~1*" {
                    "/*".to_owned()
                } else {
                    path.clone()
                };
                ops.push(json!({"op": "replace", "path": format!("{base}/{method}/{setting}"), "value": v}));
            }
        }
    }
    if ops.is_empty() {
        return Ok(());
    }
    call(
        rc,
        "UpdateStage",
        json!({"restApiId": api, "stageName": stage, "patchOperations": ops}),
    )
    .await
    .map(|_| ())
}

/// A type made with one call: its operation, its properties, and the attribute its id goes under.
struct Simple {
    ty: &'static str,
    op: &'static str,
    keys: &'static [&'static str],
    attr: &'static str,
    on_api: bool,
    tagged: bool,
}

const SIMPLE: &[Simple] = &[
    Simple {
        ty: "AWS::ApiGateway::Authorizer",
        op: "CreateAuthorizer",
        keys: &[
            "Name",
            "Type",
            "ProviderARNs",
            "AuthType",
            "AuthorizerUri",
            "AuthorizerCredentials",
            "IdentitySource",
            "IdentityValidationExpression",
            "AuthorizerResultTtlInSeconds",
        ],
        attr: "AuthorizerId",
        on_api: true,
        tagged: false,
    },
    Simple {
        ty: "AWS::ApiGateway::ApiKey",
        op: "CreateApiKey",
        keys: &[
            "Name",
            "Description",
            "Enabled",
            "GenerateDistinctId",
            "Value",
            "StageKeys",
            "CustomerId",
        ],
        attr: "APIKeyId",
        on_api: false,
        tagged: true,
    },
    Simple {
        ty: "AWS::ApiGateway::UsagePlan",
        op: "CreateUsagePlan",
        keys: &[
            "UsagePlanName",
            "Description",
            "ApiStages",
            "Throttle",
            "Quota",
        ],
        attr: "Id",
        on_api: false,
        tagged: true,
    },
    Simple {
        ty: "AWS::ApiGateway::UsagePlanKey",
        op: "CreateUsagePlanKey",
        keys: &["UsagePlanId", "KeyId", "KeyType"],
        attr: "Id",
        on_api: false,
        tagged: false,
    },
    Simple {
        ty: "AWS::ApiGateway::Model",
        op: "CreateModel",
        keys: &["Name", "Description", "ContentType"],
        attr: "",
        on_api: true,
        tagged: false,
    },
    Simple {
        ty: "AWS::ApiGateway::RequestValidator",
        op: "CreateRequestValidator",
        keys: &["Name", "ValidateRequestBody", "ValidateRequestParameters"],
        attr: "RequestValidatorId",
        on_api: true,
        tagged: false,
    },
];

/// A REST API type made with one call ([`SIMPLE`]), and `GatewayResponse`.
async fn create_simple(rc: &Rc, p: &Value, api: Value) -> Done {
    if rc.ty == "AWS::ApiGateway::GatewayResponse" {
        let keys = [
            "ResponseType",
            "StatusCode",
            "ResponseParameters",
            "ResponseTemplates",
        ];
        call(
            rc,
            "PutGatewayResponse",
            body(p, &keys, &[("restApiId", api.clone())]),
        )
        .await?;
        let id = format!(
            "{}|{}",
            api.as_str().unwrap_or_default(),
            text(p, "ResponseType").unwrap_or_default()
        );
        return Ok(Made::new(id));
    }
    let Some(s) = SIMPLE.iter().find(|s| s.ty == rc.ty) else {
        return Err(format!("{} is not a type doze-cloud makes", rc.ty));
    };
    let mut extra = Vec::new();
    if s.on_api {
        extra.push(("restApiId", api));
    }
    if s.tagged {
        extra.push(("tags", tags(p)));
    }
    if s.ty == "AWS::ApiGateway::Model" {
        extra.push(("schema", json!(document(p, "Schema"))));
    }
    let mut b = body(p, s.keys, &extra);
    if let Some(name) = b.get("usagePlanName").cloned() {
        b.put("name", name);
    }
    let made = call(rc, s.op, b).await?;
    let id = made
        .at("id")
        .as_str()
        .or_else(|| made.at("name").as_str())
        .unwrap_or_default()
        .to_owned();
    let mut m = Made::new(&id);
    if !s.attr.is_empty() {
        m = m.with(s.attr, id.clone());
    }
    Ok(m)
}

pub(super) async fn update(rc: &Rc, old: &Res, p: &Value) -> Done {
    let id = old.physical.clone().unwrap_or_default();
    let api = json!(text(p, "RestApiId"));
    match rc.ty.as_str() {
        "AWS::ApiGateway::Stage" => {
            let mut ops = vec![
                json!({"op": "replace", "path": "/deploymentId", "value": text(p, "DeploymentId")}),
            ];
            if let Some(d) = text(p, "Description") {
                ops.push(json!({"op": "replace", "path": "/description", "value": d}));
            }
            if let Some(Value::Object(vars)) = p.get("Variables") {
                ops.extend(vars.iter().map(|(k, v)| json!({"op": "replace", "path": format!("/variables/{k}"), "value": v})));
            }
            call(
                rc,
                "UpdateStage",
                json!({"restApiId": api, "stageName": id, "patchOperations": ops}),
            )
            .await?;
            stage_settings(rc, &api, &id, p).await?;
        }
        "AWS::ApiGateway::Method" => {
            delete(rc, old).await?;
            return method(rc, p).await;
        }
        "AWS::ApiGateway::RestApi" if p.get("Body").is_some() => {
            let spec = p
                .get("Body")
                .map(|b| b.as_str().map_or_else(|| b.to_string(), str::to_owned))
                .unwrap_or_default();
            let b = json!({"restApiId": id, "mode": "overwrite", "body": aws_core::base64::encode(spec.as_bytes())});
            call(rc, "PutRestApi", b).await?;
        }
        "AWS::ApiGateway::GatewayResponse" => return create_simple(rc, p, api).await,
        _ => {}
    }
    let mut m = Made::new(&id);
    m.attrs = old.attrs_map();
    Ok(m)
}

/// The operation that deletes a type, and its request.
fn deletion(ty: &str, id: &str, p: &Value) -> Option<(&'static str, Value)> {
    let api = json!(text(p, "RestApiId"));
    Some(match ty {
        "AWS::ApiGateway::RestApi" => ("DeleteRestApi", json!({"restApiId": id})),
        "AWS::ApiGateway::Resource" => (
            "DeleteResource",
            json!({"restApiId": api, "resourceId": id}),
        ),
        "AWS::ApiGateway::Method" => (
            "DeleteMethod",
            json!({"restApiId": api, "resourceId": text(p, "ResourceId"), "httpMethod": text(p, "HttpMethod")}),
        ),
        "AWS::ApiGateway::Deployment" => (
            "DeleteDeployment",
            json!({"restApiId": api, "deploymentId": id}),
        ),
        "AWS::ApiGateway::Stage" => ("DeleteStage", json!({"restApiId": api, "stageName": id})),
        "AWS::ApiGateway::Authorizer" => (
            "DeleteAuthorizer",
            json!({"restApiId": api, "authorizerId": id}),
        ),
        "AWS::ApiGateway::ApiKey" => ("DeleteApiKey", json!({"apiKey": id})),
        "AWS::ApiGateway::UsagePlan" => ("DeleteUsagePlan", json!({"usagePlanId": id})),
        "AWS::ApiGateway::UsagePlanKey" => (
            "DeleteUsagePlanKey",
            json!({"usagePlanId": text(p, "UsagePlanId"), "keyId": id}),
        ),
        "AWS::ApiGateway::Model" => ("DeleteModel", json!({"restApiId": api, "modelName": id})),
        "AWS::ApiGateway::RequestValidator" => (
            "DeleteRequestValidator",
            json!({"restApiId": api, "requestValidatorId": id}),
        ),
        "AWS::ApiGateway::GatewayResponse" => (
            "DeleteGatewayResponse",
            json!({"restApiId": api, "responseType": text(p, "ResponseType")}),
        ),
        _ => return None,
    })
}

pub(super) async fn delete(rc: &Rc, res: &Res) -> Result<(), String> {
    let id = res.physical.clone().unwrap_or_default();
    let Some((op, b)) = deletion(&rc.ty, &id, &res.props_value()) else {
        return Ok(());
    };
    match rc.call(SVC, op, b).await {
        Ok(_) => Ok(()),
        Err(e) if gone(&e) || aws_peers::not_running(&e).is_some() => Ok(()),
        Err(e) => Err(rc.fail(SVC, &e)),
    }
}
