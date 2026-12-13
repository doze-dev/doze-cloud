//! A REST API's models, kept by name: a JSON schema with its content type, and the mapping template made from it
//! (`GetModelTemplate`).

use aws_model_api_gateway::Operation;
use serde_json::{Map, Value, json};

use super::keyed_records::{delete, get, list, update};
use super::{api, api_mut};
use crate::core::Core;
use crate::doc::{child, obj, text};
use crate::errors::{bad, conflict};
use crate::patch::{Field, Kind, f};
use crate::req::{Req, Res, new_id};

pub(super) fn dispatch(core: &mut Core, op: Operation, r: &Req) -> Option<Res> {
    Some(match op {
        Operation::CreateModel => create_model(core, r),
        Operation::GetModel => get(core, r, "models", "modelName", "Model"),
        Operation::GetModels => list(core, r, "models"),
        Operation::UpdateModel => update(core, r, "models", "modelName", "Model", MODEL_FIELDS),
        Operation::DeleteModel => delete(core, r, "models", "modelName", "Model"),
        Operation::GetModelTemplate => model_template(core, r),
        _ => return None,
    })
}

/// `GetModelTemplate`: the mapping template of the model's schema; a `$ref` names another model of the API.
fn model_template(core: &Core, r: &Req) -> Res {
    let doc = api(core, r)?;
    let models = obj(doc, "models");
    let schema = models
        .and_then(|m| m.get(r.s("modelName")))
        // Recorded 2026-11-19.
        .ok_or_else(|| {
            crate::errors::not_found(format!(
                "Invalid model name specified: {}",
                r.s("modelName")
            ))
        })
        .map(|m| text(m, "schema").unwrap_or("{}"))?;
    let by_name = |n: &str| {
        models?
            .get(n)
            .and_then(|m| serde_json::from_str(text(m, "schema")?).ok())
    };
    Ok(json!({"value": crate::template::generate(schema, &by_name)}).into())
}

const MODEL_FIELDS: &[Field] = &[f("/description", Kind::Str), f("/schema", Kind::Str)];

fn create_model(core: &mut Core, r: &Req) -> Res {
    let doc = api_mut(core, r)?;
    let name = r.s("name");
    if name.is_empty() || !name.bytes().all(|b| b.is_ascii_alphanumeric()) {
        // Recorded 2026-11-15.
        return Err(bad(format!("Model name must be alphanumeric: {name}")));
    }
    if obj(doc, "models").is_some_and(|m| m.contains_key(name)) {
        return Err(conflict("Model name already exists for this REST API"));
    }
    if let Some(schema) = r.opt("schema")
        && serde_json::from_str::<Value>(schema).is_err()
    {
        return Err(bad(
            "Invalid model specified: Validation Result: warnings : [], errors : [Invalid model schema specified]",
        ));
    }
    let model = new_model(
        name,
        r.opt("description"),
        r.opt("schema"),
        r.s("contentType"),
    )?;
    if let Some(m) = child(doc, "models") {
        m.insert(name.to_owned(), model.clone());
    }
    Ok(model.into())
}

/// A model record.
pub(crate) fn new_model(
    name: &str,
    description: Option<&str>,
    schema: Option<&str>,
    content: &str,
) -> Result<Value, aws_seal::random::NoRandomness> {
    let mut m = Map::new();
    m.insert("id".into(), json!(new_id(6)?));
    m.insert("name".into(), json!(name));
    if let Some(d) = description {
        m.insert("description".into(), json!(d));
    }
    if let Some(s) = schema {
        m.insert("schema".into(), json!(s));
    }
    m.insert("contentType".into(), json!(content));
    Ok(Value::Object(m))
}
