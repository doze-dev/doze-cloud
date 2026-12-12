//! HTTP/1.1 to the engine over its Unix socket, with hyper's client (hyper serves the gateway already). One connection per call:
//! a call is driven together with its connection, so no task is spawned for it, and nothing stays open between calls.

use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::time::Duration;

use bytes::Bytes;
use http::{Method, Request};
use http_body_util::{BodyExt, Full};
use hyper::body::Incoming;
use hyper_util::rt::TokioIo;
use tokio::net::UnixStream;

use crate::api::Error;

/// How long an ordinary call may take (a pull, the logs and a wait are not bounded by it).
pub(crate) const CALL_TIMEOUT: Duration = Duration::from_secs(30);

type Conn = Pin<Box<dyn Future<Output = hyper::Result<()>> + Send>>;

/// The engine's socket.
#[derive(Clone, Debug)]
pub(crate) struct Client {
    path: PathBuf,
}

/// A response whose body is read as it comes, its connection driven while it is.
pub(crate) struct Streamed {
    body: Incoming,
    conn: Option<Conn>,
}

impl Client {
    pub(crate) fn new(path: &Path) -> Self {
        Self {
            path: path.to_path_buf(),
        }
    }

    /// Makes a call and reads the whole answer, within [`CALL_TIMEOUT`]; an answer of 400 or more is an [`Error`] with the
    /// engine's message.
    pub(crate) async fn call(
        &self,
        method: Method,
        uri: &str,
        body: Option<&serde_json::Value>,
    ) -> Result<Bytes, Error> {
        let work = async {
            let mut s = self
                .open(method, uri, Payload::Json(body.cloned()), &[])
                .await?;
            let mut all = Vec::new();
            while let Some(chunk) = s.chunk().await {
                all.extend_from_slice(&chunk?);
            }
            Ok(Bytes::from(all))
        };
        tokio::time::timeout(CALL_TIMEOUT, work)
            .await
            .map_err(|_| Error::transport(format!("the engine did not answer {uri} in 30 s")))?
    }

