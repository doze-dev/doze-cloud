//! The transformer of a log group (`PutTransformer`, `GetTransformer`, `DeleteTransformer`, `TestTransformer`), and its use at
//! ingestion: each event `PutLogEvents` takes is run through the group's transformer and the result kept beside the original. Logs
//! Insights reads the transformed fields; metric and subscription filters with `applyOnTransformedLogs` match and send the
//! transformed event; `GetLogEvents` and `FilterLogEvents` answer the original (memory). The processors are `transform`.

use aws_wire::ApiError;
use aws_wire::input::In;
use serde_json::{Value, json};

use crate::core::Core;
use crate::errors::no_group;
use crate::events::Incoming;
use crate::model::{Doc, doc_key};
use crate::names::name_of_identifier;
use crate::transform::{Meta, Transformer};

pub(crate) const TRANSFORMER: &str = "transformer";

/// (memory)
fn no_transformer() -> ApiError {
    ApiError::modeled(
        "ResourceNotFoundException",
        "The specified log group does not have a transformer.",
    )
}

impl Core {
    /// The name of the group a `logGroupIdentifier` names, which must exist.
    pub(crate) fn identified(&self, r: &In<'_>) -> Result<String, ApiError> {
        let name = name_of_identifier(r.s("logGroupIdentifier"));
        self.groups
            .get(&name)
            .map(|g| g.name.clone())
            .ok_or_else(no_group)
    }

    pub(crate) fn put_transformer(&mut self, r: &In<'_>) -> Result<Value, ApiError> {
        let name = self.identified(r)?;
        if self
            .groups
            .get(&name)
            .is_some_and(|g| g.class != "STANDARD")
        {
            // The model: "You can create transformers only for the log groups in the Standard log class." Wording (memory).
            return Err(ApiError::modeled(
                "InvalidOperationException",
                "Transformers can be created only for log groups in the Standard log class.",
            ));
        }
        let config = r.json("transformerConfig").unwrap_or(Value::Null);
        Transformer::parse(&config)?;
        let now = self.now_ms();
        let created = self
            .stored_transformer(&name)
            .and_then(|t| t.get("creationTime").and_then(Value::as_i64))
            .unwrap_or(now);
        let doc =
            json!({"creationTime": created, "lastModifiedTime": now, "transformerConfig": config});
        self.docs.insert(
            doc_key(TRANSFORMER, &name),
            Doc {
                json: doc.to_string(),
                updated_ms: now,
            },
        );
        Ok(json!({}))
    }

    fn stored_transformer(&self, group: &str) -> Option<Value> {
        self.docs
            .get(&doc_key(TRANSFORMER, group))
            .and_then(|d| serde_json::from_str(&d.json).ok())
    }

    pub(crate) fn get_transformer(&self, r: &In<'_>) -> Result<Value, ApiError> {
        let name = self.identified(r)?;
        // Recorded 2026-11-19: after DeleteTransformer AWS answers an empty config, not a refusal (taken to hold for a group that
        // never had one too).
        let Some(mut t) = self.stored_transformer(&name) else {
            return Ok(json!({"transformerConfig": []}));
        };
        // Recorded 2026-11-19: the identifier as the request gave it (a name stays a name).
        crate::answer::Put::put(
            &mut t,
            "logGroupIdentifier",
            json!(r.s("logGroupIdentifier")),
        );
        if let Some(c) = t.get_mut("transformerConfig") {
            crate::transform::with_defaults(c);
        }
        Ok(t)
    }

    pub(crate) fn delete_transformer(&mut self, r: &In<'_>) -> Result<Value, ApiError> {
        let name = self.identified(r)?;
        self.docs
            .remove(&doc_key(TRANSFORMER, &name))
            .ok_or_else(no_transformer)?;
        Ok(json!({}))
    }

    /// `TestTransformer` needs no group. An event the transformer makes nothing of is shown as it came. (memory)
    pub(crate) fn test_transformer(r: &In<'_>) -> Result<Value, ApiError> {
        let config = r.json("transformerConfig").unwrap_or(Value::Null);
        let t = Transformer::parse(&config)?;
        let meta = Meta {
            group: "",
            stream: "",
            account: r.account(),
            region: r.region(),
        };
        let mut out = Vec::new();
        for (i, m) in r.strings("logEventMessages").iter().enumerate() {
            let made = t.test(m, &meta).map_err(crate::transform::invalid)?;
            out.push(json!({
                "eventNumber": i + 1,
                "eventMessage": m,
                "transformedEventMessage": made.unwrap_or_else(|| m.clone()),
            }));
        }
        Ok(json!({"transformedLogs": out}))
    }

    /// What the group's transformer makes of each event (`None` for each when it has none).
    pub(crate) fn transformed(
        &self,
        group: &str,
        r: &In<'_>,
        events: &[Incoming],
    ) -> Vec<Option<String>> {
        let t = self
            .stored_transformer(group)
            .and_then(|t| t.get("transformerConfig").cloned())
            .and_then(|c| Transformer::parse(&c).ok());
        let Some(t) = t else {
            return vec![None; events.len()];
        };
        let meta = Meta {
            group,
            stream: r.s("logStreamName"),
            account: r.account(),
            region: r.region(),
        };
        events.iter().map(|e| t.apply(&e.message, &meta)).collect()
    }
}
