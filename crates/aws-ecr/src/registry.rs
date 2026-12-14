//! The registry a call names: `registryId`, or the caller's account.

use aws_wire::input::In;

/// The registry the call names: `registryId`, or the caller's account.
pub(crate) fn registry<'a>(r: &In<'a>) -> &'a str {
    r.opt("registryId")
        .filter(|id| !id.is_empty())
        .unwrap_or(r.account())
}
