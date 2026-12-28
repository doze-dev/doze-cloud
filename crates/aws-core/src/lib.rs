//! What every aws crate shares. No dependencies: hex, the percent-encoding SigV4 and the REST protocols need, and calendar
//! arithmetic for the wire timestamp formats (so no date crate is linked). The domain types (ARNs, account ids, regions,
//! principals) join here in A4.

pub mod account;
pub mod agent;
pub mod arn;
pub mod base64;
pub mod expiry;
pub mod hex;
pub mod regions;
pub mod time;
pub mod uri;
pub mod wire_name;
