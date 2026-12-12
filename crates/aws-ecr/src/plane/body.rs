//! Bodies between the runtime and the registry's blocking reads and writes: an upload arriving over the network is read by the
//! registry on a blocking thread through a bounded channel ([`Inbound`]), and a blob leaving is read off the store in pieces on
//! blocking threads ([`Outbound`]). Neither is ever held whole.

use std::io::{self, Read};
use std::pin::Pin;
use std::task::{Context, Poll};

use aws_wire::rest::{ByteStream, Download, Upload};
use bytes::{Buf, Bytes};
use doze_oci_registry::BlobReader;
use tokio::sync::mpsc;
use tokio::task::JoinHandle;

/// How many pieces of an upload may wait for the registry.
const DEPTH: usize = 4;
/// The size of one read of a blob being downloaded.
const PIECE: usize = 256 * 1024;

/// An upload as the registry reads it: pieces handed over by [`feed`].
pub(crate) struct Inbound {
    rx: mpsc::Receiver<Result<Bytes, String>>,
    current: Bytes,
}

/// A channel from [`feed`] to an [`Inbound`].
pub(crate) fn channel() -> (mpsc::Sender<Result<Bytes, String>>, Inbound) {
    let (tx, rx) = mpsc::channel(DEPTH);
    (
        tx,
        Inbound {
            rx,
            current: Bytes::new(),
        },
    )
}

impl Read for Inbound {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        while self.current.is_empty() {
            match self.rx.blocking_recv() {
                Some(Ok(piece)) => self.current = piece,
                Some(Err(e)) => return Err(io::Error::other(e)),
                None => return Ok(0),
            }
        }
        let n = buf.len().min(self.current.len());
        let (to, from) = (
            buf.get_mut(..n).unwrap_or_default(),
            self.current.get(..n).unwrap_or_default(),
        );
        to.copy_from_slice(from);
        self.current.advance(n);
        Ok(n)
    }
}

/// Hands the upload's pieces to the registry until the body ends or the registry stops reading.
pub(crate) async fn feed(mut upload: Box<dyn Upload>, tx: mpsc::Sender<Result<Bytes, String>>) {
    loop {
        let piece = match upload.next().await {
            Ok(Some(piece)) => Ok(piece),
            Ok(None) => return,
            Err(e) => Err(e.message),
        };
        let failed = piece.is_err();
        if tx.send(piece).await.is_err() || failed {
            return;
        }
    }
}

/// A blob leaving: the reader moves to a blocking thread for each piece and comes back with it.
struct Outbound<F> {
    reader: Option<BlobReader<F>>,
    reading: Option<JoinHandle<(BlobReader<F>, io::Result<Bytes>)>>,
}

/// The stream of `reader`'s bytes.
pub(crate) fn outbound<F: doze_fs::fs::FsFile>(reader: BlobReader<F>) -> Download {
    Box::pin(Outbound {
        reader: Some(reader),
        reading: None,
    })
}

fn piece<F: doze_fs::fs::FsFile>(mut reader: BlobReader<F>) -> (BlobReader<F>, io::Result<Bytes>) {
    let want = usize::try_from(reader.remaining())
        .unwrap_or(usize::MAX)
        .min(PIECE);
    let mut buf = vec![0u8; want];
    let mut at = 0;
    while at < want {
        match reader.read(buf.get_mut(at..).unwrap_or_default()) {
            Ok(0) => break,
            Ok(n) => at += n,
            Err(e) => return (reader, Err(e)),
        }
    }
    buf.truncate(at);
    (reader, Ok(Bytes::from(buf)))
}

impl<F: doze_fs::fs::FsFile> ByteStream for Outbound<F> {
    fn poll_next(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<io::Result<Bytes>>> {
        loop {
            if let Some(handle) = self.reading.as_mut() {
                let done = match Pin::new(handle).poll(cx) {
                    Poll::Pending => return Poll::Pending,
                    Poll::Ready(done) => done,
                };
                self.reading = None;
                return Poll::Ready(Some(match done {
                    Ok((reader, Ok(bytes))) if !bytes.is_empty() => {
                        self.reader = Some(reader);
                        Ok(bytes)
                    }
                    Ok((_, Ok(_))) => return Poll::Ready(None),
                    Ok((_, Err(e))) => Err(e),
                    Err(e) => Err(io::Error::other(e)),
                }));
            }
            match self.reader.take() {
                Some(reader) if reader.remaining() > 0 => {
                    self.reading = Some(tokio::task::spawn_blocking(move || piece(reader)));
                }
                _ => return Poll::Ready(None),
            }
        }
    }
}

impl<F> Unpin for Outbound<F> {}
