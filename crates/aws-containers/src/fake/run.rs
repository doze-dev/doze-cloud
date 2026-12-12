//! The fake's containers: host processes, their output kept as frames and served as followed logs.

use std::convert::Infallible;
use std::pin::Pin;
use std::process::Stdio;
use std::sync::{Arc, Mutex, PoisonError};
use std::task::{Context, Poll};

use bytes::Bytes;
use http::{Method, Response, StatusCode};
use http_body_util::BodyExt;
use hyper::body::Frame;
use serde_json::{Value, json};
use tokio::io::{AsyncRead, AsyncReadExt};
use tokio::sync::{Notify, mpsc, oneshot};

use super::{Body, FakeImage, State, missing, reply};

#[derive(Debug, Default)]
struct Life {
    started: bool,
    running: bool,
    exit: Option<i64>,
    out: Vec<(u8, Bytes)>,
    kill: Option<oneshot::Sender<()>>,
}

/// One fake container.
#[derive(Debug)]
pub(super) struct Boxed {
    pub(super) create: Value,
    image: Option<FakeImage>,
    /// Its number, for an address on its network.
    n: u64,
    life: Mutex<Life>,
    changed: Notify,
}

impl Boxed {
    pub(super) fn new(create: Value, image: FakeImage, n: u64) -> Self {
        Self {
            create,
            image: Some(image),
            n,
            life: Mutex::new(Life::default()),
            changed: Notify::new(),
        }
    }

    pub(super) fn stopped(create: Value) -> Self {
        let life = Life {
            started: true,
            exit: Some(0),
            ..Life::default()
        };
        Self {
            create,
            image: None,
            n: 0,
            life: Mutex::new(life),
            changed: Notify::new(),
        }
    }

    fn life(&self) -> std::sync::MutexGuard<'_, Life> {
        self.life.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(super) fn is_running(&self) -> bool {
        self.life().running
    }

    pub(super) fn label(&self, key: &str) -> Option<&str> {
        self.create.get("Labels")?.get(key)?.as_str()
    }

    pub(super) fn kill(&self) {
        if let Some(k) = self.life().kill.take() {
            k.send(()).ok();
        }
    }

    fn argv(&self) -> Vec<String> {
        let strings = |v: Option<&Value>| -> Option<Vec<String>> {
            let a: Vec<String> = v?
                .as_array()?
                .iter()
                .filter_map(|s| s.as_str().map(str::to_owned))
                .collect();
            (!a.is_empty()).then_some(a)
        };
        let mut argv = strings(self.create.get("Entrypoint"))
            .or_else(|| self.image.as_ref().map(|i| i.entrypoint.clone()))
            .unwrap_or_default();
        argv.extend(strings(self.create.get("Cmd")).unwrap_or_default());
        argv
    }

