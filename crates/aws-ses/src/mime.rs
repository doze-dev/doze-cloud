//! The message SES builds from a simple or templated send: headers (non-ASCII words encoded as RFC 2047 says), a text and an HTML
//! part as `multipart/alternative`, inline parts under `multipart/related`, attachments under `multipart/mixed`, CRLF line ends.
//! Text is 7-bit when it can be, else quoted-printable; attachments are base64 in 76-column lines.

use std::fmt::Write as _;

/// One attachment, its bytes decoded.
#[derive(Clone, Debug, Default)]
pub(crate) struct Attachment {
    pub(crate) name: String,
    pub(crate) content_type: String,
    pub(crate) data: Vec<u8>,
    /// Shown in the body (`INLINE`, with a `Content-ID` the HTML refers to) rather than attached.
    pub(crate) inline: bool,
    pub(crate) content_id: Option<String>,
    pub(crate) description: Option<String>,
}

/// What a simple send says: the parts the API gave, before they are a message.
#[derive(Clone, Debug, Default)]
pub(crate) struct Simple {
    pub(crate) subject: String,
    pub(crate) text: Option<String>,
    pub(crate) html: Option<String>,
    /// Headers the caller added (`Headers` in v2), in order.
    pub(crate) headers: Vec<(String, String)>,
    pub(crate) attachments: Vec<Attachment>,
}

/// The envelope headers SES writes above the content.
#[derive(Clone, Debug, Default)]
pub(crate) struct Head {
    pub(crate) message_id: String,
    pub(crate) date: String,
    pub(crate) from: String,
    pub(crate) to: Vec<String>,
    pub(crate) cc: Vec<String>,
    pub(crate) reply_to: Vec<String>,
    /// Headers SES adds itself (`List-Unsubscribe`).
    pub(crate) extra: Vec<(String, String)>,
}

/// The whole message.
pub(crate) fn build(head: &Head, m: &Simple, seed: &str) -> Vec<u8> {
    let mut out = String::new();
    if !head.from.is_empty() {
        header(
            &mut out,
            "From",
            &address_list(std::slice::from_ref(&head.from)),
        );
    }
    if !head.to.is_empty() {
        header(&mut out, "To", &address_list(&head.to));
    }
    if !head.cc.is_empty() {
        header(&mut out, "Cc", &address_list(&head.cc));
    }
    if !head.reply_to.is_empty() {
        header(&mut out, "Reply-To", &address_list(&head.reply_to));
    }
    header(&mut out, "Subject", &encode_words(&m.subject));
    if !head.message_id.is_empty() {
        header(
            &mut out,
            "Message-ID",
            &format!("<{}@email.amazonses.com>", head.message_id),
        );
    }
    if !head.date.is_empty() {
        header(&mut out, "Date", &head.date);
    }
    for (n, v) in m.headers.iter().chain(&head.extra) {
        header(&mut out, n, &encode_words(v));
    }
    header(&mut out, "MIME-Version", "1.0");
    let mut n = 0;
    out.push_str(&body(m, seed, &mut n));
    out.into_bytes()
}

/// The content below the envelope headers: its `Content-Type` and the rest.
fn body(m: &Simple, seed: &str, n: &mut u32) -> String {
    let (inline, attached): (Vec<&Attachment>, Vec<&Attachment>) =
        m.attachments.iter().partition(|a| a.inline);
    let mut part = alternative(m, seed, n);
    if !inline.is_empty() {
        let mut parts = vec![part];
        parts.extend(inline.iter().map(|a| attachment(a)));
        part = multipart("related", &parts, seed, n);
    }
    if !attached.is_empty() {
        let mut parts = vec![part];
        parts.extend(attached.iter().map(|a| attachment(a)));
        part = multipart("mixed", &parts, seed, n);
    }
    part
}

/// The text and HTML: one part when there is one, `multipart/alternative` when there are both (text first, as RFC 2046 orders them).
fn alternative(m: &Simple, seed: &str, n: &mut u32) -> String {
    match (&m.text, &m.html) {
        (Some(t), Some(h)) => multipart(
            "alternative",
            &[text_part("plain", t), text_part("html", h)],
            seed,
            n,
        ),
        (None, Some(h)) => text_part("html", h),
        (Some(t), None) => text_part("plain", t),
        (None, None) => text_part("plain", ""),
    }
}

