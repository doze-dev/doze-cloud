//! What an operation produces: its output as JSON, a status when the model's is not the one sent, and the stretches of blobs to send.

use std::sync::Arc;

use aws_wire::ApiError;
use doze_fs::fs::{Fs, RealFs};
use serde_json::Value;

/// A stretch of a blob to send.
pub(crate) struct Slice {
    pub(crate) file: Arc<<RealFs as Fs>::File>,
    pub(crate) from: u64,
    pub(crate) len: u64,
}

/// What an operation produced.
#[derive(Default)]
pub(crate) struct Out {
    pub(crate) json: Value,
    pub(crate) status: Option<u16>,
    pub(crate) body: Option<Vec<Slice>>,
}

pub(crate) type Answer = Result<Out, ApiError>;

impl Out {
    pub(crate) fn json(v: Value) -> Answer {
        Ok(Self {
            json: v,
            ..Self::default()
        })
    }

    pub(crate) fn empty() -> Answer {
        Self::json(Value::Object(serde_json::Map::new()))
    }

    /// An answer with no output and status 204 (some Put operations answer so although the model says 200).
    pub(crate) fn no_content() -> Answer {
        Ok(Self {
            json: Value::Object(serde_json::Map::new()),
            status: Some(204),
            body: None,
        })
    }
}
