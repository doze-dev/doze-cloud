//! The Lab against real services: its rules made and checked through the API (with the errors a model lists), the forced
//! events, an operation sent from its page, and rules acting on calls on the wire in each protocol.
//!
//! One test binary for the concept; each module is one of its subjects.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod api;
#[path = "../resources/world.rs"]
mod resources_world;
#[path = "../support/mod.rs"]
mod support;
mod wire;
mod world;

mod api_custom;
mod api_rules;
mod once;
mod send_body;
mod wire_cbor_rest_xml;
mod wire_json;
mod wire_lambda;
mod wire_listed;
mod wire_query;
