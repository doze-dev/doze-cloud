//! `doze-cloud aws doctor`: what could get in the way of the configured doze-cloud, one verdict a line, and the command that fixes each.
//! Unprivileged and read-only (the one write is a probe file in the data directory, removed at once). It exits non-zero when a
//! check fails, so a script can gate on it.

use std::net::{SocketAddr, TcpListener};
use std::path::Path;

use crate::called::{Where, command};
use crate::config::{Config, Source, display_path};
use crate::instance::{Instance, endpoint_of};
use crate::style::{Stream, Style, Verdict, pad};

/// One check's finding.
#[derive(Debug)]
pub(crate) struct Check {
    pub(crate) verdict: Verdict,
    pub(crate) name: &'static str,
    pub(crate) detail: String,
    pub(crate) fix: Option<String>,
}

fn check(verdict: Verdict, name: &'static str, detail: String, fix: Option<String>) -> Check {
    Check {
        verdict,
        name,
        detail,
        fix,
    }
}

/// Runs the command; the exit code.
pub(crate) fn run(cfg: &Config) -> i32 {
    let running = crate::locate::find(cfg);
    let env: Vec<(String, String)> = std::env::vars().collect();
    let mut checks = vec![running_check(cfg, running.as_ref())];
    checks.push(port_check(cfg, running.as_ref()));
    checks.push(data_check(cfg, running.as_ref()));
    checks.extend(disk_check(&cfg.data_dir()));
    checks.extend(kept_check(&cfg.data_dir(), cfg.count("data-warn-gb")));
    checks.extend(shell_checks(&env, running.as_ref()));
    print(&checks, cfg, Style::of(Stream::Out));
    i32::from(checks.iter().any(|c| c.verdict == Verdict::Fail))
}

fn print(checks: &[Check], cfg: &Config, s: Style) {
    println!(
        "\n  {} {}",
        s.bold("doze-cloud aws doctor"),
        s.dim(crate::VERSION)
    );
    if let Some(f) = &cfg.file {
        println!("  {}", s.dim(&format!("config: {}", f.display())));
    }
    println!();
    for c in checks {
        println!(
            "    {}  {}  {}",
            s.mark(c.verdict),
            pad(c.name, 9),
            c.detail
        );
        if let Some(fix) = &c.fix {
            println!("        {}  {}", pad("", 9), s.cyan(fix));
        }
    }
    let bad = checks.iter().filter(|c| c.verdict != Verdict::Ok).count();
    match bad {
        0 => println!("\n  {}\n", s.green("Everything is in order.")),
        1 => println!("\n  One thing to look at.\n"),
        n => println!("\n  {n} things to look at.\n"),
    }
}

