//! A container engine for the services that run containers: Lambda's container-image functions now, ECS's tasks later.
//!
//! - [`Engine`] is the small interface they use: what the engine is and how its containers reach this machine; pull (with
//!   credentials); create, start, stop, remove; follow the logs; wait; inspect; list by label; networks with aliases; volumes.
//! - Its one implementation is the Docker Engine API over a Unix socket (`docker.rs`), which doze-containers, Docker Desktop,
//!   Colima, OrbStack and Podman all serve. It uses hyper's client, already in the binary through the gateway.
//! - [`Containers`] finds the engine the first time it is needed (`find.rs` says in what order), so a server that runs no
//!   container never touches a socket. Every container carries [`OWNER_LABEL`] (`aws/<instance>`) and [`SCOPE_LABEL`]; a sweep
//!   (`sweep.rs`) removes only containers and networks carrying both, never anyone else's. A network goes with its last user
//!   (`networks.rs`).
//! - Inside doze, the engine doze hands the instance is used (after a socket the user named), and its owner is the label's value
//!   (`handed.rs`).
//! - Windows (Docker Desktop's named pipe) is not built yet: finding an engine there says so.
//!
//! The `fake` feature serves a fake engine on a Unix socket for tests, whose containers are host processes.

mod api;
#[cfg(unix)]
mod docker;
mod find;
#[cfg(unix)]
mod frames;
mod handed;
#[cfg(unix)]
mod http;
mod lazy;
mod marker;
mod networks;
mod ready;
pub mod reference;
mod sweep;
mod volumes;

#[cfg(all(unix, feature = "fake"))]
pub mod fake;

pub use api::{
    About, Archived, Auth, Create, Engine, Error, Fut, Health, HostRoute, ImageInfo, Images,
    Inspect, Kind, LogStream, Network, Next, Output, PortMap, Source, Volume,
};
#[cfg(unix)]
pub use docker::Docker;
pub use find::{Candidate, HANDED, INSTALL, Lookup, NoEngine, Origin, Tried, candidates};
pub use handed::Handed;
pub use lazy::{
    Containers, OWNER_LABEL, RUN_LABEL, SCOPE_LABEL, Settings, connect_at, find_engine,
};
pub use networks::NetworkUse;
pub use ready::{Ready, Unready, engine_platform, ready};

#[cfg(all(test, unix, feature = "fake"))]
mod tests;
#[cfg(all(test, unix, feature = "fake"))]
mod tests_marker;
#[cfg(all(test, unix, feature = "fake"))]
mod tests_networks;
#[cfg(all(test, unix, feature = "fake"))]
mod tests_ready;
#[cfg(all(test, unix, feature = "fake"))]
mod tests_volumes;
