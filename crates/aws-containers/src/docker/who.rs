//! Which engine answered, and how its containers reach this machine.

use std::path::Path;

use serde_json::Value;

use crate::api::{About, HostRoute, Kind};

pub(super) fn text<'a>(v: &'a Value, path: &[&str]) -> &'a str {
    let mut at = v;
    for k in path {
        at = at.get(*k).unwrap_or(&Value::Null);
    }
    at.as_str().unwrap_or_default()
}

/// Which engine answered, and how its containers reach this machine.
pub(crate) fn about(socket: &Path, version: &Value, info: &Value) -> About {
    let kind = kind_of(socket, version, info);
    let rootless = info
        .get("SecurityOptions")
        .and_then(Value::as_array)
        .is_some_and(|o| o.iter().any(|s| s.as_str() == Some("name=rootless")));
    About {
        kind,
        version: text(version, &["Version"]).to_owned(),
        api_version: text(version, &["ApiVersion"]).to_owned(),
        os: text(version, &["Os"]).to_owned(),
        arch: text(version, &["Arch"]).to_owned(),
        socket: socket.to_path_buf(),
        route: route(
            kind,
            text(info, &["OperatingSystem"]),
            rootless,
            cfg!(target_os = "linux"),
        ),
    }
}

fn kind_of(socket: &Path, version: &Value, info: &Value) -> Kind {
    let path = socket.to_string_lossy();
    let platform = text(version, &["Platform", "Name"]);
    let os = text(info, &["OperatingSystem"]);
    let podman = version
        .get("Components")
        .and_then(Value::as_array)
        .is_some_and(|c| c.iter().any(|x| text(x, &["Name"]).contains("Podman")));
    if platform.contains("Doze Containers") || os.starts_with("Doze Containers") {
        Kind::DozeContainers
    } else if podman {
        Kind::Podman
    } else if os == "Docker Desktop" || platform.starts_with("Docker Desktop") {
        Kind::DockerDesktop
    } else if os.contains("OrbStack") || path.contains("/.orbstack/") {
        Kind::OrbStack
    } else if path.contains("/.colima/") {
        Kind::Colima
    } else {
        Kind::Docker
    }
}

/// How a container reaches a listener on this machine's `127.0.0.1`.
///
/// - An engine in a VM (macOS; Docker Desktop on Linux) carries `host.docker.internal` to this machine; Podman's name is
///   `host.containers.internal`.
/// - An engine that runs containers on this Linux machine itself: the container joins this machine's network, so
///   `127.0.0.1` is the same address inside and out, and nothing has to listen on a bridge or LAN address.
/// - Rootless Docker keeps its containers in a network namespace of its own, where neither works.
pub(crate) fn route(kind: Kind, os: &str, rootless: bool, linux: bool) -> HostRoute {
    let in_vm = !linux || kind == Kind::DockerDesktop || os == "Docker Desktop";
    if in_vm {
        let name = if kind == Kind::Podman {
            "host.containers.internal"
        } else {
            "host.docker.internal"
        };
        return HostRoute::Name(name.to_owned());
    }
    if rootless && kind != Kind::Podman {
        return HostRoute::Unreachable(
            "rootless Docker runs containers in a network namespace of its own, which cannot reach this machine's 127.0.0.1; use Docker as root, Podman, or doze-containers".to_owned(),
        );
    }
    HostRoute::HostNetwork
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn the_route_to_this_machine_depends_on_where_the_engine_runs() {
        let name = |n: &str| HostRoute::Name(n.to_owned());
        assert_eq!(
            route(Kind::Colima, "Ubuntu", false, false),
            name("host.docker.internal")
        );
        assert_eq!(
            route(Kind::Podman, "fedora", false, false),
            name("host.containers.internal")
        );
        assert_eq!(
            route(Kind::Docker, "Ubuntu 24.04", false, true),
            HostRoute::HostNetwork
        );
        assert_eq!(
            route(Kind::Podman, "fedora", true, true),
            HostRoute::HostNetwork
        );
        assert_eq!(
            route(Kind::DockerDesktop, "Docker Desktop", false, true),
            name("host.docker.internal")
        );
        assert!(matches!(
            route(Kind::Docker, "Ubuntu", true, true),
            HostRoute::Unreachable(_)
        ));
    }

    #[test]
    fn the_engine_is_told_by_what_it_says_and_where_it_is() {
        let v = |p: &str| json!({"Platform": {"Name": p}, "Components": []});
        let colima = Path::new("/h/.colima/default/docker.sock");
        assert_eq!(
            kind_of(colima, &v("Docker Engine - Community"), &json!({})),
            Kind::Colima
        );
        assert_eq!(
            kind_of(colima, &v("Doze Containers"), &json!({})),
            Kind::DozeContainers
        );
        let podman = json!({"Components": [{"Name": "Podman Engine"}]});
        assert_eq!(
            kind_of(Path::new("/run/podman/podman.sock"), &podman, &json!({})),
            Kind::Podman
        );
        let desktop = json!({"OperatingSystem": "Docker Desktop"});
        assert_eq!(
            kind_of(Path::new("/var/run/docker.sock"), &v(""), &desktop),
            Kind::DockerDesktop
        );
    }
}
