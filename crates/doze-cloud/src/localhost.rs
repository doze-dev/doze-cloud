//! The address a person's tools are told: by the name `localhost`, or by the number.
//!
//! Some clients put a label in front of the host, which only a name has a place for: Terraform's AWS provider 6 calls
//! `000000000000.<host>` to make a bucket. An SDK given a name does the same with buckets (`photos.localhost`), where one given a
//! number keeps the bucket in the path. So the name serves where the names under it are found, as they are on macOS and on a Linux
//! with systemd-resolved. Where they are not, buckets matter more, and the number is told.

use std::net::{IpAddr, Ipv4Addr, SocketAddr, ToSocketAddrs};
use std::time::Duration;

/// The longest the system is asked for a name under `localhost`. One that knows it answers at once, from this machine.
const ASK_FOR: Duration = Duration::from_millis(300);

/// The URL with `localhost` for a server that listens on `addr`, where that name, and the names under it, lead to it. `None`: the
/// number is told.
pub(crate) fn url(addr: SocketAddr) -> Option<String> {
    by_name(addr).filter(|_| names_under_it_are_found())
}

/// The URL with `localhost`, unless that may lead elsewhere (`addr` is another loopback address, or one of the network).
fn by_name(addr: SocketAddr) -> Option<String> {
    let ip = addr.ip();
    (ip == IpAddr::V4(Ipv4Addr::LOCALHOST) || ip.is_unspecified())
        .then(|| format!("http://localhost:{}", addr.port()))
}

/// Whether a program on this machine finds `<anything>.localhost`, and here. macOS always does.
fn names_under_it_are_found() -> bool {
    if cfg!(target_os = "macos") {
        return true;
    }
    let (tell, told) = std::sync::mpsc::channel();
    // The system's resolver has no time limit of its own to set: the thread is left to end when it does.
    let asked = std::thread::Builder::new()
        .name("localhost".to_owned())
        .spawn(move || {
            let found = ("doze.localhost", 0)
                .to_socket_addrs()
                .is_ok_and(|all| all.into_iter().all(|a| a.ip().is_loopback()));
            // Nobody listens any more: it took too long.
            tell.send(found).ok();
        });
    asked.is_ok() && told.recv_timeout(ASK_FOR).unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn localhost_is_told_only_where_it_leads_here() {
        let told = |s: &str| by_name(s.parse().unwrap());
        for addr in ["127.0.0.1:4566", "0.0.0.0:4566", "[::]:4566"] {
            assert_eq!(told(addr).as_deref(), Some("http://localhost:4566"));
        }
        for addr in ["[::1]:4566", "127.0.0.2:4566", "10.0.0.2:4566"] {
            assert_eq!(told(addr), None, "{addr}");
        }
    }

    /// What is taken for granted there: a Mac finds a bucket under it, and so the name is told.
    #[cfg(target_os = "macos")]
    #[test]
    fn a_mac_finds_names_under_localhost() {
        let found: Vec<_> = ("photos.localhost", 0).to_socket_addrs().unwrap().collect();
        assert!(found.iter().all(|a| a.ip().is_loopback()), "{found:?}");
        assert!(url("127.0.0.1:4566".parse().unwrap()).is_some());
    }
}
