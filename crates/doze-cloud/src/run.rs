//! Serving: take the data directory, listen, say so, run until stopped, and tidy up.

use std::path::PathBuf;
use std::time::Instant;

use doze_runtime::{DataDirLock, Tasks};

use crate::config::Config;
use crate::instance::{self, Instance, endpoint_of};
use crate::services::Svc;
use crate::style::{Stream, Style};

/// The most threads file work (a download's reads, a service opening its database) runs on at once; more waits its turn. The heavy
/// jobs (RSA keys and operations, Lambda packages, S3 copies and upload batches, compactions) take at most
/// [`doze_runtime::HEAVY_TURNS`] of them, so open, close and short jobs always have the rest.
const BLOCKING_THREADS: usize = 8;
const _: () = assert!(doze_runtime::HEAVY_TURNS < BLOCKING_THREADS);
/// How long an idle blocking thread is kept for the next piece of work before it ends.
const BLOCKING_KEEP_ALIVE: std::time::Duration = std::time::Duration::from_secs(2);
/// The most descriptors asked for. macOS refuses a soft limit above 10240 whatever the hard limit says; `rlimit` lowers the ask.
#[cfg(unix)]
const OPEN_FILES: u64 = 10_240;

/// Raises the soft limit on open files toward the hard one (macOS starts a program from a terminal at 256): each connection and
/// each open database or object is a descriptor. A limit that cannot be raised is said, and the server goes on.
fn raise_open_files() {
    #[cfg(unix)]
    if let Err(e) = rlimit::increase_nofile_limit(OPEN_FILES) {
        tracing::warn!("the limit on open files could not be raised: {e}");
    }
}

/// Serves until Ctrl-C or SIGTERM; a start that fails is told plainly (it says what to do).
pub(crate) fn main(cfg: &Config, started: Instant) -> i32 {
    let colour = std::io::IsTerminal::is_terminal(&std::io::stderr())
        && std::env::var_os("NO_COLOR").is_none_or(|v| v.is_empty());
    crate::logging::init(colour);
    // A flush on macOS is fsync(2), not F_FULLFSYNC, as doze-broker's is: it keeps a write through a crash of doze-cloud or of macOS,
    // and does not empty the drive's cache for every program on the machine once per durable write.
    // `--full-fsync` asks for F_FULLFSYNC, so an acknowledged write survives a power cut too (docs/aws/data.md).
    doze_fs::fs::full_flush(cfg.switch("full-fsync"));
    raise_open_files();
    let runtime = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .thread_name("doze-cloud")
        // WHY: tokio's default is 512 blocking threads kept 10 s; a burst of 40 large downloads made 43 threads whose memory the
        // allocator kept after they ended. Eight held the same burst to 11 threads, and the transfers were no slower.
        .max_blocking_threads(BLOCKING_THREADS)
        .thread_keep_alive(BLOCKING_KEEP_ALIVE)
        .build()
    {
        Ok(r) => r,
        Err(e) => {
            eprintln!("doze-cloud: {e}");
            return 1;
        }
    };
    match runtime.block_on(run(cfg, started)) {
        Ok(()) => 0,
        Err(message) => {
            eprintln!("\n{message}\n");
            1
        }
    }
}

/// Whom outbound https calls trust: the OS store, `--ca-file`, or (said loudly) nothing is verified.
fn outbound_tls(cfg: &Config) -> Result<(), String> {
    let ca = cfg.text("ca-file");
    let ca = (!ca.is_empty()).then(|| PathBuf::from(&ca));
    let trust = aws_webhook::Trust::new(ca.as_deref(), cfg.switch("insecure-outbound-tls"))?;
    if trust.insecure {
        tracing::warn!(
            "--insecure-outbound-tls: the certificates of outbound https calls (SNS https subscriptions, API destinations, API Gateway HTTP integrations, JWT issuers) are NOT verified. Use this only with local servers; --ca-file <PEM> trusts a self-signed certificate without turning verification off"
        );
    }
    if let Some(file) = &ca {
        tracing::info!(
            "outbound https trusts the OS trust store and {} certificate(s) of {}",
            trust.extra.len(),
            file.display()
        );
    }
    aws_webhook::configure(trust);
    Ok(())
}

