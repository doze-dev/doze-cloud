//! How much of each service is built, accepted or refused (`GET /api/v1/services`), and what is held for the operations it accepts
//! and does not run (`GET /api/v1/held`).

use serde::Serialize;

/// One API of a service and how much of AWS's model of it is built.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct ApiCoverage {
    /// The SDK id (`DynamoDB Streams`).
    pub sdk_id: String,
    /// The name in a credential scope (`dynamodb`).
    pub signing_name: String,
    /// Operations this build answers.
    pub built: u32,
    /// Operations it does not build and accepts: checked against AWS's model, stored, and not acted on.
    pub held: u32,
    /// Operations in AWS's model.
    pub total: u32,
}

/// One service and how much of it is built.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct ServiceRow {
    pub name: String,
    pub title: String,
    /// What it is for, as the Resources index groups it (`Messaging and events`).
    pub group: String,
    pub served: bool,
    /// Operations this build answers, over every API of the service.
    pub built: u32,
    /// Operations accepted and stored, not active, over every API of the service.
    pub held: u32,
    /// Operations in AWS's models of them.
    pub total: u32,
    /// Each API (most services have one; DynamoDB has its Streams, API Gateway has three).
    pub apis: Vec<ApiCoverage>,
}

/// `GET /api/v1/services`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct ServicesResponse {
    pub services: Vec<ServiceRow>,
}

/// One resource an operation no service builds was given: accepted and stored, not active locally.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct HeldRow {
    /// The service, by its `--services` name (`ssm`).
    pub service: String,
    /// The API's SDK id (`SSM`, `CloudWatch Logs`).
    pub api: String,
    /// What it is, in words (`Maintenance window`), from the operation that made it.
    pub kind: String,
    /// Its name, or the key it was made under when it was given none.
    pub name: String,
    /// Its ARN, when it has one.
    pub arn: Option<String>,
    /// Its own id (`mw-0c5e…`), when it has one besides its name.
    pub id: Option<String>,
    /// The operation that made it (`CreateMaintenanceWindow`).
    pub made_by: Option<String>,
    /// When it was made and last changed, in milliseconds since 1970.
    pub created_ms: u64,
    pub updated_ms: u64,
}

/// `GET /api/v1/held`: what is held in the region the console looks at, by service, then kind, then name.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct HeldResources {
    pub region: String,
    pub rows: Vec<HeldRow>,
}
