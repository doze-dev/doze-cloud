//! Repository policies (and the registry's, which has the same form): checked to be a policy, kept and answered as ECR keeps
//! them, stored and not evaluated. ECR answers the document written again by its own serializer (recorded 2026-12-17): members
//! in the order given, ` : ` after a name, two spaces a level, arrays on one line, and a list of one action or principal as
//! that one string. Actions are not held against ECR's own (recorded: `s3:GetObject` is accepted).

use aws_model_ecr::Operation;
use aws_wire::ApiError;
use aws_wire::input::In;
use serde_json::{Map, Value, json};

use crate::core::Core;
use crate::errors::constraint;
use crate::registry::registry;

/// `text` as ECR keeps a policy; `None` when it is not one (not JSON, no statement, or a statement without an effect, a
/// principal or an action).
pub(crate) fn kept(text: &str) -> Option<String> {
    let mut doc: Map<String, Value> = serde_json::from_str(text).ok()?;
    let statements = doc.get_mut("Statement")?;
    if statements.is_object() {
        *statements = Value::Array(vec![statements.take()]);
    }
    let list = statements.as_array_mut().filter(|s| !s.is_empty())?;
    for statement in list {
        let s = statement.as_object_mut()?;
        let effect = s.get("Effect").and_then(Value::as_str);
        let has = |a: &str, b: &str| s.contains_key(a) || s.contains_key(b);
        if !matches!(effect, Some("Allow" | "Deny"))
            || !has("Principal", "NotPrincipal")
            || !has("Action", "NotAction")
        {
            return None;
        }
        for key in ["Action", "NotAction", "Resource", "NotResource"] {
            if let Some(v) = s.get_mut(key) {
                unwrap_one(v);
            }
        }
        for key in ["Principal", "NotPrincipal"] {
            if let Some(Value::Object(kinds)) = s.get_mut(key) {
                kinds.values_mut().for_each(unwrap_one);
            }
        }
    }
    let mut out = String::new();
    write(&Value::Object(doc), 0, &mut out);
    Some(out)
}

fn unwrap_one(v: &mut Value) {
    if let Value::Array(items) = v
        && let [Value::String(only)] = items.as_mut_slice()
    {
        *v = Value::String(std::mem::take(only));
    }
}

/// Writes `v` as Jackson's default pretty printer does, which is what ECR's answers look like.
fn write(v: &Value, depth: usize, out: &mut String) {
    match v {
        Value::Object(map) if map.is_empty() => out.push_str("{ }"),
        Value::Array(items) if items.is_empty() => out.push_str("[ ]"),
        Value::Object(map) => {
            out.push('{');
            for (i, (key, value)) in map.iter().enumerate() {
                out.push_str(if i == 0 { "\n" } else { ",\n" });
                out.push_str(&"  ".repeat(depth + 1));
                out.push_str(&Value::String(key.clone()).to_string());
                out.push_str(" : ");
                write(value, depth + 1, out);
            }
            out.push('\n');
            out.push_str(&"  ".repeat(depth));
            out.push('}');
        }
        Value::Array(items) => {
            out.push_str("[ ");
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    out.push_str(", ");
                }
                write(item, depth, out);
            }
            out.push_str(" ]");
        }
        scalar => out.push_str(&scalar.to_string()),
    }
}

impl Core {
    pub(crate) fn repository_policy(
        &mut self,
        op: Operation,
        r: &In<'_>,
    ) -> Result<Value, ApiError> {
        let (account, name) = (registry(r).to_owned(), r.s("repositoryName").to_owned());
        let repo = self.repo_mut(&account, &name)?;
        let policy = match op {
            Operation::SetRepositoryPolicy => {
                let text = kept(r.s("policyText")).ok_or_else(|| {
                    constraint("PolicyText", "Invalid repository policy provided")
                })?;
                repo.policy = Some(text.clone());
                text
            }
            Operation::GetRepositoryPolicy => repo
                .policy
                .clone()
                .ok_or_else(|| no_policy(&name, &account))?,
            _ => repo
                .policy
                .take()
                .ok_or_else(|| no_policy(&name, &account))?,
        };
        Ok(json!({"registryId": account, "repositoryName": name, "policyText": policy}))
    }
}

fn no_policy(name: &str, account: &str) -> ApiError {
    ApiError::modeled(
        "RepositoryPolicyNotFoundException",
        format!(
            "Repository policy does not exist for the repository with name '{name}' in the registry with id '{account}'"
        ),
    )
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::kept;

    #[test]
    fn a_policy_is_written_again_as_ecr_writes_it() {
        let given = r#"{"Version":"2012-10-17","Statement":[{"Sid":"pull","Effect":"Allow","Principal":{"AWS":["arn:aws:iam::111122223333:root"]},"Action":["ecr:BatchGetImage","ecr:GetDownloadUrlForLayer"]}]}"#;
        assert_eq!(
            kept(given).unwrap(),
            "{\n  \"Version\" : \"2012-10-17\",\n  \"Statement\" : [ {\n    \"Sid\" : \"pull\",\n    \"Effect\" : \"Allow\",\n    \"Principal\" : {\n      \"AWS\" : \"arn:aws:iam::111122223333:root\"\n    },\n    \"Action\" : [ \"ecr:BatchGetImage\", \"ecr:GetDownloadUrlForLayer\" ]\n  } ]\n}"
        );
    }

    #[test]
    fn what_is_not_a_policy_is_refused() {
        for text in [
            "not json",
            "[]",
            "{}",
            r#"{"Statement":[]}"#,
            r#"{"Statement":[{"Effect":"Allow","Action":["ecr:BatchGetImage"]}]}"#,
            r#"{"Statement":[{"Effect":"Allow","Principal":"*"}]}"#,
            r#"{"Statement":[{"Effect":"Maybe","Principal":"*","Action":"ecr:*"}]}"#,
        ] {
            assert_eq!(kept(text), None, "{text}");
        }
        assert!(
            kept(r#"{"Statement":{"Effect":"Deny","NotPrincipal":"*","NotAction":"ecr:*"}}"#)
                .is_some()
        );
    }
}
