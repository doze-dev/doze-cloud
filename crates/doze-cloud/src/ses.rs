//! SES on the gateway and the bus: its two APIs sign alike (`ses`), so the gateway tries v2's REST routes first and gives v1 the
//! rest (its Query form posts to `/`); the bus knows them as `ses` and `sesv2`. Its settings (`--ses-*`) are read here.

use std::sync::Arc;

use aws_gateway::Gateway;
use aws_gateway::held::Held;
use aws_peers::Peers;
use aws_wire::service::Service;
use doze_runtime::Ctx;

use crate::config::Config;
use crate::wire::On;

/// The environment variable the relay's password is read from (it is no setting: `config print` never shows it).
pub(crate) const PASSWORD_VAR: &str = "DOZE_CLOUD_AWS_SES_RELAY_PASSWORD";

/// Both APIs on the gateway and the bus; answers the one that answers for SES's data.
pub(crate) fn wire(
    gateway: Gateway,
    on: &On<'_>,
    peers: &Arc<Peers>,
    ctx: &Arc<Ctx>,
    (cfg, held): (&Config, &Arc<Held>),
) -> (Gateway, Arc<dyn Service>) {
    let settings = aws_ses::Settings {
        pools: Some(pools(held)),
        ..settings(cfg)
    };
    let (v1, v2) = aws_ses::services(ctx, Some(peers.clone()), settings);
    let (v1, v2): (Arc<dyn Service>, Arc<dyn Service>) = (Arc::new(v1), Arc::new(v2));
    peers.register_as("sesv2", Arc::clone(&v2));
    peers.register_as("ses", Arc::clone(&v1));
    // v2 first: the gateway takes the first REST router that matches, and v1 has none.
    let gateway = gateway
        .with(on.wrap("ses", v2))
        .with(on.wrap("ses", Arc::clone(&v1)));
    (gateway, v1)
}

/// The dedicated IP pools SES's configuration sets may name: the ones the gateway holds.
fn pools(held: &Arc<Held>) -> aws_ses::Pools {
    let held = Arc::clone(held);
    aws_ses::Pools::new(move |account, region, name| {
        let held = Arc::clone(&held);
        Box::pin(async move {
            // What cannot be read refuses nothing.
            held.kept().await.map_or(true, |all| {
                all.iter().any(|k| {
                    k.account == account
                        && k.region == region
                        && k.family == "DedicatedIpPool"
                        && k.name == name
                })
            })
        })
    })
}

/// SES's settings from doze-cloud's.
pub(crate) fn settings(cfg: &Config) -> aws_ses::Settings {
    let mb = cfg.count("ses-max-mb").max(1);
    aws_ses::Settings {
        sandbox: cfg.switch("ses-sandbox"),
        max_messages: usize::try_from(cfg.count("ses-max-messages"))
            .unwrap_or(usize::MAX)
            .max(1),
        max_bytes: mb.saturating_mul(1024 * 1024),
        relay: relay(cfg),
        console: console_url(cfg),
        set_in: Some(cfg.text("doze-hcl").trim().to_owned()).filter(|f| !f.is_empty()),
        pools: None,
    }
}

fn relay(cfg: &Config) -> Option<aws_ses::Relay> {
    let host = cfg.text("ses-relay-host").trim().to_owned();
    if host.is_empty() {
        return None;
    }
    let security = match cfg.text("ses-relay-tls").as_str() {
        "tls" => aws_ses::Security::Tls,
        "none" => aws_ses::Security::None,
        _ => aws_ses::Security::StartTls,
    };
    let username = Some(cfg.text("ses-relay-username").trim().to_owned()).filter(|u| !u.is_empty());
    let file = cfg.text("ses-relay-password-file");
    let (password, password_from) = if file.trim().is_empty() {
        (
            std::env::var(crate::former::variable(PASSWORD_VAR))
                .ok()
                .filter(|p| !p.is_empty()),
            None,
        )
    } else {
        let path = std::path::PathBuf::from(file.trim());
        let read = std::fs::read_to_string(&path).ok();
        let first = read.and_then(|t| t.lines().next().map(str::to_owned));
        if first.is_none() {
            tracing::warn!(
                "ses: the relay's password file {} could not be read",
                path.display()
            );
        }
        (first, Some(path))
    };
    if username.is_some() && password.is_none() {
        tracing::warn!(
            "ses: the relay has a username and no password (set {PASSWORD_VAR} or --ses-relay-password-file)"
        );
    }
    let port = u16::try_from(cfg.count("ses-relay-port")).unwrap_or(587);
    let allow = cfg
        .list("ses-relay-allow")
        .into_iter()
        .filter(|a| !a.trim().is_empty())
        .collect::<Vec<_>>();
    if allow.is_empty() {
        tracing::warn!(
            "ses: the relay to {host}:{port} has an empty allowlist (--ses-relay-allow): no copy will be sent"
        );
    }
    Some(aws_ses::Relay {
        host,
        port,
        security,
        username,
        password,
        allow,
        password_from,
    })
}

/// The console's address, for the link in each send's log line, when it is known before it listens.
fn console_url(cfg: &Config) -> Option<String> {
    let advertised = cfg
        .text("advertise-console")
        .trim()
        .trim_end_matches('/')
        .to_owned();
    if !advertised.is_empty() {
        return Some(advertised);
    }
    match cfg.text("console").trim() {
        "off" | "false" | "" => None,
        "on" | "true" => {
            let listen = cfg.text("listen");
            let port: u16 = listen
                .rsplit(':')
                .next()?
                .parse()
                .ok()
                .filter(|p| *p != 0)?;
            Some(format!("http://127.0.0.1:{}", port.checked_add(1)?))
        }
        addr => Some(format!("http://{addr}")),
    }
}