fn multipart(kind: &str, parts: &[String], seed: &str, n: &mut u32) -> String {
    *n += 1;
    let boundary = format!("----=_Part_{n}_{seed}");
    let mut out = format!("Content-Type: multipart/{kind}; \r\n\tboundary=\"{boundary}\"\r\n\r\n");
    for p in parts {
        let _ = write!(out, "--{boundary}\r\n{p}\r\n");
    }
    let _ = write!(out, "--{boundary}--\r\n");
    out
}

fn text_part(sub: &str, text: &str) -> String {
    let text = crlf(text);
    let plain = text.is_ascii() && text.split("\r\n").all(|l| l.len() <= 998);
    if plain {
        return format!(
            "Content-Type: text/{sub}; charset=UTF-8\r\nContent-Transfer-Encoding: 7bit\r\n\r\n{text}"
        );
    }
    format!(
        "Content-Type: text/{sub}; charset=UTF-8\r\nContent-Transfer-Encoding: quoted-printable\r\n\r\n{}",
        quoted_printable(text.as_bytes())
    )
}

fn attachment(a: &Attachment) -> String {
    let name = encode_words(&a.name).replace('"', "'");
    let kind = if a.content_type.is_empty() {
        "application/octet-stream"
    } else {
        &a.content_type
    };
    let disposition = if a.inline { "inline" } else { "attachment" };
    let mut out = format!(
        "Content-Type: {kind}; name=\"{name}\"\r\nContent-Disposition: {disposition}; filename=\"{name}\"\r\nContent-Transfer-Encoding: base64\r\n"
    );
    if let Some(id) = &a.content_id {
        let id = id.trim_matches(|c| c == '<' || c == '>');
        let _ = write!(out, "Content-ID: <{id}>\r\n");
    }
    if let Some(d) = &a.description {
        let _ = write!(out, "Content-Description: {}\r\n", encode_words(d));
    }
    out.push_str("\r\n");
    let encoded = aws_core::base64::encode(&a.data);
    for chunk in encoded.as_bytes().chunks(76) {
        out.push_str(std::str::from_utf8(chunk).unwrap_or_default());
        out.push_str("\r\n");
    }
    out
}

/// A header line, folded before 78 columns where the value has spaces to fold at.
fn header(out: &mut String, name: &str, value: &str) {
    let mut line = format!("{name}: ");
    let mut width = line.len();
    for (i, word) in value.split(' ').enumerate() {
        if i > 0 {
            if width + 1 + word.len() > 76 && width > name.len() + 2 {
                line.push_str("\r\n ");
                width = 1;
            } else {
                line.push(' ');
                width += 1;
            }
        }
        line.push_str(word);
        width += word.len();
    }
    out.push_str(&line);
    out.push_str("\r\n");
}

/// A list of addresses, each display name encoded when it is not plain ASCII.
fn address_list(list: &[String]) -> String {
    list.iter()
        .map(|a| {
            let addr = crate::address::bare(a);
            match crate::address::display_name(a) {
                Some(name)
                    if name.is_ascii()
                        && !name.contains(|c: char| "()<>[]:;@\\,.\"".contains(c)) =>
                {
                    format!("{name} <{addr}>")
                }
                Some(name) if name.is_ascii() => {
                    format!("\"{}\" <{addr}>", name.replace(['"', '\\'], ""))
                }
                Some(name) => format!("{} <{addr}>", encode_words(&name)),
                None => addr,
            }
        })
        .collect::<Vec<_>>()
        .join(", ")
}

/// Text as RFC 2047 encoded words (`=?UTF-8?B?...?=`) when it is not plain ASCII; each word encodes whole characters and stays under
/// 75 characters.
pub(crate) fn encode_words(text: &str) -> String {
    if text.is_ascii() && !text.contains("=?") && !text.contains(['\r', '\n']) {
        return text.to_owned();
    }
    let mut words = Vec::new();
    let mut chunk = String::new();
    for c in text.chars().filter(|c| *c != '\r' && *c != '\n') {
        if chunk.len() + c.len_utf8() > 45 {
            words.push(format!(
                "=?UTF-8?B?{}?=",
                aws_core::base64::encode(chunk.as_bytes())
            ));
            chunk.clear();
        }
        chunk.push(c);
    }
    if !chunk.is_empty() {
        words.push(format!(
            "=?UTF-8?B?{}?=",
            aws_core::base64::encode(chunk.as_bytes())
        ));
    }
    words.join(" ")
}

