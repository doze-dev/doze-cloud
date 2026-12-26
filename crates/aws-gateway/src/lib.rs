//! The HTTP front of doze-cloud.
//!
//! A [`Gateway`] owns the listening socket and a set of [`aws_wire::service::Service`]s. A request is routed by the service
//! named in its SigV4 credential scope, authenticated (verified, or trusted: see [`Auth`]), read into memory up to a limit,
//! matched to an operation, decoded and validated against the model, handed to the service as an owned
//! [`aws_wire::service::Call`], and answered. Nothing here knows what any service does.
//!
//! AWS's protocols are awsJson, awsQuery, RPC v2 CBOR, REST JSON and REST XML; the service's model says which it speaks.

mod body;
mod cbor;
mod config;
mod cors;
mod fault;
mod head;
mod health;
pub mod held;
mod listening;
pub mod not_run;
mod observe;
mod pipeline;
mod presign;
mod query;
mod rest;
mod s3host;
mod server;
mod target;
mod upload;
mod web;
mod websig;

pub use config::{Auth, Config, Hooks};
pub use fault::{Ask, Done, Failure, Faults, LabNote, Tag, Verdict};
pub use observe::{AllowedBy, Did, Finished, MOST_MESSAGE, Observer, WouldDeny};
pub use server::{Gateway, Limits, Running};
