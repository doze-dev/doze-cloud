//! The sent mail, for the SES pages. `/api/v1/ses/<path>` is SES's doze-only address `/_doze/ses/<path>` (docs/aws/ses.md),
//! asked in this process as [`crate::iam`] asks IAM's: it is not an AWS call, so it does not show in Live, and SES is not woken
//! until a page asks.
//!
//! `/mail/<id>` is one message's HTML as a document of its own, for the page's frame: a message is someone else's HTML, so it is
//! never put in the console's own document. Its answer carries its own policy: a sandbox (no script, no same origin, no form),
//! no request to anywhere, and images from the network only when the person asked for them (`?images=yes`).

use aws_wire::service::{WebReply, WebRequest, WebSignature};
use axum::body::Bytes;
use axum::extract::{Path, RawQuery, State};
use axum::http::header::{
    CACHE_CONTROL, CONTENT_SECURITY_POLICY, CONTENT_TYPE, REFERRER_POLICY, X_FRAME_OPTIONS,
};
use axum::http::{HeaderValue, Method, StatusCode};
use axum::response::{IntoResponse, Response};
use serde_json::Value;

use crate::api::{at, error, param};
use crate::state::Shared;

/// A message's frame without images from the network: `data:` and inline (`cid:`) parts only.
pub const FRAME_CSP: &str = "sandbox allow-popups allow-popups-to-escape-sandbox; default-src 'none'; style-src 'unsafe-inline'; font-src data:; img-src data:; frame-ancestors 'self'; base-uri 'none'; form-action 'none'";
/// The same, with the images the person asked to see.
pub const FRAME_CSP_IMAGES: &str = "sandbox allow-popups allow-popups-to-escape-sandbox; default-src 'none'; style-src 'unsafe-inline'; font-src data:; img-src data: http: https:; frame-ancestors 'self'; base-uri 'none'; form-action 'none'";

/// Asks SES's doze-only address; `None` when SES is not in this build.
async fn ask(s: &Shared, method: &str, path: &str, query: String, body: Bytes) -> Option<WebReply> {
    let web = s.facts.api("SES")?.web()?;
    Some(
        web.serve(WebRequest {
            method: method.to_owned(),
            host: "localhost".to_owned(),
            path: format!("/_doze/ses/{path}"),
            query,
            headers: vec![("content-type".to_owned(), "application/json".to_owned())],
            body,
            endpoint: s.facts.endpoint.clone(),
            signature: WebSignature::Unsigned,
        })
        .await,
    )
}

fn not_served() -> Response {
    error(
        StatusCode::NOT_FOUND,
        "NOT_SERVED",
        "SES is not served by this doze-cloud (see --services).",
    )
}

/// `GET`, `POST` and `DELETE /api/v1/ses/{*path}`: SES's own answer, its status and content type kept.
pub async fn pass(
    State(s): State<Shared>,
    method: Method,
    Path(path): Path<String>,
    RawQuery(query): RawQuery,
    body: Bytes,
) -> Response {
    let Some(reply) = ask(&s, method.as_str(), &path, query.unwrap_or_default(), body).await else {
        return not_served();
    };
    let status = StatusCode::from_u16(reply.status).unwrap_or(StatusCode::BAD_GATEWAY);
    let kind = reply
        .headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case("content-type"))
        .and_then(|(_, v)| HeaderValue::from_str(v).ok())
        .unwrap_or(HeaderValue::from_static("application/json; charset=utf-8"));
    let mut res = (status, reply.body).into_response();
    res.headers_mut().insert(CONTENT_TYPE, kind);
    res
}

/// `GET /mail/{id}`: the message's HTML (its text, when it has no HTML part), under [`FRAME_CSP`].
pub async fn frame(
    State(s): State<Shared>,
    Path(id): Path<String>,
    RawQuery(query): RawQuery,
) -> Response {
    let images = param(query.as_deref(), "images") == Some("yes");
    let path = format!("messages/{}", encode(&id));
    let Some(reply) = ask(&s, "GET", &path, String::new(), Bytes::new()).await else {
        return not_served();
    };
    if reply.status != 200 {
        return (StatusCode::NOT_FOUND, "no such message\n").into_response();
    }
    let v: Value = serde_json::from_slice(&reply.body).unwrap_or(Value::Null);
    let parsed = at(&v, "message");
    let html = match (at(parsed, "html").as_str(), at(parsed, "text").as_str()) {
        (Some(h), _) if images => links_out(h),
        (Some(h), _) => format!("{BLOCKED}{}", links_out(&unloaded(h))),
        (None, Some(t)) => format!(
            "<pre style=\"white-space:pre-wrap;font:13px/1.5 ui-monospace,monospace;margin:16px\">{}</pre>",
            escape(t)
        ),
        (None, None) => String::new(),
    };
    let mut res = (StatusCode::OK, html).into_response();
    let h = res.headers_mut();
    h.insert(
        CONTENT_TYPE,
        HeaderValue::from_static("text/html; charset=utf-8"),
    );
    let csp = if images { FRAME_CSP_IMAGES } else { FRAME_CSP };
    h.insert(CONTENT_SECURITY_POLICY, HeaderValue::from_static(csp));
    h.insert(X_FRAME_OPTIONS, HeaderValue::from_static("SAMEORIGIN"));
    h.insert(REFERRER_POLICY, HeaderValue::from_static("no-referrer"));
    h.insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    res
}

/// A path segment: the id's characters that are not unreserved, percent-encoded.
fn encode(s: &str) -> String {
    s.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                (b as char).to_string()
            }
            _ => format!("%{b:02X}"),
        })
        .collect()
}

