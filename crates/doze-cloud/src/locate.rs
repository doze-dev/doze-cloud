//! Finding the running doze-cloud a command means: the one holding the configured data directory (its `instance.json`), else
//! whatever answers `/_doze/health` at the configured address (a server started from another directory, or in a container).

use std::net::{Ipv6Addr, SocketAddr, TcpStream};
use std::time::Duration;

use crate::client::Client;
use crate::config::{Config, Source};
use crate::instance::{self, Instance, endpoint_of};

/// The running doze-cloud for this configuration, if there is one.
pub(crate) fn find(cfg: &Config) -> Option<Instance> {
    instance::running(&cfg.data_dir()).or_else(|| by_health(cfg))
}

/// The running doze-cloud `apply` and `export` mean: [`find`]'s, else the one this shell's AWS tools are pointed at, when nobody
/// said where to look. The commands that remove data do not follow the shell.
pub(crate) fn find_or_told(cfg: &Config) -> Option<Instance> {
    find(cfg).or_else(|| {
        let said = cfg
            .get("listen")
            .is_some_and(|s| s.source != Source::Default);
        let told = std::env::var("AWS_ENDPOINT_URL").ok().filter(|_| !said)?;
        Some(with_keys(health(told.trim_end_matches('/'))?, cfg))
    })
}

/// The doze-cloud that answers at the configured address.
pub(crate) fn by_health(cfg: &Config) -> Option<Instance> {
    let listen: SocketAddr = cfg.text("listen").parse().ok()?;
    if listen.port() == 0 {
        return None;
    }
    Some(with_keys(listening_at(listen)?, cfg))
}

/// The health answer leaves the keys out: under verify they are the configured ones.
fn with_keys(found: Instance, cfg: &Config) -> Instance {
    let verify = found.auth == "verify";
    Instance {
        access_key: verify.then(|| cfg.text("access-key")),
        secret_key: verify.then(|| cfg.text("secret-key")),
        ..found
    }
}

/// The doze-cloud that listens on `listen`, if one answers there. It does not say what people's tools are told, so that is worked out
/// as the server does it: `localhost`, where that leads to it.
pub(crate) fn listening_at(listen: SocketAddr) -> Option<Instance> {
    let found = health(&endpoint_of(listen))?;
    let advertised = crate::localhost::url(listen)
        .filter(|_| no_other_on_localhost(listen.port(), found.pid))
        .unwrap_or_default();
    Some(Instance {
        advertised,
        ..found
    })
}

/// Whether `[::1]`, where `localhost` may lead, is free or the server's too (`pid`), and not another program's.
fn no_other_on_localhost(port: u16, pid: u32) -> bool {
    let beside = SocketAddr::from((Ipv6Addr::LOCALHOST, port));
    TcpStream::connect_timeout(&beside, Duration::from_millis(300)).is_err()
        || health(&format!("http://{beside}")).is_some_and(|i| i.pid == pid)
}

/// What a doze-cloud at `endpoint` says about itself, if one answers there.
pub(crate) fn health(endpoint: &str) -> Option<Instance> {
    let client = Client::new(endpoint, "us-east-1", "test", "test").ok()?;
    let reply = client
        .get("/_doze/health", Duration::from_millis(800))
        .ok()?;
    let value: serde_json::Value = serde_json::from_slice(&reply.body).ok()?;
    (reply.status == 200 && is_ours(value.get("name")))
        .then(|| serde_json::from_value::<Instance>(value).ok())
        .flatten()
        .map(|i| Instance {
            endpoint: endpoint.to_owned(),
            ..i
        })
}

/// Whether the name in a health answer is this program's: `doze-cloud`, or `doze-aws`, which it was through 0.3.16.
fn is_ours(name: Option<&serde_json::Value>) -> bool {
    matches!(
        name.and_then(serde_json::Value::as_str),
        Some("doze-cloud" | "doze-aws")
    )
}

impl Instance {
    /// The keys a client of this instance signs with.
    pub(crate) fn keys(&self) -> (String, String) {
        match (&self.access_key, &self.secret_key) {
            (Some(a), Some(s)) if self.auth == "verify" => (a.clone(), s.clone()),
            _ => ("test".to_owned(), "test".to_owned()),
        }
    }

    /// A client of this instance that calls it by the address people's tools are told, so that what it makes is named as theirs
    /// is (a queue's URL has the address it was made by). It connects to where the instance listens.
    pub(crate) fn client_as_told(&self) -> Result<Client, String> {
        Ok(self.client()?.calling(self.public_endpoint()))
    }

    /// A client of this instance, in its region.
    pub(crate) fn client(&self) -> Result<Client, String> {
        let (access, secret) = self.keys();
        Client::new(&self.endpoint, &self.region, &access, &secret)
    }
}

/// What to tell someone when nothing is running.
pub(crate) fn not_running(cfg: &Config) -> String {
    format!(
        "doze-cloud is not running: nothing holds {} and nothing answers at {}.\n  Start it:  {}",
        crate::config::display_path(
            &cfg.data_dir(),
            &std::env::current_dir().unwrap_or_default()
        ),
        cfg.text("listen"),
        crate::called::command(""),
    )
}
