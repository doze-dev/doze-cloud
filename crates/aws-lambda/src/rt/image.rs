//! Container-image functions: the engine and the image a function needs, and the container it runs in.
//!
//! - **The image.** Made ready as every service's image is (`aws_containers::ready`): one the engine already has under the
//!   function's exact `ImageUri` is used as it is (a locally built image wins); one pushed to doze-cloud's ECR, named in any of
//!   its forms, is handed to the engine as an archive, with no login and no route to the registry; any other is pulled (public
//!   images such as `public.ecr.aws/lambda/*`).
//! - **The container.** `ImageConfig` (entry point, command, working directory) and `Architectures` (the platform) as given;
//!   the function's memory as the container's limit; Lambda's environment, with the Runtime API and `AWS_ENDPOINT_URL` at the
//!   address the container reaches this machine by. On doze's engine `AWS_ENDPOINT_URL` is the instance's own `.doze` address
//!   when the name has one; on any engine it is at the advertised port when that is on loopback (aws-containers' `handed.rs`
//!   says why). Labels say whose it is (`aws-containers`).
//! - **Leftovers.** The first container a data directory's server starts writes [`MARKER`] (the engine's socket); a later start
//!   finds it and removes that server's containers of earlier runs. No marker, no engine contacted.

use std::path::Path;
use std::sync::Arc;

use aws_containers::{Containers, Create, Engine, Images, Ready, Unready};
use doze_runtime::Tasks;
use serde_json::{Map, Value};

use super::Refused;
use super::spec::{ImageRun, Spec};

/// The file that says this data directory's server has started containers, and on which engine.
pub(crate) const MARKER: &str = "containers-used";

const CANNOT: &str = "This container-image function cannot run:";

/// The engine and how a container reaches this machine, once the image is there.
#[derive(Debug)]
pub(crate) struct Prepared {
    pub(crate) engine: Arc<dyn Engine>,
    /// The name the container is created from: the `ImageUri`, or the one an archive from ECR gave an image named by digest.
    pub(crate) image: String,
    /// `host.docker.internal`, `host.containers.internal`, or `127.0.0.1` for a container on this machine's network.
    pub(crate) host: String,
    pub(crate) host_network: bool,
    /// The engine, as a person knows it (`Colima`).
    pub(crate) name: String,
    /// The gateway's address when it is not `host` at the bound port: by name on doze's engine (`http://aws.shop.doze:4566`), or
    /// `host` at the advertised port when that is on loopback (`http://host.docker.internal:4566`).
    pub(crate) gateway: Option<String>,
}

/// What a function's stored configuration says to run.
pub(crate) fn run_of(uri: &str, config: &Map<String, Value>) -> ImageRun {
    let ic = config.get("ImageConfig");
    let list = |k: &str| {
        ic.and_then(|c| c.get(k))
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(|v| v.as_str().map(str::to_owned))
                    .collect::<Vec<_>>()
            })
    };
    let platform = config
        .get("Architectures")
        .and_then(Value::as_array)
        .and_then(|a| a.first())
        .and_then(Value::as_str)
        .map(|a| {
            if a == "arm64" {
                "linux/arm64"
            } else {
                "linux/amd64"
            }
            .to_owned()
        });
    ImageRun {
        uri: uri.to_owned(),
        entry_point: list("EntryPoint").filter(|l| !l.is_empty()),
        command: list("Command").filter(|l| !l.is_empty()),
        working_directory: ic
            .and_then(|c| c.get("WorkingDirectory"))
            .and_then(Value::as_str)
            .filter(|w| !w.is_empty())
            .map(str::to_owned),
        platform,
    }
}

/// Finds the engine and makes sure it has the image.
///
/// # Errors
/// [`Refused::Unrunnable`]: no engine, an engine whose containers cannot reach this machine, an image that cannot be had, or one
/// for another architecture than the function's.
pub(crate) async fn prepare(rt: &super::Runtime, run: &ImageRun) -> Result<Prepared, Refused> {
    let (containers, dir) = (rt.containers.as_ref(), rt.dir.as_path());
    let engine = containers
        .engine()
        .await
        .map_err(|e| Refused::Unrunnable(format!("{CANNOT} {e}")))?;
    let about = engine.about();
    let name = about.kind.name().to_owned();
    let host = about
        .host()
        .map_err(|why| Refused::Unrunnable(format!("{CANNOT} {name}: {why}.")))?
        .to_owned();
    let host_network = matches!(about.route, aws_containers::HostRoute::HostNetwork);
    let image = match image_there(engine.as_ref(), rt.images.get(), run, &name, dir).await {
        Ok(image) => image,
        Err(e) => {
            if e.1 {
                // The engine did not answer: it is looked for again next time.
                containers.forget().await;
            }
            return Err(Refused::Unrunnable(e.0));
        }
    };
    mark(dir, &about.socket);
    let gateway = containers.gateway_for(about).await;
    Ok(Prepared {
        engine,
        image,
        host,
        host_network,
        name,
        gateway,
    })
}

