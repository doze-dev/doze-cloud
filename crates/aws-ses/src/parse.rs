//! Reading a message: the envelope of a raw send (From, To, Cc, Bcc, Subject), the message as it is kept (SES's Message-ID put
//! in, the Bcc header taken out), and the parsed view the test endpoint and the console show.

use mail_parser::{AddressList, Message, MessageParser};
use serde_json::{Value, json};

/// What a message's own headers say.
#[derive(Clone, Debug, Default)]
pub(crate) struct Envelope {
    pub(crate) from: Vec<String>,
    pub(crate) to: Vec<String>,
    pub(crate) cc: Vec<String>,
    pub(crate) bcc: Vec<String>,
    pub(crate) reply_to: Vec<String>,
    pub(crate) subject: String,
    /// Every header of the root, name and value as written (folds unfolded).
    pub(crate) headers: Vec<(String, String)>,
}

fn parse(raw: &[u8]) -> Option<Message<'_>> {
    MessageParser::new().parse(raw)
}

fn addresses(list: Option<AddressList<'_>>) -> Vec<String> {
    let Some(list) = list else {
        return Vec::new();
    };
    list.mailboxes()
        .filter_map(|m| {
            let addr = m.address()?;
            Some(match m.name() {
                Some(n) if !n.is_empty() => format!("{n} <{addr}>"),
                _ => addr.to_owned(),
            })
        })
        .collect()
}

/// A header's value as written, its folds unfolded.
fn unfolded(raw: &[u8]) -> String {
    String::from_utf8_lossy(raw)
        .replace("\r\n", "")
        .replace('\n', "")
        .trim()
        .to_owned()
}

/// The envelope of `raw`, or `None` when it is not a message at all.
pub(crate) fn envelope(raw: &[u8]) -> Option<Envelope> {
    let m = parse(raw)?;
    let h = m.headers();
    let headers = h
        .iter()
        .map(|x| (x.raw_name().to_owned(), unfolded(x.raw_value())))
        .collect();
    Some(Envelope {
        from: addresses(h.from()),
        to: addresses(h.to()),
        cc: addresses(h.cc()),
        bcc: addresses(h.bcc()),
        reply_to: addresses(h.reply_to()),
        subject: h.subject().unwrap_or_default().to_owned(),
        headers,
    })
}

/// `raw` as SES sends it: its own `Message-ID` and any `Bcc` header removed, SES's `Message-ID` first, a `Date` when it has none.
pub(crate) fn as_sent(raw: &[u8], message_id: &str, date: &str) -> Vec<u8> {
    let Some(m) = parse(raw) else {
        return raw.to_vec();
    };
    let h = m.headers();
    let mut cut: Vec<(usize, usize)> = h
        .iter()
        .filter(|x| {
            let n = x.raw_name();
            n.eq_ignore_ascii_case("bcc") || n.eq_ignore_ascii_case("message-id")
        })
        .map(|x| (x.offset_field() as usize, x.offset_end() as usize))
        .collect();
    cut.sort_unstable();
    let has_date = h.iter().any(|x| x.raw_name().eq_ignore_ascii_case("date"));
    let mut out = format!("Message-ID: <{message_id}@email.amazonses.com>\r\n").into_bytes();
    if !has_date {
        out.extend_from_slice(format!("Date: {date}\r\n").as_bytes());
    }
    let mut at = 0;
    for (start, end) in cut {
        out.extend_from_slice(raw.get(at..start.max(at)).unwrap_or_default());
        at = end.max(at);
    }
    out.extend_from_slice(raw.get(at..).unwrap_or_default());
    out
}

/// The decoded bytes of every attachment (the virus check reads them).
pub(crate) fn attachment_bytes(raw: &[u8]) -> Vec<Vec<u8>> {
    parse(raw).map_or_else(Vec::new, |m| {
        m.attachments().map(|p| p.decoded().into_owned()).collect()
    })
}

/// The message as the test endpoint and the console show it: headers, the text and HTML bodies, and each attachment's metadata.
pub(crate) fn view(raw: &[u8]) -> Value {
    let Some(m) = parse(raw) else {
        return json!({"headers": [], "text": null, "html": null, "attachments": []});
    };
    let headers: Vec<Value> = m
        .headers()
        .iter()
        .map(|x| json!({"name": x.raw_name(), "value": unfolded(x.raw_value())}))
        .collect();
    let attachments: Vec<Value> = m
        .attachments()
        .enumerate()
        .map(|(i, p)| {
            let kind = p.content_type().map(|c| match c.subtype() {
                Some(s) => format!("{}/{s}", c.ctype()),
                None => c.ctype().to_owned(),
            });
            json!({
                "index": i,
                "filename": p.attachment_name(),
                "contentType": kind,
                "size": p.decoded_len(),
                "contentId": p.content_id(),
                "inline": p.is_inline(),
            })
        })
        .collect();
    json!({
        "headers": headers,
        "text": m.body_text(0),
        "html": m.body_html(0).filter(|_| m.html_body().any(|p| p.is_content_type("text", "html"))),
        "attachments": attachments,
    })
}

/// Attachment `index` of the message: its name, type and bytes.
pub(crate) fn attachment(raw: &[u8], index: usize) -> Option<(String, String, Vec<u8>)> {
    let m = parse(raw)?;
    let p = m.attachments().nth(index)?;
    let kind = p.content_type().map_or_else(
        || "application/octet-stream".to_owned(),
        |c| match c.subtype() {
            Some(s) => format!("{}/{s}", c.ctype()),
            None => c.ctype().to_owned(),
        },
    );
    let name = p.attachment_name().unwrap_or("attachment").to_owned();
    Some((name, kind, p.decoded().into_owned()))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    const RAW: &[u8] = b"From: Shop <shop@example.com>\r\nTo: ann@example.com, Bob <bob@example.com>\r\nBcc: hidden@example.com\r\nMessage-ID: <mine@x>\r\nSubject: =?UTF-8?B?Q2Fmw6k=?=\r\n\r\nHello\r\n";

    #[test]
    fn the_envelope_is_read_from_the_headers() {
        let e = envelope(RAW).unwrap();
        assert_eq!(e.from, vec!["Shop <shop@example.com>"]);
        assert_eq!(e.to, vec!["ann@example.com", "Bob <bob@example.com>"]);
        assert_eq!(e.bcc, vec!["hidden@example.com"]);
        assert_eq!(e.subject, "Café");
    }

    #[test]
    fn as_sent_drops_bcc_and_takes_ses_message_id() {
        let sent =
            String::from_utf8(as_sent(RAW, "abc", "Tue, 14 Nov 2023 22:13:20 +0000")).unwrap();
        assert!(sent.starts_with("Message-ID: <abc@email.amazonses.com>\r\nDate: Tue"));
        assert!(!sent.contains("Bcc"));
        assert!(!sent.contains("mine@x"));
        assert!(sent.contains("To: ann@example.com"));
        assert!(sent.ends_with("Hello\r\n"));
    }
}