    fn env(&self) -> Vec<(String, String)> {
        let mut env: Vec<(String, String)> = ["PATH", "HOME", "TMPDIR"]
            .iter()
            .filter_map(|k| Some(((*k).to_owned(), std::env::var(k).ok()?)))
            .collect();
        for line in self
            .create
            .get("Env")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            if let Some((k, v)) = line.as_str().and_then(|l| l.split_once('=')) {
                let v = v
                    .replace("host.docker.internal", "127.0.0.1")
                    .replace("host.containers.internal", "127.0.0.1");
                env.push((k.to_owned(), v));
            }
        }
        env
    }

    /// Runs the process.
    pub(super) fn start(self: &Arc<Self>) -> Result<(), String> {
        let argv = self.argv();
        let (program, args) = argv.split_first().ok_or("no command to run")?;
        let mut cmd = tokio::process::Command::new(program);
        cmd.args(args)
            .env_clear()
            .envs(self.env())
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        let mut child = cmd.spawn().map_err(|e| format!("{program}: {e}"))?;
        let (kill_tx, kill_rx) = oneshot::channel();
        {
            let mut life = self.life();
            (life.started, life.running, life.kill) = (true, true, Some(kill_tx));
        }
        let (out, err) = (child.stdout.take(), child.stderr.take());
        let me = Arc::clone(self);
        tokio::spawn(async move {
            let readers = async {
                tokio::join!(me.read(out, 1), me.read(err, 2));
            };
            let killed = tokio::select! {
                () = readers => false,
                _ = kill_rx => true,
            };
            if killed {
                drop(child.start_kill());
            }
            let status = child.wait().await.ok();
            let code = if killed {
                137
            } else {
                status.and_then(|s| s.code()).map_or(137, i64::from)
            };
            {
                let mut life = me.life();
                (life.running, life.exit) = (false, Some(code));
            }
            me.changed.notify_waiters();
        });
        Ok(())
    }

    async fn read(&self, pipe: Option<impl AsyncRead + Unpin>, stream: u8) {
        let Some(mut pipe) = pipe else { return };
        let mut buf = [0_u8; 4096];
        while let Ok(n) = pipe.read(&mut buf).await {
            if n == 0 {
                break;
            }
            self.life().out.push((
                stream,
                Bytes::copy_from_slice(buf.get(..n).unwrap_or_default()),
            ));
            self.changed.notify_waiters();
        }
    }

    /// Waits until the container has ended; its code.
    async fn wait(&self) -> i64 {
        loop {
            let changed = self.changed.notified();
            tokio::pin!(changed);
            changed.as_mut().enable();
            if let Some(code) = self.life().exit {
                return code;
            }
            changed.await;
        }
    }

    /// Feeds the output, framed, from the start, until the container has ended.
    async fn follow(self: Arc<Self>, tx: mpsc::Sender<Bytes>) {
        let mut sent = 0;
        loop {
            let changed = self.changed.notified();
            tokio::pin!(changed);
            changed.as_mut().enable();
            let (fresh, ended) = {
                let life = self.life();
                (
                    life.out.get(sent..).unwrap_or_default().to_vec(),
                    life.exit.is_some(),
                )
            };
            sent += fresh.len();
            for (stream, bytes) in fresh {
                let mut frame = vec![stream, 0, 0, 0];
                frame.extend_from_slice(&u32::try_from(bytes.len()).unwrap_or(0).to_be_bytes());
                frame.extend_from_slice(&bytes);
                if tx.send(Bytes::from(frame)).await.is_err() {
                    return;
                }
            }
            if ended {
                return;
            }
            changed.await;
        }
    }
}

/// A body fed from a channel.
struct Fed(mpsc::Receiver<Bytes>);

impl hyper::body::Body for Fed {
    type Data = Bytes;
    type Error = Infallible;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Bytes>, Infallible>>> {
        self.0.poll_recv(cx).map(|b| b.map(|b| Ok(Frame::data(b))))
    }
}

/// `/containers/<id>/...`.
pub(super) async fn container(
    state: &Arc<Mutex<State>>,
    method: Method,
    id: &str,
    rest: &[&str],
) -> Response<Body> {
    let found = state
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .containers
        .get(id)
        .cloned();
    let Some(c) = found else {
        return missing(&format!("container: {id}"));
    };
    match (method, rest) {
        (Method::POST, ["start"]) => match c.start() {
            Ok(()) => reply(StatusCode::NO_CONTENT, Value::Null),
            Err(e) => reply(StatusCode::INTERNAL_SERVER_ERROR, json!({"message": e})),
        },
        (Method::POST, ["stop"]) => {
            c.kill();
            reply(StatusCode::NO_CONTENT, Value::Null)
        }
        (Method::DELETE, []) => {
            c.kill();
            state
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .containers
                .remove(id);
            reply(StatusCode::NO_CONTENT, Value::Null)
        }
        (Method::POST, ["wait"]) => reply(StatusCode::OK, json!({"StatusCode": c.wait().await})),
        (Method::GET, ["logs"]) => {
            let (tx, rx) = mpsc::channel(64);
            tokio::spawn(Arc::clone(&c).follow(tx));
            Response::new(Fed(rx).boxed())
        }
        (Method::GET, ["json"]) => {
            let (running, exit) = {
                let life = c.life();
                (life.running, life.exit)
            };
            let mut state = json!({"Running": running, "ExitCode": exit.unwrap_or(0)});
            if running
                && let Some(h) = super::more::health(&c.create).await
                && let Some(o) = state.as_object_mut()
            {
                o.insert("Health".into(), json!({"Status": h}));
            }
            let net = super::more::network_settings(&c.create, c.n);
            reply(
                StatusCode::OK,
                json!({"Id": id, "State": state, "Config": {"Labels": c.create.get("Labels")}, "NetworkSettings": net}),
            )
        }
        _ => missing("route"),
    }
}
