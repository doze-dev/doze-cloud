//! `AWS::ApiGatewayV2::*` (HTTP and WebSocket APIs): `Api` (from properties, or imported from an OpenAPI `Body`), `Route`,
//! `Integration`, `Stage`, `Deployment`, `Authorizer`, `RouteResponse` and `IntegrationResponse`, through API Gateway v2's own
//! operations. A member of the body is in lower camel case and one of the path or the query (`ApiId`, `StageName` of an update) as the
//! model spells it, which is as CloudFormation does. When the service is not running,
//! the resource fails and says so.

use serde_json::{Map, Value, json};

use super::logs::{camel_of, lower_first};
use super::{Done, Made, Rc, gone, text};
use crate::j::J;
use crate::model::Res;

/// The name API Gateway v2 is called by on the peer bus. It signs as `apigateway`, as v1 does, so doze-cloud registers it on the bus
/// as `apigatewayv2` (the bus keys services by name, and one name cannot mean both).
pub(crate) const SVC: &str = "apigatewayv2";

async fn call(rc: &Rc, op: &str, body: Value) -> Result<Value, String> {
    rc.call(SVC, op, body).await.map_err(|e| rc.fail(SVC, &e))
}

/// The properties `p` with `extra` as operation `op` takes them: each under the name the model gives it on the wire.
fn body(rc: &Rc, op: &str, p: &Value, extra: &[(&str, Value)]) -> Value {
    let tables = rc.peers.as_ref().and_then(|b| b.tables(SVC));
    let names: Vec<&str> = tables
        .and_then(|t| {
            let shape = t.op(t.find_op(op)?)?.input?;
            let s = t.shape(shape)?;
            Some(
                (s.first..s.first + s.count)
                    .filter_map(|i| t.member(i).map(|m| m.wire))
                    .collect(),
            )
        })
        .unwrap_or_default();
    let mut out = Map::new();
    let given = p.as_object().into_iter().flatten();
    for (k, v) in given
        .map(|(k, v)| (k.as_str(), v))
        .chain(extra.iter().map(|(k, v)| (*k, v)))
    {
        let name = if names.contains(&k) {
            k.to_owned()
        } else {
            lower_first(k)
        };
        let v = match k {
            "ResponseParameters" if rc.ty == "AWS::ApiGatewayV2::Integration" => mapped(v),
            _ => camel_of(k, v),
        };
        out.insert(name, v);
    }
    Value::Object(out)
}

/// An integration's `ResponseParameters`: CloudFormation lists each status's as `{ResponseParameters: [{Source, Destination}]}`,
/// the operation takes a map from the destination to the source.
fn mapped(v: &Value) -> Value {
    let statuses = v.as_object().into_iter().flatten().map(|(status, list)| {
        let pairs = list
            .get("ResponseParameters")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|x| Some((text(x, "Destination")?, x.get("Source")?.clone())))
            .collect();
        (status.clone(), Value::Object(pairs))
    });
    Value::Object(statuses.collect())
}

/// The kind, the create and update operation names, and the id member of each type.
fn kind(ty: &str) -> Option<(&'static str, &'static str)> {
    Some(match ty {
        "AWS::ApiGatewayV2::Route" => ("Route", "routeId"),
        "AWS::ApiGatewayV2::Integration" => ("Integration", "integrationId"),
        "AWS::ApiGatewayV2::Stage" => ("Stage", "stageName"),
        "AWS::ApiGatewayV2::Deployment" => ("Deployment", "deploymentId"),
        "AWS::ApiGatewayV2::Authorizer" => ("Authorizer", "authorizerId"),
        "AWS::ApiGatewayV2::RouteResponse" => ("RouteResponse", "routeResponseId"),
        "AWS::ApiGatewayV2::IntegrationResponse" => {
            ("IntegrationResponse", "integrationResponseId")
        }
        _ => return None,
    })
}