    /// Makes a call and hands back the answer's body to be read as it comes. An answer of 400 or more is read whole and
    /// returned as an [`Error`].
    pub(crate) async fn open(
        &self,
        method: Method,
        uri: &str,
        body: Payload,
        headers: &[(&'static str, String)],
    ) -> Result<Streamed, Error> {
        let stream = UnixStream::connect(&self.path).await.map_err(|e| {
            Error::transport(format!("cannot connect to {}: {e}", self.path.display()))
        })?;
        let (mut sender, conn) = hyper::client::conn::http1::handshake(TokioIo::new(stream))
            .await
            .map_err(|e| Error::transport(format!("the engine's socket: {e}")))?;
        let mut conn: Conn = Box::pin(conn);
        let req = request(method, uri, body, headers)?;
        let sent = sender.send_request(req);
        let answer = tokio::select! {
            biased;
            r = sent => r,
            c = &mut conn => {
                return Err(Error::transport(match c {
                    Ok(()) => "the engine closed the connection before answering".to_owned(),
                    Err(e) => format!("the engine's connection: {e}"),
                }));
            }
        }
        .map_err(|e| Error::transport(format!("the engine's answer: {e}")))?;
        let status = answer.status().as_u16();
        let mut s = Streamed {
            body: answer.into_body(),
            conn: Some(conn),
        };
        if status >= 400 {
            let mut all = Vec::new();
            while let Some(Ok(c)) = s.chunk().await {
                all.extend_from_slice(&c);
            }
            return Err(Error {
                status,
                message: message_of(&all),
            });
        }
        Ok(s)
    }
}

fn request(
    method: Method,
    uri: &str,
    body: Payload,
    headers: &[(&'static str, String)],
) -> Result<Request<Sent>, Error> {
    let mut b = Request::builder()
        .method(method)
        .uri(uri)
        // Any name: the socket is the address (Docker requires the header).
        .header("host", "docker");
    for (k, v) in headers {
        b = b.header(*k, v.as_str());
    }
    let sent = match body {
        Payload::Json(Some(v)) => {
            b = b.header("content-type", "application/json");
            Sent::Whole(Full::new(Bytes::from(v.to_string())))
        }
        Payload::Json(None) => Sent::Whole(Full::new(Bytes::new())),
        Payload::Fed(rx) => {
            b = b.header("content-type", "application/x-tar");
            Sent::Fed(rx)
        }
    };
    b.body(sent)
        .map_err(|e| Error::transport(format!("the request to {uri}: {e}")))
}

/// The engine's `{"message": ...}`, or its text.
pub(crate) fn message_of(body: &[u8]) -> String {
    serde_json::from_slice::<serde_json::Value>(body)
        .ok()
        .and_then(|v| v.get("message").and_then(|m| m.as_str()).map(str::to_owned))
        .unwrap_or_else(|| String::from_utf8_lossy(body).trim().to_owned())
}

impl Streamed {
    /// The next piece of the body; `None` at its end.
    pub(crate) async fn chunk(&mut self) -> Option<Result<Bytes, Error>> {
        loop {
            let frame = match self.conn.as_mut() {
                Some(conn) => tokio::select! {
                    biased;
                    f = self.body.frame() => f,
                    c = conn => {
                        // The connection is done; what it delivered is still in the body.
                        self.conn = None;
                        if let Err(e) = c {
                            return Some(Err(Error::transport(format!("the engine's connection: {e}"))));
                        }
                        continue;
                    }
                },
                None => self.body.frame().await,
            };
            return match frame? {
                Ok(f) => match f.into_data() {
                    Ok(data) => Some(Ok(data)),
                    Err(_) => continue,
                },
                Err(e) => Some(Err(Error::transport(format!("the engine's answer: {e}")))),
            };
        }
    }
}

/// A request body: JSON held whole, or a file's bytes fed as they are read (an image archive is never held in memory).
pub(crate) enum Payload {
    Json(Option<serde_json::Value>),
    Fed(tokio::sync::mpsc::Receiver<Bytes>),
}

/// The body hyper sends.
pub(crate) enum Sent {
    Whole(Full<Bytes>),
    Fed(tokio::sync::mpsc::Receiver<Bytes>),
}

impl hyper::body::Body for Sent {
    type Data = Bytes;
    type Error = std::convert::Infallible;

    fn poll_frame(
        self: Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Option<Result<hyper::body::Frame<Bytes>, Self::Error>>> {
        match self.get_mut() {
            Self::Whole(f) => Pin::new(f).poll_frame(cx),
            Self::Fed(rx) => rx
                .poll_recv(cx)
                .map(|b| b.map(|b| Ok(hyper::body::Frame::data(b)))),
        }
    }

    // WHY: a body whose length is known is sent with `Content-Length` (none at all when empty); Docker refuses a chunked body on a
    // call that takes none (`/start`).
    fn is_end_stream(&self) -> bool {
        match self {
            Self::Whole(f) => f.is_end_stream(),
            Self::Fed(_) => false,
        }
    }

    fn size_hint(&self) -> hyper::body::SizeHint {
        match self {
            Self::Whole(f) => f.size_hint(),
            Self::Fed(_) => hyper::body::SizeHint::default(),
        }
    }
}

/// Feeds `path`'s bytes into a channel, 64 KiB at a time, on a task of its own; what the channel's receiver sends as a body.
pub(crate) fn feed(path: &Path) -> std::io::Result<tokio::sync::mpsc::Receiver<Bytes>> {
    use tokio::io::AsyncReadExt;
    let std_file = std::fs::File::open(path)?;
    let (tx, rx) = tokio::sync::mpsc::channel(4);
    tokio::spawn(async move {
        let mut file = tokio::fs::File::from_std(std_file);
        let mut buf = vec![0_u8; 64 * 1024];
        while let Ok(n) = file.read(&mut buf).await {
            if n == 0
                || tx
                    .send(Bytes::copy_from_slice(buf.get(..n).unwrap_or_default()))
                    .await
                    .is_err()
            {
                break;
            }
        }
    });
    Ok(rx)
}

/// A query string value, percent-encoded.
pub(crate) fn q(value: &str) -> String {
    aws_core::uri::encode(value.as_bytes(), false)
}
