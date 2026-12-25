//! The Resources pages and API against real services on a real bus: each descriptor, each service's kinds and deep pages, the
//! operations of a kind, the sentences a page says, what blocks a delete, and the call a form would make (the preview).
//!
//! One test binary for the concept; each module is one of its subjects.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod blocked;
mod code;
mod page_op;
#[path = "../support/mod.rs"]
mod support;
mod world;

mod answer_reading;
mod apigateway;
mod blockers;
mod blockers_iam;
mod calls_by_name;
mod cloudformation;
mod cloudformation_calm;
mod cloudwatch;
mod deep;
mod deep_logs;
mod descriptors;
mod dynamodb;
mod dynamodb_streams;
mod eventbridge;
mod flow;
mod iam_calls;
mod iam_delegation;
mod iam_ops;
mod items;
mod kinesis;
mod kms_secrets_parameters;
mod lambda;
mod logs;
mod objects;
mod ops;
mod page;
mod params;
mod preview;
mod preview_timestamp;
mod queue_pages;
mod regions;
mod s3;
mod sns;
mod sns_sms;
mod sns_subs;
mod sqs;
mod ssm_ops;
mod stepfunctions;
mod stepfunctions_tasks;
mod tags;