async fn run(cfg: &Config, started: Instant) -> Result<(), String> {
    let data = cfg.data_dir();
    let listen = could_start(cfg, &data)?;
    let _lock = take_data(cfg, &data)?;
    // Taken before anything here starts a process, which must not inherit the channel.
    #[cfg(feature = "module")]
    let health = crate::health::channel();
    outbound_tls(cfg)?;
    let on = crate::services::parse_list(&cfg.list("services"))?;
    let mut me = instance_of(cfg, &data, &on);
    let console = crate::console::plan(cfg).await?;
    let mut gw = aws_gateway::Config::new(listen);
    gw.account_id = cfg.text("account");
    gw.default_region = cfg.text("region");
    let told = advertised(cfg, "advertise")?;
    gw.names.extend(name_in(&told));
    // Under doze the address clients are told is doze's, and this one is private.
    gw.on_localhost = told.is_empty();
    let held = crate::data::held_book(&data);
    gw.held = std::sync::Arc::clone(&held);
    gw.auth = crate::wire::auth_of(cfg);
    gw.known_keys = crate::wire::configured_keys(cfg);
    // A verifying gateway serves an unsigned S3 request as the anonymous principal only when IAM is there to judge it.
    gw.anonymous = cfg.text("iam") != "off";
    gw.health = Some(me.health());
    // The Lab's rules, when there is a console to make them from and `--lab` allows them.
    gw.faults = console.as_ref().and_then(crate::console::Planned::faults);
    let tasks = Tasks::new();
    #[cfg(feature = "module")]
    crate::health::report(health, &tasks);
    // With the console on, its Live record is told about every call (wire::live_on_the_bus).
    let live = console.as_ref().map(crate::console::Planned::recorder);
    // The bus between services; the console's Resources space calls on it too.
    let peers = aws_peers::Peers::new();
    let (gateway, resumable, engine, apis) =
        crate::wire::gateway(cfg, (gw, &peers), &on, &tasks, live);
    let running = match gateway.bind().await {
        Ok(r) => r,
        Err(e) if e.kind() == std::io::ErrorKind::AddrInUse => {
            return Err(crate::startfail::port_taken(listen));
        }
        Err(e) => return Err(format!("doze-cloud cannot listen on {listen}: {e}")),
    };
    me.endpoint = endpoint_of(running.local_addr());
    // Where the server is reached has one owner, the bus: every service asks it, none learns it from a call. It is told the number:
    // functions get their address from it, and an SDK given a number keeps the bucket in the path.
    peers.set_address(&me.endpoint, &told);
    me.advertised = told_people(told, &running);
    // Before the ready line, so a client that waited for it finds everything an older build kept.
    resumable.takeover.run().await;
    resumable.resume(&tasks);
    // Refused here, with the gateway's, not found out when the console starts.
    let told_console = advertised(cfg, "advertise-console")?;
    // The line a supervisor (and the conformance harness) waits for.
    tracing::info!("doze-cloud listening on {}", running.local_addr());
    write_instance(cfg, &data, &mut me);
    let bus = std::sync::Arc::clone(&peers);
    let console = console
        .map(|c| c.start(cfg, &me, (&on, peers, engine, held), apis))
        .transpose()?;
    let url = console.as_ref().map(aws_console::Running::url);
    tell_console(&bus, url.as_deref(), &told_console);
    announce(cfg, &me, &on, started, url.as_deref());
    mention_size(&data, cfg.count("data-warn-gb"), &tasks);
    wait_for_stop().await;
    tracing::info!("stopping");
    crate::console::stop(console).await;
    running.shutdown().await;
    tasks.shutdown().await;
    crate::clock::stopped(&data);
    instance::remove(&data);
    Ok(())
}