/// The attribute CloudFormation gives each type's id under, which is also the id's name in a path.
fn id_attr(noun: &str) -> &'static str {
    match noun {
        "Route" => "RouteId",
        "Integration" => "IntegrationId",
        "Deployment" => "DeploymentId",
        "Authorizer" => "AuthorizerId",
        "Stage" => "StageName",
        "RouteResponse" => "RouteResponseId",
        "IntegrationResponse" => "IntegrationResponseId",
        _ => "Id",
    }
}

pub(super) async fn create(rc: &Rc, p: &Value) -> Done {
    if rc.ty == "AWS::ApiGatewayV2::Api" {
        let made = match p.get("Body") {
            Some(b) => {
                let spec = b.as_str().map_or_else(|| b.to_string(), str::to_owned);
                let b = json!({"Body": spec, "Basepath": text(p, "BasePath"), "FailOnWarnings": text(p, "FailOnWarnings") == Some("true".into())});
                let b = body(rc, "ImportApi", &b, &[]);
                call(rc, "ImportApi", b).await?
            }
            None => {
                let mut b = body(rc, "CreateApi", p, &[]);
                if b.get("name").is_none() {
                    b.put("name", super::generated_name(rc, 128, false)?.into());
                }
                call(rc, "CreateApi", b).await?
            }
        };
        let id = made.at("apiId").as_str().unwrap_or_default().to_owned();
        return Ok(Made::new(&id)
            .with("ApiId", id.clone())
            .with("ApiEndpoint", made.at("apiEndpoint").clone()));
    }
    let Some((noun, id_member)) = kind(&rc.ty) else {
        return Err(format!("{} is not a type doze-cloud makes", rc.ty));
    };
    let op = format!("Create{noun}");
    let made = call(rc, &op, body(rc, &op, p, &[])).await?;
    let id = made.at(id_member).as_str().unwrap_or_default().to_owned();
    Ok(Made::new(&id).with(id_attr(noun), id.clone()))
}

pub(super) async fn update(rc: &Rc, old: &Res, p: &Value) -> Done {
    let id = old.physical.clone().unwrap_or_default();
    if rc.ty == "AWS::ApiGatewayV2::Api" {
        match p.get("Body") {
            Some(b) => {
                let spec = b.as_str().map_or_else(|| b.to_string(), str::to_owned);
                call(rc, "ReimportApi", json!({"ApiId": id, "body": spec})).await?;
            }
            None => {
                let b = body(rc, "UpdateApi", p, &[("ApiId", json!(id))]);
                call(rc, "UpdateApi", b).await?;
            }
        }
    } else if let Some((noun, _)) = kind(&rc.ty) {
        let op = format!("Update{noun}");
        let b = body(rc, &op, p, &[(id_attr(noun), json!(id))]);
        call(rc, &op, b).await?;
    }
    let mut m = Made::new(&id);
    m.attrs = old.attrs_map();
    Ok(m)
}

pub(super) async fn delete(rc: &Rc, res: &Res) -> Result<(), String> {
    let id = res.physical.clone().unwrap_or_default();
    let p = res.props_value();
    let (op, body) = if rc.ty == "AWS::ApiGatewayV2::Api" {
        ("DeleteApi".to_owned(), json!({"ApiId": id}))
    } else if let Some((noun, _)) = kind(&rc.ty) {
        let mut b = json!({"ApiId": text(&p, "ApiId")});
        b.put(id_attr(noun), json!(id));
        // The route or the integration a response is of.
        for k in ["RouteId", "IntegrationId"] {
            if let Some(v) = text(&p, k) {
                b.put(k, v.into());
            }
        }
        (format!("Delete{noun}"), b)
    } else {
        return Ok(());
    };
    match rc.call(SVC, &op, body).await {
        Ok(_) => Ok(()),
        Err(e) if gone(&e) || aws_peers::not_running(&e).is_some() => Ok(()),
        Err(e) => Err(rc.fail(SVC, &e)),
    }
}
