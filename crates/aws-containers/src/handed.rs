//! The engine doze hands an instance (module protocol 2.4, `Instance.containers`), and the address a container on it reaches
//! this server's gateway by.
//!
//! - **Which engine.** Its socket comes after one the user named in the block and before everything else (`find.rs`).
//! - **Whose containers.** Its `owner` is the value of `dev.doze.owner` on every container (`aws/aws.shop`, the instance and its
//!   stack), which doze stops when the instance sleeps or stops and removes with its data.
//! - **The gateway's address** ([`gateway_url`]), the first of these that holds:
//!   - **By name.** On doze's engine a container reaches a `.doze` name as a program on this Mac does: the engine carries the
//!     connection out to the Mac, where doze's network daemon takes it to the instance's listener (doze-containers decision
//!     0024). So `AWS_ENDPOINT_URL` is the instance's own address (`http://aws.shop.doze:4566`), the one the app and the
//!     browser use, and the URLs services hand back (a queue's URL, a presigned S3 URL, an API's endpoint) work from the Mac
//!     too, and still work after doze-cloud restarts on another private port. It holds on doze's engine whether doze handed it
//!     or it was found (an older doze hands none; the engine and its path are the same), and only when the name has an address
//!     of its own: with names on but the machine not set up for them, the name is `127.0.0.1` on this Mac, which in a
//!     container is the container itself. Other engines are not given the name: the one probe of Colima reaching a `.doze`
//!     address was its default user-mode network, not its other network modes, and Docker Desktop, OrbStack and Podman are
//!     unproven; there `host.docker.internal` is the path that is known to work.
//!   - **At the advertised port, by the engine's name for this machine.** When the advertised host is this machine's loopback
//!     (names off: `http://127.0.0.1:4566`; names on and the machine not set up: a name on `127.0.0.1`), doze's front listens
//!     at that port on `127.0.0.1`, where `host.docker.internal` leads: `http://host.docker.internal:4566`, a port that stays.
//!   - **Else at the port the gateway listens on** (`None`), as standalone.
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

/// Which engine a container runs on, for whether it reaches a `.doze` name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Names<'a> {
    /// The engine doze handed, which reaches the name it handed (`aws.shop.doze`).
    Handed(&'a str),
    /// doze's engine, found rather than handed (an older doze): it reaches any `.doze` name.
    Found,
    /// Any other engine: not given a `.doze` name.
    Not,
}

/// The URL a container reaches the gateway at, from the advertised one (`--advertise`), the engine's name for this machine
/// (`host`: `host.docker.internal`) and what the advertised host resolves to here; `None`: at the port the gateway listens on.
#[must_use]
pub(crate) fn gateway_url(
    advertised: &str,
    names: Names<'_>,
    host: &str,
    addrs: &[IpAddr],
) -> Option<String> {
    let (name, port) = authority(advertised)?;
    if !addrs.is_empty() && addrs.iter().all(IpAddr::is_loopback) {
        return Some(format!("http://{host}:{port}"));
    }
    let carried = match names {
        Names::Handed(handed) => by_name(advertised, handed).is_some(),
        Names::Found => name.trim_end_matches('.').ends_with(".doze"),
        Names::Not => false,
    };
    (carried && reachable(addrs)).then(|| advertised.trim_end_matches('/').to_owned())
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

    #[test]
    fn a_container_reaches_the_gateway_by_name_only_on_dozes_engine_and_at_a_loopback_advertised_port_anywhere()
     {
        let ip = |s: &str| s.parse::<IpAddr>().unwrap();
        let (own, lo) = ([ip("198.19.0.7")], [ip("127.0.0.1")]);
        let named = "http://cloud.shop.doze:4566";
        let hdi = "host.docker.internal";
        let url = |a: &str, n: Names<'_>, addrs: &[IpAddr]| gateway_url(a, n, hdi, addrs);
        // Names on and set up: by name on doze's engine, handed or found; other engines at the bound port.
        assert_eq!(
            url(named, Names::Handed("cloud.shop.doze"), &own).as_deref(),
            Some(named)
        );
        assert_eq!(
            url(named, Names::Found, &own).as_deref(),
            Some(named),
            "an older doze hands none"
        );
        assert_eq!(
            url("http://cloud.shop.doze.:4566/", Names::Found, &own).as_deref(),
            Some("http://cloud.shop.doze.:4566")
        );
        assert_eq!(
            url(named, Names::Not, &own),
            None,
            "Colima, Docker Desktop, OrbStack, Podman"
        );
        assert_eq!(
            url(named, Names::Handed("aws.other.doze"), &own),
            None,
            "not the name doze handed"
        );
        assert_eq!(
            url("http://cloud.example.com:4566", Names::Found, &own),
            None,
            "not a .doze name"
        );
        assert_eq!(
            url(named, Names::Found, &[]),
            None,
            "it does not resolve here"
        );
        // Names on, machine not set up (the name is on loopback), and names off: doze's front at the advertised port.
        let at_front = Some("http://host.docker.internal:4566".to_owned());
        assert_eq!(url(named, Names::Found, &lo), at_front);
        assert_eq!(
            url("http://127.0.0.1:4566", Names::Not, &lo),
            at_front,
            "names off"
        );
        assert_eq!(
            url(
                "http://localhost:4566",
                Names::Not,
                &[ip("::1"), ip("127.0.0.1")]
            ),
            at_front
        );
        assert_eq!(
            gateway_url("http://127.0.0.1:4566", Names::Not, "127.0.0.1", &lo).as_deref(),
            Some("http://127.0.0.1:4566"),
            "a container on this machine's network"
        );
        // Nothing advertised (standalone), or what cannot be looked up: the bound port.
        assert_eq!(url("", Names::Found, &own), None);
        assert_eq!(
            url("https://cloud.shop.doze:4566", Names::Found, &own),
            None
        );
        assert_eq!(
            url("http://cloud.shop.doze", Names::Found, &own),
            None,
            "no port"
        );
    }
}