/// Takes the data directory, says when the data somebody expects there is somewhere else, and has the clock watched for it.
fn take_data(cfg: &Config, data: &std::path::Path) -> Result<DataDirLock, String> {
    #[cfg(unix)]
    if let Some(said) = crate::other_data::not_mounted(data) {
        tracing::warn!("{said}");
    }
    let lock = match DataDirLock::take(data, "doze-cloud") {
        Ok(lock) => lock,
        Err(doze_runtime::LockError::Held { .. }) => {
            return Err(crate::startfail::data_dir_held(data));
        }
        Err(e) => return Err(format!("doze-cloud cannot use its data directory: {e}")),
    };
    crate::clock::watch(data);
    if let Some(said) = crate::other_data::of_regions(data, &cfg.text("region")) {
        tracing::warn!("{said}");
    }
    Ok(lock)
}

/// Where to listen. Refuses a start that the port or the data directory stops, before anything is made or said: no data directory is left behind by a
/// start that never was, and no warning about the console comes before the reason.
fn could_start(cfg: &Config, data: &std::path::Path) -> Result<std::net::SocketAddr, String> {
    let listen: std::net::SocketAddr = cfg
        .text("listen")
        .parse()
        .map_err(|e| format!("--listen: {e}"))?;
    if let Some(disk) = crate::other_data::missing_disk(data) {
        return Err(crate::startfail::no_disk(data, &disk));
    }
    if instance::held(data) {
        return Err(crate::startfail::data_dir_held(data));
    }
    match std::net::TcpListener::bind(listen) {
        Err(e) if e.kind() == std::io::ErrorKind::AddrInUse => {
            Err(crate::startfail::port_taken(listen))
        }
        // Let go at once; what else can be wrong with the address is said by the listening itself.
        _ => Ok(listen),
    }
}

/// What the instance file says of this process before it listens.
fn instance_of(cfg: &Config, data: &std::path::Path, on: &[&crate::services::Svc]) -> Instance {
    Instance {
        pid: std::process::id(),
        region: cfg.text("region"),
        account: cfg.text("account"),
        auth: cfg.text("auth"),
        services: on.iter().map(|s| s.name.to_owned()).collect(),
        version: crate::VERSION.to_owned(),
        started: aws_core::time::now_secs().unsigned_abs(),
        data_dir: data.display().to_string(),
        ..Instance::default()
    }
}

/// The instance file `doze-cloud aws env` finds this process by (with the key, under `--auth verify`).
fn write_instance(cfg: &Config, data: &std::path::Path, me: &mut Instance) {
    if cfg.text("auth") == "verify" {
        (me.access_key, me.secret_key) =
            (Some(cfg.text("access-key")), Some(cfg.text("secret-key")));
    }
    if let Err(e) = instance::write(data, me) {
        tracing::warn!(
            "{}: {e} (`doze-cloud aws env` will not find this instance by its data directory)",
            instance::FILE
        );
    }
}

/// Tells the bus where the console is, so a link IAM hands a person (a delegation request's ConsoleDeepLink) opens the
/// console's page: at `--advertise-console` when it is set, else where the console listens. Nothing without a console.
fn tell_console(bus: &aws_peers::Peers, url: Option<&str>, told: &str) {
    if let Some(url) = url {
        bus.set_console(if told.is_empty() { url } else { told });
    }
}

/// The address people's tools are told: the one doze (or `--advertise`) gave, else `localhost` where that leads here and nowhere else.
fn told_people(advertised: String, running: &aws_gateway::Running) -> String {
    if !advertised.is_empty() || !running.on_localhost() {
        return advertised;
    }
    crate::localhost::url(running.local_addr()).unwrap_or_default()
}

