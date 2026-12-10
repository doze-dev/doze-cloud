//! One embedded file as an HTTP answer (the console's bundle, `crate::web`): an ETag and its 304, a cache rule.
//! Text is embedded packed, zstd against the bundle's trained dictionary (written by the bundle's build script: a file and the
//! dictionary are 19% smaller than the same file as gzip, docs/port/weight.md, "Trim pass 2"), and unpacked for each answer
//! (ruzstd, already in the binary for DynamoDB's imports). No browser can read a frame packed against a dictionary of ours,
//! and the console is served on loopback, where the bytes cost nothing, so every client gets the file itself: there is no
//! `Content-Encoding` to negotiate. A `Range` is ignored: the whole file is the answer and `Accept-Ranges: none` says so.

use std::borrow::Cow;
use std::io::Read;

use axum::http::header::{ACCEPT_RANGES, CACHE_CONTROL, CONTENT_TYPE, ETAG, IF_NONE_MATCH};
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};

/// A file ready to serve.
#[derive(Debug)]
pub struct Served {
    pub content_type: &'static str,
    /// What is in the binary: a zstd frame when `packed`, else the file as it is.
    pub bytes: &'static [u8],
    /// `bytes` are a zstd frame, packed against [`crate::web::DICTIONARY`] (or against none: a frame names its dictionary).
    pub packed: bool,
}

impl Served {
    /// The file itself: the embedded bytes, unpacked when they are packed.
    #[must_use]
    pub fn inflated(&self) -> Option<Cow<'static, [u8]>> {
        if !self.packed {
            return Some(Cow::Borrowed(self.bytes));
        }
        unpack(self.bytes).map(Cow::Owned)
    }
}

/// A zstd frame unpacked, with the bundle's dictionary on hand for a frame that names it. The dictionary's tables are made
/// for each file and dropped with it: nothing of the bundle stays in memory between answers.
fn unpack(frame: &'static [u8]) -> Option<Vec<u8>> {
    let mut decoder = ruzstd::decoding::FrameDecoder::new();
    if let Ok(dict) = ruzstd::decoding::Dictionary::decode_dict(crate::web::DICTIONARY) {
        decoder.add_dict(dict).ok()?;
    }
    let mut out = Vec::new();
    ruzstd::decoding::StreamingDecoder::new_with_decoder(frame, decoder)
        .ok()?
        .read_to_end(&mut out)
        .ok()?;
    Some(out)
}

/// Whether the request's `If-None-Match` names `tag` (or is `*`): the browser already has this.
#[must_use]
pub fn has_tag(headers: &HeaderMap, tag: &str) -> bool {
    headers
        .get(IF_NONE_MATCH)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| {
            v.split(',')
                .map(str::trim)
                .any(|t| t == "*" || t.trim_start_matches("W/") == tag)
        })
}

/// One embedded file as an answer: the file itself (unpacked when packed), or a 304 for a tag the client already has, which
/// unpacks nothing. `name` makes the ETag; `cache` is the Cache-Control.
#[must_use]
pub fn packed(f: &Served, name: &str, cache: &'static str, headers: &HeaderMap) -> Response {
    let tag = format!("\"{name}\"");
    let mut res = if has_tag(headers, &tag) {
        StatusCode::NOT_MODIFIED.into_response()
    } else {
        match f.inflated() {
            Some(Cow::Borrowed(b)) => ([(CONTENT_TYPE, f.content_type)], b).into_response(),
            Some(Cow::Owned(b)) => ([(CONTENT_TYPE, f.content_type)], b).into_response(),
            None => return StatusCode::INTERNAL_SERVER_ERROR.into_response(),
        }
    };
    let h = res.headers_mut();
    h.insert(CACHE_CONTROL, HeaderValue::from_static(cache));
    h.insert(ACCEPT_RANGES, HeaderValue::from_static("none"));
    if let Ok(v) = HeaderValue::from_str(&tag) {
        h.insert(ETAG, v);
    }
    res
}

/// `GET /healthz`.
pub async fn health() -> &'static str {
    "ok\n"
}

#[cfg(test)]
mod tests {
    use super::*;

    fn with(name: &str, value: &str) -> HeaderMap {
        let mut h = HeaderMap::new();
        h.insert(
            axum::http::HeaderName::from_bytes(name.as_bytes()).unwrap_or(IF_NONE_MATCH),
            HeaderValue::from_str(value).unwrap_or(HeaderValue::from_static("")),
        );
        h
    }

    #[test]
    fn a_tag_the_browser_holds_is_matched_weak_or_strong_or_star() {
        assert!(has_tag(&with("if-none-match", "\"a\""), "\"a\""));
        assert!(has_tag(&with("if-none-match", "W/\"a\", \"b\""), "\"a\""));
        assert!(has_tag(&with("if-none-match", "*"), "\"a\""));
        assert!(!has_tag(&with("if-none-match", "\"b\""), "\"a\""));
        assert!(!has_tag(&HeaderMap::new(), "\"a\""));
    }
}
