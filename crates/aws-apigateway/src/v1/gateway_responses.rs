//! A REST API's gateway responses, kept by type: what API Gateway answers with when it refuses a call itself (the defaults are in
//! `gwresp`).

use aws_model_api_gateway::Operation;
use serde_json::{Map, Value, json};

use super::{api, api_mut, page};
use crate::core::Core;
use crate::doc::{child, obj, put};
use crate::errors::not_found;
use crate::gwresp;
use crate::patch::{Field, Kind, apply, f};
use crate::req::{Req, Res, none};

pub(super) fn dispatch(core: &mut Core, op: Operation, r: &Req) -> Option<Res> {
    Some(match op {
        Operation::PutGatewayResponse => put_response(core, r),
        Operation::GetGatewayResponse => {
            api(core, r).map(|d| gwresp::of(obj(d, "responses"), r.s("responseType")).into())
        }
        Operation::GetGatewayResponses => {
            api(core, r).map(|d| page(gwresp::all(obj(d, "responses")), r).into())
        }
        Operation::UpdateGatewayResponse => update_response(core, r),
        Operation::DeleteGatewayResponse => delete_response(core, r),
        _ => return None,
    })
}

fn put_response(core: &mut Core, r: &Req) -> Res {
    let doc = api_mut(core, r)?;
    let kind = r.s("responseType");
    let mut v = Map::new();
    v.insert("defaultResponse".into(), json!(false));
    v.insert(
        "responseParameters".into(),
        r.value("responseParameters")
            .cloned()
            .unwrap_or_else(|| json!({})),
    );
    v.insert(
        "responseTemplates".into(),
        // Without templates of its own, a response keeps the default's (recorded 2026-11-15).
        r.value("responseTemplates").cloned().unwrap_or_else(|| {
            gwresp::default_of(kind)
                .get("responseTemplates")
                .cloned()
                .unwrap_or_else(|| json!({}))
        }),
    );
    v.insert("responseType".into(), json!(kind));
    let status = r.opt("statusCode").map(str::to_owned).or_else(|| {
        gwresp::default_of(kind)
            .get("statusCode")
            .and_then(Value::as_str)
            .map(str::to_owned)
    });
    if let Some(code) = status {
        v.insert("statusCode".into(), json!(code));
    }
    let v = Value::Object(v);
    if let Some(m) = child(doc, "responses") {
        m.insert(kind.to_owned(), v.clone());
    }
    Ok(v.into())
}

const RESPONSE_FIELDS: &[Field] = &[
    f("/statusCode", Kind::Str),
    f("/responseParameters", Kind::Map),
    f("/responseTemplates", Kind::Map),
];

fn update_response(core: &mut Core, r: &Req) -> Res {
    let doc = api_mut(core, r)?;
    let kind = r.s("responseType");
    let mut v = gwresp::of(obj(doc, "responses"), kind);
    apply(&mut v, &r.patches(), RESPONSE_FIELDS)?;
    put(&mut v, "defaultResponse", json!(false));
    if let Some(m) = child(doc, "responses") {
        m.insert(kind.to_owned(), v.clone());
    }
    Ok(v.into())
}

fn delete_response(core: &mut Core, r: &Req) -> Res {
    let doc = api_mut(core, r)?;
    let kind = r.s("responseType");
    child(doc, "responses")
        .and_then(|m| m.remove(kind))
        .ok_or_else(|| not_found("Invalid Gateway Response identifier specified"))?;
    none()
}
