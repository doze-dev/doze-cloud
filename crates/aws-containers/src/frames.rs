//! A container's output as the Docker Engine API sends it without a terminal: frames of an 8-byte header (the stream: 1 stdout,
//! 2 stderr; three zero bytes; the length, big-endian) and the bytes. A stream that does not start like one (a container with a
//! terminal) is passed on whole, as stdout.

use bytes::{Buf, Bytes, BytesMut};

use crate::api::Output;

/// Cuts the bytes as they arrive into frames.
#[derive(Debug, Default)]
pub(crate) struct Decoder {
    buf: BytesMut,
    raw: Option<bool>,
}

impl Decoder {
    /// Takes the next bytes; the whole frames they complete.
    pub(crate) fn push(&mut self, bytes: &[u8]) -> Vec<(Output, Bytes)> {
        self.buf.extend_from_slice(bytes);
        let mut out = Vec::new();
        if self.raw.is_none() && !self.buf.is_empty() {
            self.raw = Some(!looks_framed(&self.buf));
        }
        if self.raw == Some(true) {
            if !self.buf.is_empty() {
                out.push((Output::Stdout, self.buf.split().freeze()));
            }
            return out;
        }
        while let Some(header) = self.buf.get(..8) {
            let stream = header.first().copied().unwrap_or(1);
            let len = header
                .get(4..8)
                .and_then(|b| <[u8; 4]>::try_from(b).ok())
                .map_or(0, u32::from_be_bytes);
            let len = usize::try_from(len).unwrap_or(usize::MAX);
            if self.buf.len() < 8 + len {
                break;
            }
            self.buf.advance(8);
            let body = self.buf.split_to(len).freeze();
            let which = if stream == 2 {
                Output::Stderr
            } else {
                Output::Stdout
            };
            out.push((which, body));
        }
        out
    }
}

/// Whether the first bytes are a frame header (a stream byte of 0 to 2, then three zeros); fewer than four bytes are given the
/// benefit of the doubt.
fn looks_framed(b: &[u8]) -> bool {
    let first = b.first().copied().unwrap_or(0) <= 2;
    first && b.iter().skip(1).take(3).all(|x| *x == 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(stream: u8, body: &[u8]) -> Vec<u8> {
        let mut v = vec![stream, 0, 0, 0];
        v.extend_from_slice(&u32::try_from(body.len()).unwrap().to_be_bytes());
        v.extend_from_slice(body);
        v
    }

    #[test]
    fn frames_are_cut_across_reads_and_sorted_by_stream() {
        let mut all = frame(1, b"hello\n");
        all.extend(frame(2, b"oops\n"));
        all.extend(frame(1, b""));
        let mut d = Decoder::default();
        let mut got = Vec::new();
        for piece in all.chunks(3) {
            got.extend(d.push(piece));
        }
        assert_eq!(
            got,
            vec![
                (Output::Stdout, Bytes::from_static(b"hello\n")),
                (Output::Stderr, Bytes::from_static(b"oops\n")),
                (Output::Stdout, Bytes::new()),
            ]
        );
    }

    #[test]
    fn a_terminal_stream_is_passed_on_whole() {
        let mut d = Decoder::default();
        assert_eq!(
            d.push(b"plain text\n"),
            vec![(Output::Stdout, Bytes::from_static(b"plain text\n"))]
        );
        assert_eq!(
            d.push(b"more"),
            vec![(Output::Stdout, Bytes::from_static(b"more"))]
        );
    }
}
