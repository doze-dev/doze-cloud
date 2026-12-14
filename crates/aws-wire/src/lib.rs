//! AWS wire protocols, sans-IO.
//!
//! - [`ApiError`]: a failure as a service states it; each protocol words it its own way.
//! - [`RequestId`]: the id every answer carries.
//! - [`json`]: the awsJson1.0 and 1.1 protocols: route by `X-Amz-Target`, answer, and fail.
//! - [`service`]: the contract between a service and the gateway (a decoded [`service::Call`] in, an [`service::Output`] out).
//! - [`from_auth`]: authentication failures, worded per protocol family.
//!
//! The Query, REST and CBOR protocols join as the services that speak them are built.

mod auth_error;
pub mod cbor;
mod error;
pub mod eventstream;
pub mod forced;
pub mod handler;
pub mod input;
pub mod json;
pub mod local;
pub mod located;
pub mod query;
mod request_id;
pub mod rest;
pub mod service;
pub mod storage;
pub mod tags;

pub use auth_error::{Family, from_auth};
pub use error::{Absent, ApiError, BodyFields, Fault};
pub use request_id::RequestId;
