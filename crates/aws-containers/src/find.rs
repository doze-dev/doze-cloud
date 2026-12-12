//! Where the engine is: the socket the user named, then `DOCKER_HOST`, then doze-containers' socket, then the usual sockets of the
//! engines people have. Each default below was checked against that engine's own documentation or a real install; the ones that
//! could not be confirmed are marked so.

use std::fmt;
use std::path::{Path, PathBuf};

/// Where a socket to try came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Origin {
    /// `--containers-socket`, or doze.hcl's `aws { containers { socket } }`.
    Configured,
    /// The engine doze handed the instance (module protocol 2.4): doze's built-in engine.
    Handed,
    /// `DOCKER_HOST`.
    DockerHost,
    /// One of the usual places.
    Default,
}

/// A socket to try.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Candidate {
    /// The socket.
    pub path: PathBuf,
    /// Whose it usually is (`Colima`), or where it was named.
    pub whose: &'static str,
    /// Where it came from.
    pub origin: Origin,
}

/// What finding was given: the configured socket and how to read the environment.
pub struct Lookup<'a> {
    /// `--containers-socket` (or doze.hcl), empty when not set.
    pub configured: &'a str,
    /// The socket of the engine doze handed the instance (`--containers-engine`), empty when it handed none.
    pub handed: &'a str,
    /// Reads an environment variable (`std::env::var`, or a test's table).
    pub env: &'a (dyn Fn(&str) -> Option<String> + Sync),
}

impl fmt::Debug for Lookup<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Lookup")
            .field("configured", &self.configured)
            .field("handed", &self.handed)
            .finish_non_exhaustive()
    }
}

/// The sockets to try, in order. A socket the user named (the flag, doze.hcl, `DOCKER_HOST`) is the only one tried: the user's
/// choice wins, and an engine they did not pick is never used behind their back.
///
/// Inside doze, the engine doze handed the instance comes after the socket the user named in the block and before everything
/// else, and is also the only one tried: doze stops and removes the instance's containers on that engine alone, so a container
/// started on another one behind doze's back would outlive its stack.
///
/// # Errors
/// The named address is not a Unix socket (`tcp://`, `npipe://`, `ssh://`).
pub fn candidates(l: &Lookup<'_>) -> Result<Vec<Candidate>, String> {
    if !l.configured.trim().is_empty() {
        let path = unix_path(l.configured.trim(), "--containers-socket")?;
        return Ok(vec![Candidate {
            path,
            whose: "--containers-socket",
            origin: Origin::Configured,
        }]);
    }
    if !l.handed.trim().is_empty() {
        let path = unix_path(l.handed.trim(), "doze's built-in engine")?;
        return Ok(vec![Candidate {
            path,
            whose: HANDED,
            origin: Origin::Handed,
        }]);
    }
    if let Some(host) = (l.env)("DOCKER_HOST").filter(|h| !h.trim().is_empty()) {
        let path = unix_path(host.trim(), "DOCKER_HOST")?;
        return Ok(vec![Candidate {
            path,
            whose: "DOCKER_HOST",
            origin: Origin::DockerHost,
        }]);
    }
    Ok(defaults(l.env))
}

/// How the engine doze hands an instance is named to a person.
pub const HANDED: &str = "doze's built-in engine";

/// `unix:///a/b` or `/a/b` as a path.
fn unix_path(given: &str, what: &str) -> Result<PathBuf, String> {
    if let Some(rest) = given.strip_prefix("unix://") {
        return Ok(PathBuf::from(rest));
    }
    if given.contains("://") {
        return Err(format!(
            "{what} is {given}: doze-cloud speaks to a container engine on a Unix socket only (unix:///path/to/docker.sock)"
        ));
    }
    Ok(PathBuf::from(given))
}

