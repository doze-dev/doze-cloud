//! The console's own server: what it answers at its first endpoints, the files of its bundle, the headers and origin proof that
//! keep it safe, its settings, and the Live tail on a real listener with its limits.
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

mod api;
mod files;
mod security;
mod settings;
mod stream;
