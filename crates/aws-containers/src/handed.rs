//! The engine doze hands an instance (module protocol 2.4, `Instance.containers`), and the address a container on it reaches
//! this server's gateway by.
//!
//! - **Which engine.** Its socket comes after one the user named in the block and before everything else (`find.rs`).
//! - **Whose containers.** Its `owner` is the value of `dev.doze.owner` on every container (`aws/aws.shop`, the instance and its
//!   stack), which doze stops when the instance sleeps or stops and removes with its data.
//! - **The gateway's address, by name.** On doze's engine a container reaches a `.doze` name as a program on this Mac does: the
//!   engine carries the connection out to the Mac, where doze's network daemon takes it to the instance's listener. So
//!   `AWS_ENDPOINT_URL` is the instance's own address (`http://aws.shop.doze:4566`), the one the app and the browser use, and the
//!   URLs services hand back (a queue's URL, a presigned S3 URL, an API's endpoint) work from the Mac too, and still work after
//!   doze-cloud restarts on another private port. That needs the name to have an address of its own: with names on but the
//!   machine not set up for them, the name is `127.0.0.1` on this Mac, which in a container is the container itself. Then, as
//!   with names off, the gateway is reached by `host.docker.internal` at the port it listens on, as standalone.
//! - **The Runtime API** is never reached by name: it listens on `127.0.0.1` at a port of its own for each function, which no
//!   name forwards (doze's network daemon answers a port nobody registered with a reset). doze's engine carries
//!   `host.docker.internal` to the Mac's loopback, so the Runtime API is reached there, inside doze as standalone.

use std::net::IpAddr;

/// The engine doze handed the instance.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Handed {
    /// Its Docker API socket (`/Users/me/.doze/containers/run/docker.sock`); empty when doze handed one this build cannot use
    /// (a TCP address), so the engine is looked for as standalone.
    pub socket: String,
    /// The value of `dev.doze.owner` on each container (`aws/aws.shop`).
    pub owner: String,
    /// The name a container reaches this instance by: its `.doze` name (`aws.shop.doze`), else `host.docker.internal`.
    pub host_name: String,
}

/// The advertised gateway URL, when its host is the name doze handed (`http://aws.shop.doze:4566` for `aws.shop.doze`).
#[must_use]
pub(crate) fn by_name<'a>(advertised: &'a str, host_name: &str) -> Option<&'a str> {
    let host_name = host_name.trim_end_matches('.');
    if host_name.is_empty() || !host_name.ends_with(".doze") {
        return None;
    }
    let rest = advertised.strip_prefix("http://")?;
    let authority = rest.split('/').next().unwrap_or(rest);
    let host = authority
        .rsplit_once(':')
        .map_or(authority, |(h, _)| h)
        .trim_end_matches('.');
    host.eq_ignore_ascii_case(host_name)
        .then(|| advertised.trim_end_matches('/'))
}

/// Whether a container reaches a name this Mac resolves to `addrs`: it has addresses, and none is a loopback one (which in the
/// container would be the container itself).
#[must_use]
pub(crate) fn reachable(addrs: &[IpAddr]) -> bool {
    !addrs.is_empty()
        && addrs
            .iter()
            .all(|a| !a.is_loopback() && !a.is_unspecified())
}

/// The host and port of an `http://host:port` URL, for a lookup.
pub(crate) fn authority(url: &str) -> Option<(String, u16)> {
    let rest = url.strip_prefix("http://")?;
    let authority = rest.split('/').next().unwrap_or(rest);
    let (host, port) = authority.rsplit_once(':')?;
    Some((host.to_owned(), port.parse().ok()?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_advertised_url_is_used_only_when_it_is_the_handed_name() {
        let url = "http://aws.shop.doze:4566";
        assert_eq!(by_name(url, "aws.shop.doze"), Some(url));
        assert_eq!(
            by_name("http://aws.shop.doze:4566/", "aws.shop.doze."),
            Some(url)
        );
        assert_eq!(by_name(url, "host.docker.internal"), None, "names off");
        assert_eq!(by_name("http://127.0.0.1:4566", "aws.shop.doze"), None);
        assert_eq!(by_name(url, "aws.other.doze"), None);
        assert_eq!(by_name("", "aws.shop.doze"), None, "nothing advertised");
    }

    #[test]
    fn a_name_on_loopback_is_not_reachable_from_a_container() {
        let ip = |s: &str| s.parse::<IpAddr>().unwrap();
        assert!(reachable(&[ip("198.19.0.7")]));
        assert!(
            !reachable(&[ip("127.0.0.1")]),
            "names on, machine not set up"
        );
        assert!(!reachable(&[ip("198.19.0.7"), ip("::1")]));
        assert!(!reachable(&[]), "it does not resolve");
        assert_eq!(
            authority("http://aws.shop.doze:4566"),
            Some(("aws.shop.doze".to_owned(), 4566))
        );
        assert_eq!(authority("https://x:1"), None);
    }
}
