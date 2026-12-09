//! The view-model of SNS's SMS sandbox passwords (`api/sns.rs`).

use serde::Serialize;

/// `GET /api/v1/sns/sms-sandbox`: the sandbox's numbers with their one-time passwords, read from SNS's doze-only view (no SMS is
/// sent locally, so this is where the password is read).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct SmsSandbox {
    pub numbers: Vec<SandboxNumber>,
    /// Where it was read: `GET /_doze/sns/DozeSmsSandbox?Region=<region>` on the gateway, for a test to read the same.
    pub address: String,
}

/// One number of the sandbox.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct SandboxNumber {
    /// `+14255550100`.
    pub phone_number: String,
    /// `Pending` or `Verified`.
    pub status: String,
    /// The six-digit one-time password AWS would have texted.
    pub code: String,
    /// The language of the password's message (`en-US`).
    pub language: String,
}
