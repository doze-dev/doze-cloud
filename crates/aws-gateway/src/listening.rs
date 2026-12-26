//! Where the gateway listens: the address it was given and, when it is to answer for `localhost`, the same port on `[::1]`.
//!
//! `localhost` is both 127.0.0.1 and `[::1]`, and which one a client tries first is its own choice. The second address is this
//! machine's loopback, so nobody new can reach the server by it, and no wider one is ever added. (doze-broker does the same.)

use std::io;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};

use tokio::net::TcpListener;

/// How often a port the system chose is given back for another, because `[::1]` has it taken.
const TRIES: usize = 8;

/// The sockets of a gateway.
#[derive(Debug)]
pub(crate) struct Doors {
    /// The address that was asked for.
    pub(crate) addr: SocketAddr,
    /// Its listener, and the one on `[::1]` when there is one.
    pub(crate) listeners: Vec<TcpListener>,
    /// Whether `localhost` leads here and to no other program.
    pub(crate) on_localhost: bool,
}

/// Binds `listen`, and with `on_localhost` `[::1]` beside it where that is a part of `localhost` the address leaves out.
///
/// # Errors
/// The address that was asked for cannot be bound. `[::1]` that cannot is only said in the log.
pub(crate) async fn bind(listen: SocketAddr, on_localhost: bool) -> io::Result<Doors> {
    let mut tries = if listen.port() == 0 { TRIES } else { 1 };
    loop {
        tries -= 1;
        let first = TcpListener::bind(listen).await?;
        let addr = first.local_addr()?;
        let mut doors = Doors {
            addr,
            listeners: vec![first],
            on_localhost: on_localhost && leads_to(addr.ip()),
        };
        if !doors.on_localhost || addr.is_ipv6() {
            return Ok(doors);
        }
        let beside = SocketAddr::from((Ipv6Addr::LOCALHOST, addr.port()));
        match TcpListener::bind(beside).await {
            Ok(second) => doors.listeners.push(second),
            // Another number may be free on both. The first listener is dropped, and its port with it.
            Err(e) if e.kind() == io::ErrorKind::AddrInUse && tries > 0 => continue,
            Err(e) if e.kind() == io::ErrorKind::AddrInUse => {
                doors.on_localhost = false;
                tracing::warn!(
                    "another program listens on {beside}, where localhost may lead: use http://127.0.0.1:{}",
                    addr.port()
                );
            }
            // A machine without IPv6: localhost is 127.0.0.1 alone.
            Err(e) => tracing::debug!("not listening on {beside} too: {e}"),
        }
        return Ok(doors);
    }
}

/// Whether `localhost` can lead to a server on `ip`: 127.0.0.1, or every address of the machine.
fn leads_to(ip: IpAddr) -> bool {
    ip == IpAddr::V4(Ipv4Addr::LOCALHOST) || ip.is_unspecified()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(text: &str) -> SocketAddr {
        text.parse().unwrap()
    }

    /// Whether this machine has `[::1]` (a container may not).
    async fn has_ipv6() -> bool {
        TcpListener::bind(at("[::1]:0")).await.is_ok()
    }

    #[tokio::test]
    async fn loopback_is_both_addresses_of_localhost_on_one_port() {
        let doors = bind(at("127.0.0.1:0"), true).await.unwrap();
        assert!(doors.on_localhost);
        if has_ipv6().await {
            let second = doors.listeners[1].local_addr().unwrap();
            assert_eq!(
                second,
                SocketAddr::from((Ipv6Addr::LOCALHOST, doors.addr.port()))
            );
        }
    }

    #[tokio::test]
    async fn nothing_is_added_unless_asked_or_beside_another_address() {
        let doors = bind(at("127.0.0.1:0"), false).await.unwrap();
        assert_eq!((doors.listeners.len(), doors.on_localhost), (1, false));
        if has_ipv6().await {
            let doors = bind(at("[::1]:0"), true).await.unwrap();
            assert_eq!((doors.listeners.len(), doors.on_localhost), (1, false));
        }
    }

    #[tokio::test]
    async fn another_program_on_the_second_address_is_no_failure_and_localhost_is_not_told() {
        let Ok(other) = TcpListener::bind(at("[::1]:0")).await else {
            return;
        };
        let port = other.local_addr().unwrap().port();
        // The port is free on 127.0.0.1 unless another program took it meanwhile.
        let Ok(doors) = bind(SocketAddr::from((Ipv4Addr::LOCALHOST, port)), true).await else {
            return;
        };
        assert_eq!((doors.listeners.len(), doors.on_localhost), (1, false));
    }
}
