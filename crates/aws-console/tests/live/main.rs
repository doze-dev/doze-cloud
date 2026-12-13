//! Live and the spaces beside it, against real services on a real bus: the record of calls as pages, the map of how resources
//! are wired, the Home boards, Home, Access, Lab and Settings together, and the policies Explain reads.
//!
//! One test binary for the concept; each module is one of its subjects.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

#[path = "../support/mod.rs"]
mod support;
#[path = "../resources/world.rs"]
mod world;

mod access_policies;
mod calls;
mod home_boards;
mod spaces;
mod wiring;