/// The HTML with its images from the network left unloaded: each `src` or `background` attribute whose value is an `http:`,
/// `https:` or `//` address is renamed `data-src` (`data-background`), so the frame asks for none of them and the browser logs no
/// refusal of the policy, which still stands behind it (a CSS `url()` is refused by it).
/// How an image held back shows: a dashed box with its alt text, at its own size or a line high. (Browsers move a `<style>`
/// before `<html>` into the head.)
const BLOCKED: &str = "<style>img[data-src]{border:1px dashed #b8b8b8;border-radius:6px;color:#8a8a8a;font:12px/1.6 sans-serif;padding:3px 10px;width:auto!important;height:auto!important;box-sizing:border-box}</style>";

fn unloaded(html: &str) -> String {
    let lower = html.to_ascii_lowercase();
    let mut out = String::with_capacity(html.len() + 64);
    let mut from = 0;
    for (at, _) in lower.match_indices('=') {
        let before = lower.get(..at).unwrap_or_default().trim_end();
        let Some(name) = ["src", "background"].into_iter().find(|n| {
            before.ends_with(n)
                && before
                    .len()
                    .checked_sub(n.len() + 1)
                    .and_then(|i| before.as_bytes().get(i))
                    .is_some_and(u8::is_ascii_whitespace)
        }) else {
            continue;
        };
        let value = lower.get(at + 1..).unwrap_or_default().trim_start();
        let value = value.trim_start_matches(['"', '\'']).trim_start();
        if !(value.starts_with("http:") || value.starts_with("https:") || value.starts_with("//")) {
            continue;
        }
        let start = before.len().saturating_sub(name.len());
        out.push_str(html.get(from..start).unwrap_or_default());
        out.push_str("data-");
        from = start;
    }
    out.push_str(html.get(from..).unwrap_or_default());
    out
}

/// The HTML with each link (`<a ` and `<area `) opening in a new tab with no referrer and no opener: a click leaves the message
/// open in the console. The attributes go first in the tag, so they win over any `target` or `rel` the message gave (an HTML
/// parser keeps the first of a repeated attribute).
fn links_out(html: &str) -> String {
    const ADD: &str = r#" target="_blank" rel="noopener noreferrer""#;
    let lower = html.to_ascii_lowercase();
    let mut out = String::with_capacity(html.len() + 64);
    let mut from = 0;
    for (at, _) in lower.match_indices('<') {
        let rest = lower.get(at + 1..).unwrap_or_default();
        let Some(tag) = ["a", "area"].into_iter().find(|t| {
            rest.starts_with(t)
                && rest
                    .as_bytes()
                    .get(t.len())
                    .is_some_and(u8::is_ascii_whitespace)
        }) else {
            continue;
        };
        let end = at + 1 + tag.len();
        out.push_str(html.get(from..end).unwrap_or_default());
        out.push_str(ADD);
        from = end;
    }
    out.push_str(html.get(from..).unwrap_or_default());
    out
}

/// Text as HTML.
fn escape(t: &str) -> String {
    t.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_frame_without_images_asks_nothing_of_the_network() {
        for csp in [FRAME_CSP, FRAME_CSP_IMAGES] {
            assert!(csp.starts_with("sandbox "), "{csp}");
            assert!(
                !csp.contains("allow-scripts") && !csp.contains("allow-same-origin"),
                "{csp}"
            );
            assert!(csp.contains("default-src 'none'"), "{csp}");
        }
        assert!(!FRAME_CSP.contains("http"));
        assert!(FRAME_CSP_IMAGES.contains("img-src data: http: https:"));
    }

    #[test]
    fn text_is_escaped_and_ids_are_encoded() {
        assert_eq!(escape("<b>&"), "&lt;b&gt;&amp;");
        assert_eq!(encode("0100-ab/../x"), "0100-ab%2F..%2Fx");
    }

    #[test]
    fn remote_images_are_left_unloaded_and_the_rest_kept() {
        let html = r#"<img SRC="https://t.example/p.gif"><img src = '//cdn/x.png'><img src="cid:logo"><img src=data:image/png;base64,AA><td background=http://x/y.png><a href="https://shop.example">"#;
        assert_eq!(
            unloaded(html),
            r#"<img data-SRC="https://t.example/p.gif"><img data-src = '//cdn/x.png'><img src="cid:logo"><img src=data:image/png;base64,AA><td data-background=http://x/y.png><a href="https://shop.example">"#
        );
        assert_eq!(unloaded("no images"), "no images");
    }

    #[test]
    fn links_open_in_a_new_tab_with_no_referrer_and_win_over_the_message_s_own() {
        let html = r#"<p><a href="https://web.market.doze/verify?t=7f3a">Verify email</a> <A
HREF='https://x' target="_self" rel="opener">X</A><abbr title="a">a</abbr><area href="/m"><a>no link</a></p>"#;
        assert_eq!(
            links_out(html),
            r#"<p><a target="_blank" rel="noopener noreferrer" href="https://web.market.doze/verify?t=7f3a">Verify email</a> <A target="_blank" rel="noopener noreferrer"
HREF='https://x' target="_self" rel="opener">X</A><abbr title="a">a</abbr><area target="_blank" rel="noopener noreferrer" href="/m"><a>no link</a></p>"#
        );
        assert_eq!(links_out("plain <b>text</b>"), "plain <b>text</b>");
        // After the images are left unloaded, the links are still rewritten (both passes, one answer).
        assert_eq!(
            links_out(&unloaded(
                r#"<a href="https://s"><img src="https://t/p.gif"></a>"#
            )),
            r#"<a target="_blank" rel="noopener noreferrer" href="https://s"><img data-src="https://t/p.gif"></a>"#
        );
    }
}
