//! IAM does not tell names apart by case. The model says so of every name it takes ("Names are not distinguished by case. For example,
//! you cannot create resources named both MyResource and myresource"), and it is why `CreateUser DEV` is refused while `dev` exists.
//! The same holds for a lookup: `GetUser DEV` finds `dev`. A request that names an existing user, group or role in another case
//! is read as naming it by the spelling it was made with, so every handler after this sees one spelling.

use aws_model_iam::Operation as Op;
use aws_model_iam::tables::TABLES;
use aws_wire::input::In;
use aws_wire::service::Call;

use crate::core::{Core, entity_key};
use crate::model::Kind;

impl Core {
    /// The call with the stored spelling in place of a name typed in another case, when one was; the operations that make a name
    /// keep what was typed.
    pub(crate) fn respell(&self, call: &Call) -> Option<Call> {
        if matches!(
            Op::from_index(call.op),
            Some(Op::CreateUser | Op::CreateGroup | Op::CreateRole)
        ) {
            return None;
        }
        let mut respelled: Option<Call> = None;
        for (member, kind) in [
            ("UserName", Kind::User),
            ("GroupName", Kind::Group),
            ("RoleName", Kind::Role),
        ] {
            let r = In::of(&TABLES, respelled.as_ref().unwrap_or(call));
            let Some(typed) = r.opt(member) else {
                continue;
            };
            if self.entities.get(&entity_key(kind, typed)).is_some() {
                continue;
            }
            let prefix = entity_key(kind, "");
            let stored = self
                .entities
                .iter()
                .find(|(key, e)| key.starts_with(&prefix) && e.name.eq_ignore_ascii_case(typed))
                .map(|(_, e)| e.name.clone());
            if let Some(next) = stored.and_then(|s| r.with_text(member, &s)) {
                respelled = Some(next);
            }
        }
        respelled
    }
}
