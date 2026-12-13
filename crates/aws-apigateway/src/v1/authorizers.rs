//! A REST API's authorizers (`TOKEN`, `REQUEST`, `COGNITO_USER_POOLS`), kept by id: made with the fields each kind needs, and
//! deleted only when no method uses them.

use aws_model_api_gateway::Operation;
use aws_wire::ApiError;
use serde_json::{Map, Value, json};

use super::api_mut;
use super::keyed_records::{delete, get, list, update};
use crate::core::Core;
use crate::doc::{child, copy, obj, text};
use crate::errors::{bad, conflict};
use crate::patch::{Field, Kind, f};
use crate::req::{Req, Res, new_id};

pub(super) fn dispatch(core: &mut Core, op: Operation, r: &Req) -> Option<Res> {
    Some(match op {
        Operation::CreateAuthorizer => create_authorizer(core, r),
        Operation::GetAuthorizer => get(core, r, "authorizers", "authorizerId", "Authorizer"),
        Operation::GetAuthorizers => list(core, r, "authorizers"),
        Operation::UpdateAuthorizer => update(
            core,
            r,
            "authorizers",
            "authorizerId",
            "Authorizer",
            AUTHORIZER_FIELDS,
        ),
        Operation::DeleteAuthorizer => delete_authorizer(core, r),
        _ => return None,
    })
}

const AUTHORIZER_FIELDS: &[Field] = &[
    f("/name", Kind::Str),
    f("/type", Kind::Str),
    f("/providerARNs", Kind::List),
    f("/authType", Kind::Str),
    f("/authorizerUri", Kind::Str),
    f("/authorizerCredentials", Kind::Str),
    f("/identitySource", Kind::Str),
    f("/identityValidationExpression", Kind::Str),
    f("/authorizerResultTtlInSeconds", Kind::Int),
];

fn create_authorizer(core: &mut Core, r: &Req) -> Res {
    let doc = api_mut(core, r)?;
    let kind = r.s("type");
    let name = r.s("name");
    let taken = obj(doc, "authorizers")
        .into_iter()
        .flat_map(|m| m.values())
        .any(|a| text(a, "name") == Some(name));
    if taken {
        return Err(conflict(format!("Authorizer name already exists: {name}")));
    }
    check_authorizer(kind, r)?;
    let id = new_id(6)?;
    let mut a = Map::new();
    a.insert("id".into(), json!(id));
    a.insert("name".into(), json!(name));
    a.insert("type".into(), json!(kind));
    copy(
        &mut a,
        &r.body,
        &[
            "providerARNs",
            "authType",
            "authorizerUri",
            "authorizerCredentials",
            "identitySource",
            "identityValidationExpression",
        ],
    );
    if kind == "TOKEN" && !a.contains_key("identitySource") {
        a.insert(
            "identitySource".into(),
            json!("method.request.header.Authorization"),
        );
    }
    a.insert(
        "authorizerResultTtlInSeconds".into(),
        json!(r.int("authorizerResultTtlInSeconds").unwrap_or(300)),
    );
    let a = Value::Object(a);
    if let Some(m) = child(doc, "authorizers") {
        m.insert(id, a.clone());
    }
    Ok(a.into())
}

/// What each kind of authorizer must name `(memory)` for the words.
fn check_authorizer(kind: &str, r: &Req) -> Result<(), ApiError> {
    match kind {
        "TOKEN" | "REQUEST" if r.opt("authorizerUri").is_none_or(str::is_empty) => Err(bad(
            format!("Authorizer uri is required for authorizer type {kind}"),
        )),
        "COGNITO_USER_POOLS"
            if r.value("providerARNs")
                .and_then(Value::as_array)
                .is_none_or(Vec::is_empty) =>
        {
            Err(bad(
                "ProviderARNs need to be specified for authorizer type COGNITO_USER_POOLS",
            ))
        }
        _ => Ok(()),
    }
}

fn delete_authorizer(core: &mut Core, r: &Req) -> Res {
    let doc = api_mut(core, r)?;
    let id = r.s("authorizerId");
    let used = obj(doc, "resources")
        .into_iter()
        .flat_map(|rs| rs.values())
        .flat_map(|res| {
            obj(res, "resourceMethods")
                .into_iter()
                .flat_map(|m| m.values())
        })
        .any(|m| text(m, "authorizerId") == Some(id));
    if used {
        return Err(conflict(format!(
            "Cannot delete authorizer '{id}', is referenced in a method"
        )));
    }
    delete(core, r, "authorizers", "authorizerId", "Authorizer")
}