/// The usual sockets of this OS, doze-containers' first.
fn defaults(env: &dyn Fn(&str) -> Option<String>) -> Vec<Candidate> {
    let home = env("HOME").filter(|h| !h.is_empty()).map(PathBuf::from);
    let under_home = |rel: &str| home.as_ref().map(|h| h.join(rel));
    let mut out = Vec::new();
    let mut add = |path: Option<PathBuf>, whose: &'static str| {
        if let Some(path) = path {
            out.push(Candidate {
                path,
                whose,
                origin: Origin::Default,
            });
        }
    };
    if cfg!(target_os = "macos") {
        // doze-containers: `RUN/docker.sock`, RUN being `<home>/containers/run` under doze's home (`DOZE_HOME`, else ~/.doze):
        // doze-containers' ARCHITECTURE.md, "Directories"; on this Mac, ~/.doze/containers/run/docker.sock.
        let doze_home = env("DOZE_HOME")
            .filter(|h| !h.is_empty())
            .map(PathBuf::from)
            .or_else(|| under_home(".doze"));
        add(
            doze_home.map(|h| h.join("containers/run/docker.sock")),
            "doze-containers",
        );
        // Docker Desktop: docs.docker.com, "Permission requirements for Mac".
        add(under_home(".docker/run/docker.sock"), "Docker Desktop");
        // OrbStack: NOT CONFIRMED from its documentation (it documents its `orbstack` context and the /var/run/docker.sock link,
        // which the last entry covers); the path its installs use.
        add(under_home(".orbstack/run/docker.sock"), "OrbStack");
        // Colima: its FAQ ("Docker socket is located at $HOME/.colima/default/docker.sock"), and a real install on this Mac.
        add(under_home(".colima/default/docker.sock"), "Colima");
        // Podman machine: the API socket `podman machine inspect` shows in Podman's documentation, under $TMPDIR (an example
        // there, not a stated rule).
        add(
            env("TMPDIR")
                .filter(|t| !t.is_empty())
                .map(|t| Path::new(&t).join("podman/podman-machine-default-api.sock")),
            "Podman",
        );
        add(Some(PathBuf::from("/var/run/docker.sock")), "Docker");
    } else if cfg!(target_os = "linux") {
        // doze-containers' system install: /run/doze-containers/docker.sock (its PACKAGING.md, the systemd socket unit).
        add(
            Some(PathBuf::from("/run/doze-containers/docker.sock")),
            "doze-containers",
        );
        // Docker Desktop for Linux: a per-user socket (docs.docker.com, "Install Docker Desktop on Linux").
        add(under_home(".docker/desktop/docker.sock"), "Docker Desktop");
        // Docker Engine: dockerd's default (docs.docker.com, the dockerd reference).
        add(Some(PathBuf::from("/var/run/docker.sock")), "Docker Engine");
        // Podman: rootless, then rootful (docs.podman.io, podman-system-service).
        add(
            env("XDG_RUNTIME_DIR")
                .filter(|d| !d.is_empty())
                .map(|d| Path::new(&d).join("podman/podman.sock")),
            "Podman",
        );
        add(Some(PathBuf::from("/run/podman/podman.sock")), "Podman");
    }
    out
}

/// One socket that was tried, and what came of it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Tried {
    /// The socket.
    pub candidate: Candidate,
    /// Why it was not used (`not there`, `connection refused`).
    pub why: String,
}

/// How to get doze's engine, as doze's own install script and CLI say it (doze's `scripts/install.sh`, `doze containers
/// install`).
pub const INSTALL: &str = "curl -fsSL https://raw.githubusercontent.com/doze-dev/doze/main/scripts/install.sh | sh, then doze containers install";

/// No engine could be used.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NoEngine {
    /// Every socket was tried.
    Tried(Vec<Tried>),
    /// The address named is not one this can use.
    Unusable(String),
    /// Windows: Docker Desktop's named pipe is not built yet.
    Windows,
}

impl fmt::Display for NoEngine {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Windows => f.write_str(
                "Container engines are not built in doze-cloud on Windows yet (Docker Desktop's named pipe comes after macOS and Linux).",
            ),
            Self::Unusable(why) => f.write_str(why),
            Self::Tried(tried) => {
                f.write_str("No container engine was found. Tried: ")?;
                let list: Vec<String> = tried
                    .iter()
                    .map(|t| {
                        format!(
                            "{} ({}): {}",
                            t.candidate.path.display(),
                            t.candidate.whose,
                            t.why
                        )
                    })
                    .collect();
                f.write_str(&list.join("; "))?;
                if tried.iter().any(|t| t.candidate.origin == Origin::Handed) {
                    return f.write_str(
                        ". doze handed this instance its built-in engine, which did not answer: see doze containers status, or name another engine's socket with aws { containers { socket = \"...\" } } in doze.hcl.",
                    );
                }
                write!(
                    f,
                    ". Start an engine, name its socket with --containers-socket (under doze: aws {{ containers {{ socket = \"...\" }} }} in doze.hcl) or DOCKER_HOST, or install doze-containers: {INSTALL}."
                )
            }
        }
    }
}

