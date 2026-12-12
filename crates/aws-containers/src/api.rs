//! The engine interface the services see: what a container engine is asked to do, whichever engine it is. The Docker Engine
//! API (`docker.rs`) is its one implementation; another control API (containerd's, Apple's) would be a second one, and the
//! services would not change.

use std::collections::BTreeMap;
use std::fmt;
use std::future::Future;
use std::path::PathBuf;
use std::pin::Pin;

use bytes::Bytes;

/// What an engine call returns.
pub type Fut<'a, T> = Pin<Box<dyn Future<Output = Result<T, Error>> + Send + 'a>>;

/// An engine call that failed: the engine's status and message, or status 0 when the engine was not reached.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Error {
    /// The HTTP status the engine answered with; 0 when there was no answer.
    pub status: u16,
    /// What the engine said, or what went wrong on the way.
    pub message: String,
}

impl Error {
    /// An error with no answer from the engine (a connection that failed, a reply that could not be read).
    #[must_use]
    pub fn transport(message: impl Into<String>) -> Self {
        Self {
            status: 0,
            message: message.into(),
        }
    }

    /// The engine said the thing is not there.
    #[must_use]
    pub fn is_not_found(&self) -> bool {
        self.status == 404
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.status == 0 {
            f.write_str(&self.message)
        } else {
            write!(f, "{} (the engine answered {})", self.message, self.status)
        }
    }
}

impl std::error::Error for Error {}

/// Which engine answered, as far as it can be told (by its socket's path and what it says of itself).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// doze's own engine.
    DozeContainers,
    /// Docker Desktop.
    DockerDesktop,
    /// Colima.
    Colima,
    /// OrbStack.
    OrbStack,
    /// Podman, through its Docker-compatible socket.
    Podman,
    /// Any other engine that speaks the Docker Engine API (Docker Engine on Linux, Rancher Desktop...).
    Docker,
}

impl Kind {
    /// Its name, as a person knows it.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::DozeContainers => "doze-containers",
            Self::DockerDesktop => "Docker Desktop",
            Self::Colima => "Colima",
            Self::OrbStack => "OrbStack",
            Self::Podman => "Podman",
            Self::Docker => "Docker Engine",
        }
    }
}

/// How a container reaches a listener on this machine's loopback address.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HostRoute {
    /// By this name (`host.docker.internal`): the engine runs in a VM and carries the name to this machine.
    Name(String),
    /// The container shares this machine's network (Linux): `127.0.0.1` is this machine's.
    HostNetwork,
    /// It cannot, and why.
    Unreachable(String),
}

/// The engine that was found.
#[derive(Clone, Debug)]
pub struct About {
    /// Which engine.
    pub kind: Kind,
    /// Its version (`29.5.2`).
    pub version: String,
    /// The Docker Engine API version it speaks (`1.54`).
    pub api_version: String,
    /// The OS its containers run on (`linux`) and the architecture (`arm64`).
    pub os: String,
    /// Its architecture, as the engine names it (`arm64`, `x86_64`).
    pub arch: String,
    /// The socket it answered on.
    pub socket: PathBuf,
    /// How its containers reach this machine.
    pub route: HostRoute,
}

impl About {
    /// The host a container uses for a listener on this machine's `127.0.0.1`; `Err` with why when it cannot.
    ///
    /// # Errors
    /// The engine's containers cannot reach this machine's loopback address (rootless Docker on Linux).
    pub fn host(&self) -> Result<&str, &str> {
        match &self.route {
            HostRoute::Name(n) => Ok(n),
            HostRoute::HostNetwork => Ok("127.0.0.1"),
            HostRoute::Unreachable(why) => Err(why),
        }
    }

    /// `Colima (Docker 29.5.2, API 1.54) at /Users/me/.colima/default/docker.sock`.
    #[must_use]
    pub fn describe(&self) -> String {
        format!(
            "{} ({}, API {}) at {}",
            self.kind.name(),
            self.version,
            self.api_version,
            self.socket.display()
        )
    }
}

/// An image the engine has.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ImageInfo {
    /// Its id (`sha256:...`).
    pub id: String,
    /// Its OS and architecture (`linux`, `arm64`).
    pub os: String,
    /// Its architecture (`arm64`, `amd64`).
    pub arch: String,
}