/// The image is in the engine, loaded from ECR or pulled if it was not; the name to create the container from. `Err` with what to
/// say, and whether the engine itself failed.
async fn image_there(
    engine: &dyn Engine,
    images: Option<&Arc<dyn Images>>,
    run: &ImageRun,
    name: &str,
    dir: &Path,
) -> Result<String, (String, bool)> {
    let uri = &run.uri;
    let archive = dir
        .join("load")
        .join(format!("{}.tar", aws_seal::uuid_v4().unwrap_or_default()));
    let platform = run.platform.as_deref();
    match aws_containers::ready(engine, images, uri, platform, &archive).await {
        Ok(Ready::Had(have)) => match platform {
            Some(p) if !same_arch(p, &have.arch) => Err((
                format!(
                    "{CANNOT} the image {uri} in {name} is for {}/{}, and the function's Architectures name {p}. Build the image for {p} (docker build --platform {p}), or set Architectures to match the image.",
                    have.os, have.arch
                ),
                false,
            )),
            _ => Ok(uri.clone()),
        },
        Ok(ready) => {
            let how = if matches!(ready, Ready::Loaded(_)) {
                "loaded from doze-cloud's ECR"
            } else {
                "pulled"
            };
            tracing::info!("lambda: {uri} {how} into {name} (once; later invocations use it)");
            Ok(ready.run_as(uri))
        }
        Err(Unready::Engine(e)) => Err((
            format!("{CANNOT} {name} did not answer: {e}"),
            e.status == 0,
        )),
        Err(Unready::NotPushed) => Err((
            format!(
                "{CANNOT} {uri} is not in doze-cloud's ECR and {name} does not have it. Push it first (aws ecr get-login-password | docker login, then docker push {uri}), or build it locally under that name (docker build -t {uri} .)."
            ),
            false,
        )),
        Err(Unready::Load(e)) => Err((
            format!("{CANNOT} loading {uri} from doze-cloud's ECR into {name} failed: {e}"),
            false,
        )),
        Err(Unready::Pull(e)) => Err((
            format!("{CANNOT} pulling {uri} into {name} failed: {e}"),
            e.status == 0,
        )),
    }
}

/// `linux/arm64` against an image's `arm64` (`aarch64`), `linux/amd64` against `amd64` (`x86_64`).
fn same_arch(platform: &str, arch: &str) -> bool {
    let want = platform.rsplit('/').next().unwrap_or(platform);
    let norm = |a: &str| {
        match a {
            "aarch64" | "arm64" => "arm64",
            "x86_64" | "amd64" => "amd64",
            other => other,
        }
        .to_owned()
    };
    arch.is_empty() || norm(want) == norm(arch)
}

/// What the engine is asked to create for `spec`, whose Runtime API listens on this machine's `port`.
pub(crate) fn create(spec: &Spec, p: &Prepared, port: u16, containers: &Containers) -> Create {
    let run = spec.image.clone().unwrap_or_default();
    let mut labels = containers.labels();
    labels.insert(
        "dev.doze.aws.function".to_owned(),
        format!("{}/{}:{}", spec.region, spec.name, spec.version),
    );
    let short: String = aws_seal::uuid_v4()
        .unwrap_or_default()
        .chars()
        .filter(char::is_ascii_hexdigit)
        .take(8)
        .collect();
    let safe: String = spec
        .name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '-'
            }
        })
        .take(40)
        .collect();
    Create {
        name: Some(format!("doze-aws-{safe}-{short}")),
        image: p.image.clone(),
        platform: run.platform.clone(),
        env: environment(
            spec,
            &format!("{}:{port}", p.host),
            &p.gateway
                .clone()
                .unwrap_or_else(|| endpoint(&spec.bound, &p.host)),
        ),
        labels,
        entrypoint: run.entry_point,
        cmd: run.command,
        working_dir: run.working_directory,
        memory_bytes: Some(spec.memory.max(128).saturating_mul(1024 * 1024)),
        host_network: p.host_network,
        ..Create::default()
    }
}

/// The gateway's bound address with the host a container uses: `http://127.0.0.1:4566` as `http://host.docker.internal:4566`.
pub(crate) fn endpoint(bound: &str, host: &str) -> String {
    let rest = bound.strip_prefix("http://").unwrap_or(bound);
    let port = rest
        .rsplit_once(':')
        .map_or("4566", |(_, p)| p.trim_end_matches('/'));
    format!("http://{host}:{port}")
}

