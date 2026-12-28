//! What a start that cannot go ahead says: who is in the way, and the commands that get past it.

use std::net::SocketAddr;
use std::path::Path;

use crate::called::{Where, command};
use crate::env::Shell;

/// The data directory is held by another process: most often a doze-cloud already running here, which is named.
pub(crate) fn data_dir_held(dir: &Path) -> String {
    let cwd = std::env::current_dir().unwrap_or_default();
    let shown = crate::config::display_path(dir, &cwd);
    match crate::instance::read(dir) {
        Some(other) => format!(
            "doze-cloud is already running on {shown} (pid {}, {}).\n\n  \
             Use it:            {}\n  \
             Or stop it:        kill {}\n  \
             Or run a second:   {}",
            other.pid,
            other.public_endpoint(),
            Shell::pick(None).hint(Where::Here, other.public_endpoint()),
            other.pid,
            command("--data-dir <another directory> --listen 127.0.0.1:0")
        ),
        None => format!(
            "another process holds the data directory {shown}.\n\n  \
             Run with another:  {}",
            command("--data-dir <another directory>")
        ),
    }
}

/// The data folder is on a disk that is not there.
pub(crate) fn no_disk(data: &Path, disk: &Path) -> String {
    format!(
        "the data folder is {}, and {} is not there: is the disk connected?\n\n  \
         Nothing was made in its place, and nothing on it is lost. Connect it and start again.\n  \
         It is no disk:     mkdir {}\n  \
         Run with another:  {}",
        data.display(),
        disk.display(),
        disk.display(),
        command("--data-dir <another directory>")
    )
}

/// The address is taken: by a doze-cloud (asked over `/_doze/health`), by a program `lsof` can name, or by something.
pub(crate) fn port_taken(addr: SocketAddr) -> String {
    let other = crate::locate::listening_at(addr);
    let who = match &other {
        Some(other) => format!(
            "another doze-cloud (pid {}, data {})",
            other.pid, other.data_dir
        ),
        None => crate::probe::port_owner(addr.port()).map_or_else(
            || "another program".to_owned(),
            |(pid, cmd)| format!("{cmd} (pid {pid})"),
        ),
    };
    let mut said = format!("doze-cloud cannot listen on {addr}: it is taken by {who}.\n");
    if let Some(other) = &other {
        said.push_str(&format!(
            "\n  Use that one:      {}",
            Shell::pick(None).hint(Where::Here, other.public_endpoint())
        ));
    }
    said.push_str(&format!(
        "\n  Another port:      {}\n  Any free port:     {}",
        command(&format!("--listen {}", another(addr))),
        command(&format!("--listen {}", SocketAddr::new(addr.ip(), 0)))
    ));
    said
}

/// An address to offer instead: a hundred ports on, not the next one, which is where the console goes.
fn another(addr: SocketAddr) -> SocketAddr {
    let port = addr.port();
    let on = port.checked_add(100).or_else(|| port.checked_sub(100));
    SocketAddr::new(addr.ip(), on.unwrap_or(0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_port_offered_is_not_the_consoles() {
        let at = |s: &str| another(s.parse().unwrap()).to_string();
        assert_eq!(at("127.0.0.1:4566"), "127.0.0.1:4666");
        assert_eq!(at("[::1]:65535"), "[::1]:65435");
    }
}