/// The flags this was given that a server started for it needs too.
fn given(cfg: &Config) -> String {
    ["listen", "data-dir"]
        .iter()
        .filter_map(|key| cfg.get(key))
        .filter(|s| s.source == Source::Flag)
        .map(|s| {
            format!(
                "--{} {}",
                s.key.name,
                crate::called::quote(&s.value.concat())
            )
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn running_check(cfg: &Config, running: Option<&Instance>) -> Check {
    let Some(i) = running else {
        return check(
            Verdict::Warn,
            "running",
            "no doze-cloud is running for this directory".into(),
            Some(command(&given(cfg))),
        );
    };
    if crate::locate::health(&i.endpoint).is_none() {
        let detail = format!(
            "pid {} holds the data directory but does not answer at {}",
            i.pid, i.endpoint
        );
        return check(
            Verdict::Fail,
            "running",
            detail,
            Some(format!(
                "kill {}   # then start it again: {}",
                i.pid,
                command(&given(cfg))
            )),
        );
    }
    let detail = format!(
        "pid {} at {}, {} services in {}",
        i.pid,
        i.public_endpoint(),
        i.services.len(),
        i.region
    );
    check(Verdict::Ok, "running", detail, None)
}

fn port_check(cfg: &Config, running: Option<&Instance>) -> Check {
    let text = cfg.text("listen");
    let Ok(addr) = text.parse::<SocketAddr>() else {
        return check(
            Verdict::Fail,
            "port",
            format!("{text} is not an address"),
            None,
        );
    };
    if addr.port() == 0 {
        return check(
            Verdict::Ok,
            "port",
            "any free port (--listen with port 0)".into(),
            None,
        );
    }
    match running {
        Some(i) if i.endpoint == endpoint_of(addr) => {
            return check(
                Verdict::Ok,
                "port",
                format!("{addr} is this doze-cloud"),
                None,
            );
        }
        Some(i) => {
            let detail = format!(
                "this doze-cloud is on {} (the configured {addr} is not used)",
                i.endpoint
            );
            return check(Verdict::Ok, "port", detail, None);
        }
        None => {}
    }
    if TcpListener::bind(addr).is_ok() {
        return check(Verdict::Ok, "port", format!("{addr} is free"), None);
    }
    if let Some(other) = crate::locate::health(&endpoint_of(addr)) {
        let detail = format!(
            "{addr} is another doze-cloud (pid {}, data {})",
            other.pid, other.data_dir
        );
        return check(
            Verdict::Warn,
            "port",
            detail,
            Some(command("--listen 127.0.0.1:0   # or use that one")),
        );
    }
    let who = crate::probe::port_owner(addr.port()).map_or_else(
        || "another program".to_owned(),
        |(pid, cmd)| format!("{cmd} (pid {pid})"),
    );
    let fix = command(&format!("--listen 127.0.0.1:0   # or stop {who}"));
    check(
        Verdict::Fail,
        "port",
        format!("{addr} is taken by {who}"),
        Some(fix),
    )
}

fn data_check(cfg: &Config, running: Option<&Instance>) -> Check {
    let dir = cfg.data_dir();
    let shown = display_path(&dir, &std::env::current_dir().unwrap_or_default());
    if let Some(i) = running.filter(|i| Path::new(&i.data_dir) == dir) {
        return check(
            Verdict::Ok,
            "data",
            format!("{shown}, held by the running doze-cloud (pid {})", i.pid),
            None,
        );
    }
    if crate::instance::held(&dir) {
        let detail = format!("{shown} is held by another process");
        return check(
            Verdict::Fail,
            "data",
            detail,
            Some(command("--data-dir <another directory>")),
        );
    }
    let probe_dir = dir.ancestors().find(|p| p.exists()).unwrap_or(&dir);
    let probe = probe_dir.join(format!(".doze-cloud-probe-{}", std::process::id()));
    match std::fs::write(&probe, b"") {
        Ok(()) => {
            std::fs::remove_file(&probe).ok();
            let state = if dir.exists() {
                "writable"
            } else {
                "will be made"
            };
            check(Verdict::Ok, "data", format!("{shown} ({state})"), None)
        }
        Err(e) => check(
            Verdict::Fail,
            "data",
            format!("{shown} cannot be written: {e}"),
            Some(command("--data-dir <a directory you own>")),
        ),
    }
}

fn disk_check(dir: &Path) -> Option<Check> {
    let free = crate::probe::free_bytes(dir)?;
    let detail = format!("{} free", crate::probe::human(free));
    Some(match free {
        f if f < 200 << 20 => check(
            Verdict::Fail,
            "disk",
            detail,
            Some(command(
                "data   (what doze-cloud keeps, and how to remove it)",
            )),
        ),
        f if f < 2 << 30 => check(Verdict::Warn, "disk", detail, None),
        _ => check(Verdict::Ok, "disk", detail, None),
    })
}

/// How much doze-cloud keeps, from the files alone (no service is woken): a warning past `--data-warn-gb`, or past half the free space.
fn kept_check(dir: &Path, warn_gb: u64) -> Option<Check> {
    let kept = crate::data::dir_bytes(dir);
    if kept == 0 {
        return None;
    }
    let free = crate::probe::free_bytes(dir).unwrap_or(u64::MAX);
    let detail = format!(
        "{} kept in the data directory",
        crate::data_show::size(kept)
    );
    let fix = Some(command("data   (where it goes, and how to remove it)"));
    let over = warn_gb > 0 && kept >= warn_gb << 30;
    Some(if over || kept > free / 2 {
        check(Verdict::Warn, "kept", detail, fix)
    } else {
        check(Verdict::Ok, "kept", detail, None)
    })
}

/// What this shell's AWS variables would do to a call: go to real AWS, to another address, or skip the endpoint altogether.
pub(crate) fn shell_checks(env: &[(String, String)], running: Option<&Instance>) -> Vec<Check> {
    let get = |k: &str| env.iter().find(|(n, _)| n == k).map(|(_, v)| v.as_str());
    let fix = Some(
        crate::env::Shell::pick(None)
            .hint(Where::Here, running.map_or("", |i| i.public_endpoint())),
    );
    let mut out = Vec::new();
    match (get("AWS_ENDPOINT_URL"), running) {
        (None, _) => out.push(check(
            Verdict::Warn,
            "shell",
            "AWS_ENDPOINT_URL is not set: SDKs in this shell call real AWS".into(),
            fix.clone(),
        )),
        (Some(url), Some(i))
            if url.trim_end_matches('/') != i.endpoint
                && url.trim_end_matches('/') != i.public_endpoint() =>
        {
            out.push(check(
                Verdict::Warn,
                "shell",
                format!(
                    "AWS_ENDPOINT_URL is {url}, not this doze-cloud ({})",
                    i.public_endpoint()
                ),
                fix.clone(),
            ));
        }
        (Some(url), _) => out.push(check(
            Verdict::Ok,
            "shell",
            format!("AWS_ENDPOINT_URL is {url}"),
            None,
        )),
    }
    let extra = crate::env::interfering(env);
    if !extra.is_empty() {
        let detail = format!(
            "{} set: it sends calls past AWS_ENDPOINT_URL or adds a real session",
            extra.join(", ")
        );
        out.push(check(Verdict::Warn, "shell", detail, fix.clone()));
    }
    if let (Some(region), Some(i)) = (
        get("AWS_REGION").or_else(|| get("AWS_DEFAULT_REGION")),
        running,
    ) && region != i.region
    {
        let detail = format!(
            "AWS_REGION is {region}; doze-cloud defaults to {} (both work, but resources are per region)",
            i.region
        );
        out.push(check(Verdict::Warn, "shell", detail, fix));
    }
    out
}

#[cfg(test)]
#[path = "doctor_tests.rs"]
mod tests;