impl std::error::Error for NoEngine {}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::*;

    fn look(configured: &str, vars: &[(&str, &str)]) -> Result<Vec<Candidate>, String> {
        let table: HashMap<String, String> = vars
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect();
        let env = move |k: &str| table.get(k).cloned();
        candidates(&Lookup {
            configured,
            handed: "",
            env: &env,
        })
    }

    #[test]
    fn the_configured_socket_wins_and_is_the_only_one_tried() {
        let got = look(
            "unix:///x/engine.sock",
            &[("DOCKER_HOST", "unix:///y.sock")],
        )
        .unwrap();
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].path, PathBuf::from("/x/engine.sock"));
        assert_eq!(got[0].origin, Origin::Configured);
        let plain = look("/x/plain.sock", &[]).unwrap();
        assert_eq!(plain[0].path, PathBuf::from("/x/plain.sock"));
    }

    #[test]
    fn the_engine_doze_handed_comes_after_the_users_socket_and_alone() {
        let env = |k: &str| (k == "DOCKER_HOST").then(|| "unix:///y.sock".to_owned());
        let look = |configured: &str| {
            candidates(&Lookup {
                configured,
                handed: "unix:///h/containers/run/docker.sock",
                env: &env,
            })
            .unwrap()
        };
        let handed = look("");
        assert_eq!(
            handed.len(),
            1,
            "DOCKER_HOST and the usual sockets are not tried"
        );
        assert_eq!(
            (handed[0].path.as_path(), handed[0].origin, handed[0].whose),
            (
                Path::new("/h/containers/run/docker.sock"),
                Origin::Handed,
                HANDED
            )
        );
        let user = look("/x/colima.sock");
        assert_eq!(
            (user.len(), user[0].origin),
            (1, Origin::Configured),
            "the user's socket wins"
        );
        let text = NoEngine::Tried(vec![Tried {
            candidate: handed[0].clone(),
            why: "connection refused".into(),
        }])
        .to_string();
        assert!(text.contains("doze containers status"), "{text}");
        assert!(!text.contains("install"), "{text}");
    }

    #[test]
    fn docker_host_comes_next_and_a_tcp_address_is_refused_in_words() {
        let got = look("", &[("DOCKER_HOST", "unix:///y.sock"), ("HOME", "/h")]).unwrap();
        assert_eq!((got.len(), got[0].origin), (1, Origin::DockerHost));
        let tcp = look("", &[("DOCKER_HOST", "tcp://10.0.0.2:2375")]).unwrap_err();
        assert!(tcp.contains("Unix socket only"), "{tcp}");
    }

    #[test]
    fn the_defaults_start_with_doze_containers() {
        let got = look(
            "",
            &[("HOME", "/h"), ("TMPDIR", "/t"), ("XDG_RUNTIME_DIR", "/r")],
        )
        .unwrap();
        assert!(got.iter().all(|c| c.origin == Origin::Default));
        assert_eq!(got.first().map(|c| c.whose), Some("doze-containers"));
        if cfg!(target_os = "macos") {
            let paths: Vec<_> = got.iter().map(|c| c.path.display().to_string()).collect();
            assert_eq!(
                paths,
                [
                    "/h/.doze/containers/run/docker.sock",
                    "/h/.docker/run/docker.sock",
                    "/h/.orbstack/run/docker.sock",
                    "/h/.colima/default/docker.sock",
                    "/t/podman/podman-machine-default-api.sock",
                    "/var/run/docker.sock",
                ]
            );
            let moved = look("", &[("HOME", "/h"), ("DOZE_HOME", "/d")]).unwrap();
            assert_eq!(
                moved[0].path,
                PathBuf::from("/d/containers/run/docker.sock")
            );
        }
        if cfg!(target_os = "linux") {
            assert_eq!(
                got[0].path,
                PathBuf::from("/run/doze-containers/docker.sock")
            );
            assert!(
                got.iter()
                    .any(|c| c.path == Path::new("/r/podman/podman.sock"))
            );
        }
    }

    #[test]
    fn no_engine_says_what_was_tried_and_how_to_install_one() {
        let e = NoEngine::Tried(vec![Tried {
            candidate: Candidate {
                path: PathBuf::from("/h/.colima/default/docker.sock"),
                whose: "Colima",
                origin: Origin::Default,
            },
            why: "not there".into(),
        }]);
        let text = e.to_string();
        assert!(
            text.contains("/h/.colima/default/docker.sock (Colima): not there"),
            "{text}"
        );
        assert!(text.contains("doze containers install"), "{text}");
        assert!(
            NoEngine::Windows
                .to_string()
                .contains("not built in doze-cloud on Windows yet")
        );
    }
}