/// The name in the address the server is told to give (`aws.shop.doze`), unless that is an IP address.
fn name_in(url: &str) -> Option<String> {
    let host = url.parse::<http::Uri>().ok()?.host()?.to_ascii_lowercase();
    let numeric = host.starts_with('[') || host.parse::<std::net::IpAddr>().is_ok();
    (!numeric).then_some(host)
}

/// The URL `--advertise` (or `--advertise-console`) names (without a trailing slash), empty when none is given.
fn advertised(cfg: &Config, key: &str) -> Result<String, String> {
    let given = cfg.text(key);
    let url = given.trim().trim_end_matches('/');
    if !url.is_empty() && !(url.starts_with("http://") || url.starts_with("https://")) {
        return Err(format!(
            "--{key} {given:?} is not an http:// or https:// address"
        ));
    }
    Ok(url.to_owned())
}

/// The ready block, then the template `--template` names, applied beside the server.
fn announce(
    cfg: &Config,
    me: &Instance,
    on: &[&'static Svc],
    started: Instant,
    console: Option<&str>,
) {
    let ready = crate::ready::Ready {
        endpoint: me.public_endpoint(),
        console,
        services: on,
        region: &me.region,
        account: &me.account,
        took: started.elapsed(),
        config: cfg,
        shell: crate::env::Shell::pick(None),
    };
    print!("{}", ready.render(Style::of(Stream::Out)));
    let template = cfg.text("template");
    if template.is_empty() {
        return;
    }
    // By the address people are told, so what the template's outputs name is what everything else here names.
    let client = me.client().map(|c| c.calling(me.public_endpoint()));
    let cwd = std::env::current_dir().unwrap_or_default();
    let plan = crate::apply::Plan {
        file: PathBuf::from(template),
        stack: crate::apply::stack_name(&cwd),
        params: Vec::new(),
    };
    // A blocking client on its own thread: the server's one thread keeps serving the calls it makes. A failed apply is reported
    // and the server stays up, so the template can be fixed and applied again with `doze-cloud aws apply`.
    let spawned = std::thread::Builder::new()
        .name("doze-cloud-apply".into())
        .spawn(move || match client {
            Ok(c) => {
                let _ =
                    crate::apply::apply(&crate::cfn::Cfn::new(c), &plan, Style::of(Stream::Out));
            }
            Err(e) => eprintln!("doze-cloud aws: --template: {e}"),
        });
    if let Err(e) = spawned {
        tracing::warn!("--template was not applied: {e}");
    }
}

/// Once, after the ready block, a little at a time on the serving thread: when the data directory has grown past `--data-warn-gb`, say so and say what
/// shows where it went. A person whose disk filled should not have to know where to look.
fn mention_size(data: &std::path::Path, warn_gb: u64, tasks: &Tasks) {
    if warn_gb == 0 {
        return;
    }
    let dir = data.to_path_buf();
    // WHY: on the serving thread, a directory at a time with a yield between, not on a thread of its own: glibc keeps a
    // finished thread's malloc arena, which cost 210 KB of idle memory for the rest of the process (CI weight, 2026-11-15).
    tasks.spawn(async move {
        let kept = crate::data::dir_bytes_yielding(&dir).await;
        if warn_gb > 0 && kept >= warn_gb << 30 {
            let shown =
                crate::config::display_path(&dir, &std::env::current_dir().unwrap_or_default());
            println!(
                "    {}  doze-cloud keeps {} in {shown}: `doze-cloud aws data` shows where it goes\n",
                Style::of(Stream::Out).yellow("note     "),
                crate::data_show::size(kept)
            );
        }
    });
}

/// Resolves on Ctrl-C or, on Unix, SIGTERM.
async fn wait_for_stop() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        if let Ok(mut term) = signal(SignalKind::terminate()) {
            tokio::select! {
                _ = tokio::signal::ctrl_c() => {}
                _ = term.recv() => {}
            }
            return;
        }
    }
    // WHY: with no way to wait for a signal the process runs until it is killed.
    if tokio::signal::ctrl_c().await.is_err() {
        std::future::pending::<()>().await;
    }
}
