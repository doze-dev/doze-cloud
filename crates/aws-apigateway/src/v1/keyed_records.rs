//! The records a REST API keeps by key in its document (`authorizers` and `validators` by id, `models` by name): read one,
//! list them, patch one, delete one. Each kind's own file says what it makes and refuses.

use crate::core::Core;
use crate::doc::{child, items, obj};
use crate::errors::invalid_id;
use crate::patch::{Field, apply};
use crate::req::{Req, Res, none};

use super::{api, api_mut, page};

/// The record of `part` the request names by `key`; `thing` names it in the refusal.
pub(super) fn get(core: &Core, r: &Req, part: &str, key: &str, thing: &str) -> Res {
    let doc = api(core, r)?;
    obj(doc, part)
        .and_then(|m| m.get(r.s(key)))
        .cloned()
        .map(Into::into)
        .ok_or_else(|| invalid_id(thing))
}

pub(super) fn list(core: &Core, r: &Req, part: &str) -> Res {
    let doc = api(core, r)?;
    Ok(page(items(obj(doc, part)), r).into())
}

pub(super) fn update(
    core: &mut Core,
    r: &Req,
    part: &str,
    key: &str,
    thing: &str,
    fields: &[Field],
) -> Res {
    let doc = api_mut(core, r)?;
    let id = r.s(key);
    let slot = child(doc, part)
        .and_then(|m| m.get_mut(id))
        .ok_or_else(|| invalid_id(thing))?;
    let mut v = slot.clone();
    apply(&mut v, &r.patches(), fields)?;
    // WHY: the record and the answer are two values.
    *slot = v.clone();
    Ok(v.into())
}

pub(super) fn delete(core: &mut Core, r: &Req, part: &str, key: &str, thing: &str) -> Res {
    let doc = api_mut(core, r)?;
    let id = r.s(key);
    child(doc, part)
        .and_then(|m| m.remove(id))
        .ok_or_else(|| invalid_id(thing))?;
    none()
}
