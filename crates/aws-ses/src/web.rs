//! The doze address for sent mail (doze only, not AWS), on the main listener: unsigned, and guarded as every `/_doze/` address is
//! (`aws_wire::local::guard`: under `--auth verify` it needs the secret key in `X-Doze-Key`).
//!
//! | Request | What |
//! |---|---|
//! | `GET /_doze/ses/messages?to=&from=&subject=&q=&since=&region=&limit=` | sent messages, newest first |
//! | `DELETE /_doze/ses/messages` (same filters) | removes them; answers how many |
//! | `GET /_doze/ses/recipients` (same filters; `limit` = most addresses) | each recipient: count, newest; newest first |
//! | `GET /_doze/ses/messages/<id>` | one, parsed: headers, text, HTML, attachments, events, relay, raw |
//! | `GET /_doze/ses/messages/<id>/raw` | its bytes (`message/rfc822`) |
//! | `GET /_doze/ses/messages/<id>/attachments/<n>` | one attachment's bytes |
//! | `POST /_doze/ses/messages/<id>/bounce` `{"recipient", "bounceType"}` | a bounce from that recipient |
//! | `POST /_doze/ses/messages/<id>/complaint` `{"recipient"}` | a complaint from that recipient |
//! | `GET /_doze/ses/unsubscribe?list=&address=&topic=` | the unsubscribe link list management adds |
//! | `GET /_doze/ses/settings` | the sandbox, the bounds, the relay (never its password) |

use aws_wire::service::{WebReply, WebRequest};
use serde_json::Value;

use crate::Shared;
use crate::core::Ask;
use crate::local::{LocalCall, refusal};
use crate::mail::Filter;

pub(crate) const PATH: &str = "/_doze/ses/";
/// The most messages one list answers.
const MAX_LIST: usize = 1000;

fn reply(v: &Value) -> WebReply {
    let status = v
        .get("status")
        .and_then(Value::as_u64)
        .and_then(|s| u16::try_from(s).ok())
        .unwrap_or(200);
    let mut body = v.clone();
    if let Some(o) = body.as_object_mut() {
        o.remove("status");
    }
    aws_wire::local::reply(status, &body)
}

fn bytes(kind: &str, data: Vec<u8>) -> WebReply {
    WebReply {
        status: 200,
        headers: vec![
            ("content-type".to_owned(), kind.to_owned()),
            ("cache-control".to_owned(), "no-store".to_owned()),
            ("x-content-type-options".to_owned(), "nosniff".to_owned()),
            ("content-disposition".to_owned(), "attachment".to_owned()),
        ],
        body: data.into(),
    }
}

fn decode(s: &str) -> String {
    aws_core::uri::decode_str(s).map_or_else(|| s.to_owned(), std::borrow::Cow::into_owned)
}

/// The list filters a query string gives.
fn filter(query: &str) -> Result<Filter, Value> {
    let form = aws_wire::query::parse_form(query);
    let text = |k: &str| form.get(k).filter(|v| !v.is_empty()).cloned();
    let since_ms = match text("since") {
        None => None,
        Some(s) => Some(since(&s).ok_or_else(|| {
            refusal(
                400,
                "InvalidParameterValue",
                "since must be a time (2026-12-10T09:00:00Z) or milliseconds since 1970.",
            )
        })?),
    };
    let limit = match text("limit") {
        None => None,
        Some(n) => Some(
            n.parse::<usize>()
                .ok()
                .filter(|n| (1..=MAX_LIST).contains(n))
                .ok_or_else(|| {
                    refusal(
                        400,
                        "InvalidParameterValue",
                        "limit must be between 1 and 1000.",
                    )
                })?,
        ),
    };
    Ok(Filter {
        to: text("to"),
        from: text("from"),
        subject: text("subject"),
        q: text("q").filter(|q| !q.trim().is_empty()),
        since_ms,
        region: text("region"),
        limit,
    })
}

/// A time as milliseconds or as ISO 8601.
fn since(s: &str) -> Option<i64> {
    s.parse::<i64>()
        .ok()
        .or_else(|| aws_core::time::parse_rfc3339(s).map(|secs| secs * 1000))
}

/// The question a request asks.
pub(crate) fn route(request: &WebRequest) -> Result<LocalCall, Value> {
    let rest = request
        .path
        .strip_prefix(PATH)
        .unwrap_or_default()
        .trim_end_matches('/');
    let parts: Vec<String> = rest.split('/').map(decode).collect();
    let parts: Vec<&str> = parts.iter().map(String::as_str).collect();
    let body: Value = serde_json::from_slice(&request.body).unwrap_or(Value::Null);
    let field = |k: &str| body.get(k).and_then(Value::as_str).map(str::to_owned);
    match (request.method.as_str(), parts.as_slice()) {
        ("GET", ["messages"]) => Ok(LocalCall::List(filter(&request.query)?)),
        ("GET", ["recipients"]) => Ok(LocalCall::Recipients(filter(&request.query)?)),
        ("DELETE", ["messages"]) => Ok(LocalCall::Delete(filter(&request.query)?)),
        ("GET", ["messages", id]) => Ok(LocalCall::Get((*id).to_owned())),
        ("GET", ["messages", id, "raw"]) => Ok(LocalCall::Raw((*id).to_owned())),
        ("GET", ["messages", id, "attachments", n]) => {
            let n = n.parse().map_err(|_| {
                refusal(
                    400,
                    "InvalidParameterValue",
                    "The attachment number is not a number.",
                )
            })?;
            Ok(LocalCall::Attachment((*id).to_owned(), n))
        }
        ("POST", ["messages", id, kind @ ("bounce" | "complaint")]) => {
            let recipient = field("recipient")
                .ok_or_else(|| refusal(400, "MissingParameter", "Name the recipient."))?;
            let bounce = (*kind == "bounce")
                .then(|| field("bounceType").unwrap_or_else(|| "Permanent".to_owned()));
            Ok(LocalCall::Simulate {
                id: (*id).to_owned(),
                recipient,
                bounce,
            })
        }
        ("GET" | "POST", ["unsubscribe"]) => {
            let form = aws_wire::query::parse_form(&request.query);
            let get = |k: &str| form.get(k).cloned();
            let (Some(list), Some(address)) = (get("list"), get("address")) else {
                return Err(refusal(
                    400,
                    "MissingParameter",
                    "An unsubscribe link names a list and an address.",
                ));
            };
            Ok(LocalCall::Unsubscribe {
                list,
                topic: get("topic"),
                address,
            })
        }
        ("GET", ["settings"]) => Ok(LocalCall::Settings),
        _ => Err(refusal(
            404,
            "UnknownOperation",
            &format!(
                "doze has no SES address {} {}: see docs/aws/ses.md.",
                request.method, request.path
            ),
        )),
    }
}

/// Answers a request to the doze address.
pub(crate) async fn serve(shared: &Shared, request: &WebRequest) -> WebReply {
    let call = match route(request) {
        Ok(call) => call,
        Err(refusal) => return reply(&refusal),
    };
    let answer = shared.ask(Ask::Local(Box::new(call))).await;
    if let Some((kind, data)) = answer.file {
        return bytes(&kind, data);
    }
    match answer.reply {
        Ok(v) => reply(&v),
        Err(e) => reply(&refusal(e.status, &e.code, &e.message)),
    }
}