/// Line ends as CRLF, whatever the caller used.
fn crlf(text: &str) -> String {
    text.replace("\r\n", "\n")
        .replace('\r', "\n")
        .replace('\n', "\r\n")
}

/// Quoted-printable (RFC 2045): soft line breaks before 76 columns, CRLF kept as line ends.
pub(crate) fn quoted_printable(bytes: &[u8]) -> String {
    let mut out = String::new();
    for (li, line) in bytes.split(|b| *b == b'\n').enumerate() {
        if li > 0 {
            out.push_str("\r\n");
        }
        let line = line.strip_suffix(b"\r").unwrap_or(line);
        let mut width = 0;
        for (i, b) in line.iter().enumerate() {
            let last = i + 1 == line.len();
            let piece = match *b {
                b' ' | b'\t' if last => format!("={b:02X}"),
                b'=' => "=3D".to_owned(),
                33..=126 | b' ' | b'\t' => char::from(*b).to_string(),
                _ => format!("={b:02X}"),
            };
            if width + piece.len() > 75 {
                out.push_str("=\r\n");
                width = 0;
            }
            width += piece.len();
            out.push_str(&piece);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    fn head() -> Head {
        Head {
            message_id: "id-1".into(),
            date: "Tue, 14 Nov 2023 22:13:20 +0000".into(),
            from: "Shop <shop@example.com>".into(),
            to: vec!["ann@example.com".into()],
            ..Head::default()
        }
    }

    #[test]
    fn text_and_html_are_alternatives_and_attachments_are_mixed_in() {
        let m = Simple {
            subject: "Your order".into(),
            text: Some("Hello".into()),
            html: Some("<p>Hello</p>".into()),
            attachments: vec![Attachment {
                name: "a.txt".into(),
                content_type: "text/plain".into(),
                data: b"hi".to_vec(),
                ..Attachment::default()
            }],
            ..Simple::default()
        };
        let raw = String::from_utf8(build(&head(), &m, "x")).unwrap();
        let mixed = raw.find("multipart/mixed").unwrap();
        let alt = raw.find("multipart/alternative").unwrap();
        assert!(mixed < alt);
        assert!(raw.contains("Message-ID: <id-1@email.amazonses.com>\r\n"));
        assert!(raw.contains("From: Shop <shop@example.com>\r\n"));
        assert!(raw.contains("filename=\"a.txt\""));
        assert!(raw.contains("aGk=\r\n"));
        let parsed = mail_parser::MessageParser::default()
            .parse(raw.as_bytes())
            .unwrap();
        assert_eq!(parsed.subject(), Some("Your order"));
        assert_eq!(parsed.body_text(0).as_deref(), Some("Hello"));
        assert_eq!(parsed.body_html(0).as_deref(), Some("<p>Hello</p>"));
        assert_eq!(parsed.attachments().count(), 1);
    }

    #[test]
    fn non_ascii_survives_a_round_trip() {
        let m = Simple {
            subject: "Café — ünïcode ✓ and a subject long enough to need two encoded words".into(),
            text: Some("Grüße\nline two".into()),
            ..Simple::default()
        };
        let raw = build(&head(), &m, "x");
        assert!(raw.is_ascii());
        let parsed = mail_parser::MessageParser::default().parse(&raw).unwrap();
        assert_eq!(parsed.subject(), m.subject.as_str().into());
        assert_eq!(
            parsed.body_text(0).unwrap().replace("\r\n", "\n"),
            "Grüße\nline two"
        );
    }

    #[test]
    fn quoted_printable_breaks_long_lines_softly() {
        let qp = quoted_printable("é".repeat(60).as_bytes());
        assert!(qp.split("\r\n").all(|l| l.len() <= 76));
        assert!(qp.starts_with("=C3=A9"));
    }
}
