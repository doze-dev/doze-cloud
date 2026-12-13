//! A REST API's request validators, kept by id: whether a method's body and parameters are checked.

use aws_model_api_gateway::Operation;
use serde_json::{Map, Value, json};

use super::api_mut;
use super::keyed_records::{delete, get, list, update};
use crate::core::Core;
use crate::doc::{child, copy};
use crate::patch::{Field, Kind, f};
use crate::req::{Req, Res, new_id};

pub(super) fn dispatch(core: &mut Core, op: Operation, r: &Req) -> Option<Res> {
    Some(match op {
        Operation::CreateRequestValidator => create_validator(core, r),
        Operation::GetRequestValidator => get(
            core,
            r,
            "validators",
            "requestValidatorId",
            "Request Validator",
        ),
        Operation::GetRequestValidators => list(core, r, "validators"),
        Operation::UpdateRequestValidator => update(
            core,
            r,
            "validators",
            "requestValidatorId",
            "Request Validator",
            VALIDATOR_FIELDS,
        ),
        Operation::DeleteRequestValidator => delete(
            core,
            r,
            "validators",
            "requestValidatorId",
            "Request Validator",
        ),
        _ => return None,
    })
}

const VALIDATOR_FIELDS: &[Field] = &[
    f("/name", Kind::Str),
    f("/validateRequestBody", Kind::Bool),
    f("/validateRequestParameters", Kind::Bool),
];

fn create_validator(core: &mut Core, r: &Req) -> Res {
    let doc = api_mut(core, r)?;
    let id = new_id(6)?;
    let mut v = Map::new();
    v.insert("id".into(), json!(id));
    copy(&mut v, &r.body, &["name"]);
    v.insert(
        "validateRequestBody".into(),
        json!(r.flag("validateRequestBody").unwrap_or(false)),
    );
    v.insert(
        "validateRequestParameters".into(),
        json!(r.flag("validateRequestParameters").unwrap_or(false)),
    );
    let v = Value::Object(v);
    if let Some(m) = child(doc, "validators") {
        m.insert(id, v.clone());
    }
    Ok(v.into())
}