/// Credentials for a registry, sent with a pull.
#[derive(Clone, Debug, Default)]
pub struct Auth {
    /// The login.
    pub username: String,
    /// The password or token.
    pub password: String,
    /// The registry (`public.ecr.aws`).
    pub server: String,
}

/// A container to create.
#[derive(Clone, Debug, Default)]
pub struct Create {
    /// Its name (`None`: the engine picks one).
    pub name: Option<String>,
    /// The image reference.
    pub image: String,
    /// `linux/arm64`, `linux/amd64`; `None` for the engine's own.
    pub platform: Option<String>,
    /// `KEY=value` lines.
    pub env: Vec<String>,
    /// Its labels (the owner label among them).
    pub labels: BTreeMap<String, String>,
    /// Replaces the image's entry point.
    pub entrypoint: Option<Vec<String>>,
    /// Replaces the image's command.
    pub cmd: Option<Vec<String>>,
    /// Replaces the image's working directory.
    pub working_dir: Option<String>,
    /// The most memory it may use, in bytes (swap included).
    pub memory_bytes: Option<i64>,
    /// Shares this machine's network (Linux; see [`HostRoute::HostNetwork`]).
    pub host_network: bool,
}

/// A container as the engine describes it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Inspect {
    /// Its id.
    pub id: String,
    /// Whether it runs.
    pub running: bool,
    /// How it ended, once it has.
    pub exit_code: Option<i64>,
    /// Its labels.
    pub labels: BTreeMap<String, String>,
}

/// Which of a container's outputs a piece of its log came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Output {
    /// Standard output.
    Stdout,
    /// Standard error.
    Stderr,
}

/// The next piece of a container's output.
pub type Next<'a> = Pin<Box<dyn Future<Output = Option<(Output, Bytes)>> + Send + 'a>>;

/// Something that yields a container's output as it comes.
pub trait Source: Send {
    /// The next piece; `None` at the end.
    fn next(&mut self) -> Next<'_>;
}

/// A container's output, followed until it ends.
pub struct LogStream(pub Box<dyn Source>);

impl fmt::Debug for LogStream {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("LogStream")
    }
}

impl LogStream {
    /// The next piece of output; `None` once the container has ended and all of it was read.
    pub async fn next(&mut self) -> Option<(Output, Bytes)> {
        self.0.next().await
    }
}

/// A container engine.
pub trait Engine: Send + Sync + fmt::Debug {
    /// Which engine this is and how its containers reach this machine.
    fn about(&self) -> &About;
    /// The image of exactly this reference, if the engine has it.
    fn image(&self, reference: &str) -> Fut<'_, Option<ImageInfo>>;
    /// Pulls an image, for `platform` when given, with credentials when given.
    fn pull(&self, reference: &str, platform: Option<&str>, auth: Option<&Auth>) -> Fut<'_, ()>;
    /// Creates a container; its id.
    fn create(&self, spec: &Create) -> Fut<'_, String>;
    /// Starts a created container.
    fn start(&self, id: &str) -> Fut<'_, ()>;
    /// Stops a container, killing it after `grace_secs`.
    fn stop(&self, id: &str, grace_secs: u32) -> Fut<'_, ()>;
    /// Removes a container, running or not (one already gone is not an error).
    fn remove(&self, id: &str) -> Fut<'_, ()>;
    /// Follows a container's output from its start.
    fn logs(&self, id: &str) -> Fut<'_, LogStream>;
    /// Waits for a container to end; its exit code.
    fn wait(&self, id: &str) -> Fut<'_, i64>;
    /// Describes a container; `None` when it is not there.
    fn inspect(&self, id: &str) -> Fut<'_, Option<Inspect>>;
    /// The ids of every container, running or not, carrying all of these labels.
    fn list(&self, labels: &BTreeMap<String, String>) -> Fut<'_, Vec<String>>;
    /// Creates a network; its id.
    fn network_create(&self, name: &str, labels: &BTreeMap<String, String>) -> Fut<'_, String>;
    /// Connects a container to a network, under these extra names.
    fn network_connect(&self, network: &str, id: &str, aliases: &[String]) -> Fut<'_, ()>;
    /// Removes a network.
    fn network_remove(&self, network: &str) -> Fut<'_, ()>;
}