/// The container's environment: Lambda's own variables (not this machine's: the image brings its own `PATH` and the rest), then
/// the function's. The image's `ENV` stays for whatever is not set here (`LAMBDA_TASK_ROOT`, `LAMBDA_RUNTIME_DIR`), and the base
/// images' entry point takes the handler from the command, as Lambda's does.
pub(crate) fn environment(spec: &Spec, api: &str, endpoint: &str) -> Vec<String> {
    let mut env = vec![
        ("AWS_LAMBDA_RUNTIME_API", api.to_owned()),
        ("AWS_LAMBDA_FUNCTION_NAME", spec.name.clone()),
        ("AWS_LAMBDA_FUNCTION_VERSION", spec.version.clone()),
        ("AWS_LAMBDA_FUNCTION_MEMORY_SIZE", spec.memory.to_string()),
        ("AWS_LAMBDA_LOG_GROUP_NAME", spec.log_group.clone()),
        ("AWS_LAMBDA_LOG_STREAM_NAME", spec.log_stream.clone()),
        ("AWS_LAMBDA_INITIALIZATION_TYPE", "on-demand".to_owned()),
        ("AWS_REGION", spec.region.clone()),
        ("AWS_DEFAULT_REGION", spec.region.clone()),
        ("AWS_ACCESS_KEY_ID", spec.creds.key.clone()),
        ("AWS_SECRET_ACCESS_KEY", spec.creds.secret.clone()),
        ("AWS_SESSION_TOKEN", spec.creds.token.clone()),
        ("AWS_ENDPOINT_URL", endpoint.to_owned()),
        ("TZ", ":UTC".to_owned()),
    ];
    if spec.json_logs {
        env.push(("AWS_LAMBDA_LOG_FORMAT", "JSON".to_owned()));
    }
    let mut out: Vec<String> = env
        .into_iter()
        .filter(|(k, _)| !spec.vars.contains_key(*k))
        .map(|(k, v)| format!("{k}={v}"))
        .collect();
    out.extend(spec.vars.iter().map(|(k, v)| format!("{k}={v}")));
    out
}

/// Notes that this server starts containers, on the engine at `socket` (once).
fn mark(dir: &Path, socket: &Path) {
    let file = dir.join(MARKER);
    if file.exists() {
        return;
    }
    if let Err(e) = std::fs::create_dir_all(dir)
        .and_then(|()| std::fs::write(&file, socket.to_string_lossy().as_bytes()))
    {
        tracing::warn!(
            "{}: {e} (containers left by a crash will not be removed at the next start)",
            file.display()
        );
    }
}

/// Removes, on a task, the containers earlier runs of this server left, when [`MARKER`] says it started any.
pub(crate) fn sweep_leftovers(dir: &Path, containers: &Arc<Containers>, tasks: &Tasks) {
    let file = dir.join(MARKER);
    let Ok(socket) = std::fs::read_to_string(&file) else {
        return;
    };
    let containers = Arc::clone(containers);
    tasks.spawn(async move {
        let engine = match aws_containers::connect_at(Path::new(socket.trim())).await {
            Ok(e) => e,
            Err(e) => {
                tracing::debug!(
                    "containers: leftovers not looked for, {} did not answer: {e}",
                    socket.trim()
                );
                return;
            }
        };
        match containers.sweep(engine.as_ref()).await {
            Ok(n) => {
                if n > 0 {
                    tracing::info!("containers: removed {n} left by an earlier run");
                }
                drop(std::fs::remove_file(&file));
            }
            Err(e) => tracing::warn!("containers: leftovers could not be listed: {e}"),
        }
    });
}

impl crate::Lambda {
    /// Where the images of this server's registry come from (ECR): an image function's `ImageUri` in it is handed to the engine
    /// as an archive, as an ECS task's image is.
    pub fn set_images(&self, images: Arc<dyn Images>) {
        drop(self.inner.rt.images.set(images));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn image_config_and_architectures_are_read() {
        let config: Map<String, Value> = serde_json::from_value(serde_json::json!({
            "ImageConfig": {"EntryPoint": ["/x"], "Command": ["app.handler"], "WorkingDirectory": "/w"},
            "Architectures": ["arm64"],
        }))
        .unwrap();
        let run = run_of("img:1", &config);
        assert_eq!(run.entry_point, Some(vec!["/x".to_owned()]));
        assert_eq!(run.command, Some(vec!["app.handler".to_owned()]));
        assert_eq!(run.working_directory.as_deref(), Some("/w"));
        assert_eq!(run.platform.as_deref(), Some("linux/arm64"));
        let bare = run_of("img:1", &Map::new());
        assert_eq!((bare.entry_point, bare.platform), (None, None));
    }

    #[test]
    fn the_endpoint_keeps_the_port_and_takes_the_containers_host() {
        assert_eq!(
            endpoint("http://127.0.0.1:4566", "host.docker.internal"),
            "http://host.docker.internal:4566"
        );
        assert_eq!(
            endpoint("http://0.0.0.0:51234", "127.0.0.1"),
            "http://127.0.0.1:51234"
        );
        assert!(same_arch("linux/arm64", "aarch64"));
        assert!(!same_arch("linux/amd64", "arm64"));
    }
}
