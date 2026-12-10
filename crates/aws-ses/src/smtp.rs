//! A minimal SMTP client (RFC 5321), for the relay alone: `EHLO`, `STARTTLS` (required when asked for) or TLS from the first byte,
//! `AUTH PLAIN` or `AUTH LOGIN`, one `MAIL FROM`, a `RCPT TO` per recipient, `DATA` with dot-stuffing, `QUIT`. One message per
//! connection; the whole exchange must finish in two minutes. TLS is the process's (aws-webhook: the OS trust store and
//! `--ca-file`). The password is never written to a log or an error.

use std::time::Duration;

use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncWrite, AsyncWriteExt, BufReader};

use crate::settings::{Relay, Security};

const TIMEOUT: Duration = Duration::from_secs(120);
/// The longest reply line read (RFC 5321: 512 octets; servers write longer).
const MAX_LINE: usize = 8192;

/// Sends `raw` from `from` to `to` through the relay.
///
/// # Errors
/// What went wrong, in words fit for the console (never the password).
pub(crate) async fn send(
    relay: &Relay,
    from: &str,
    to: &[String],
    raw: &[u8],
) -> Result<(), String> {
    let at = format!("{}:{}", relay.host, relay.port);
    tokio::time::timeout(TIMEOUT, exchange(relay, from, to, raw))
        .await
        .map_err(|_| format!("{at} did not finish in {} seconds", TIMEOUT.as_secs()))?
}

async fn exchange(relay: &Relay, from: &str, to: &[String], raw: &[u8]) -> Result<(), String> {
    let at = format!("{}:{}", relay.host, relay.port);
    let tcp = aws_webhook::connect_tcp(&relay.host, relay.port)
        .await
        .map_err(|e| format!("could not connect to {at}: {e}"))?;
    match relay.security {
        Security::Tls => {
            let tls = aws_webhook::tls_wrap(&relay.host, relay.port, tcp)
                .await
                .map_err(|e| e.to_string())?;
            let mut s = BufReader::new(tls);
            greet(&mut s).await?;
            session(&mut s, relay, from, to, raw).await
        }
        Security::None => {
            let mut s = BufReader::new(tcp);
            greet(&mut s).await?;
            session(&mut s, relay, from, to, raw).await
        }
        Security::StartTls => {
            let mut s = BufReader::new(tcp);
            greet(&mut s).await?;
            let offered = ehlo(&mut s).await?;
            if !offered
                .iter()
                .any(|l| l.split_whitespace().next() == Some("STARTTLS"))
            {
                return Err(format!(
                    "{at} does not offer STARTTLS (set the relay's security to tls or none)"
                ));
            }
            command(&mut s, "STARTTLS", 220).await?;
            let tls = aws_webhook::tls_wrap(&relay.host, relay.port, s.into_inner())
                .await
                .map_err(|e| e.to_string())?;
            session(&mut BufReader::new(tls), relay, from, to, raw).await
        }
    }
}

/// The server's greeting.
async fn greet<S: AsyncRead + AsyncWrite + Unpin>(s: &mut BufReader<S>) -> Result<(), String> {
    let (code, text) = reply(s).await?;
    if code != 220 {
        return Err(format!("the server greeted with {code} {}", text.join(" ")));
    }
    Ok(())
}

/// `EHLO`, then authentication and the message.
async fn session<S: AsyncRead + AsyncWrite + Unpin>(
    s: &mut BufReader<S>,
    relay: &Relay,
    from: &str,
    to: &[String],
    raw: &[u8],
) -> Result<(), String> {
    let offered = ehlo(s).await?;
    if let Some(user) = &relay.username {
        auth(
            s,
            &offered,
            user,
            relay.password.as_deref().unwrap_or_default(),
        )
        .await?;
    }
    command(s, &format!("MAIL FROM:<{from}>"), 250).await?;
    for r in to {
        command(s, &format!("RCPT TO:<{r}>"), 250).await?;
    }
    command(s, "DATA", 354).await?;
    write(s, &stuffed(raw)).await?;
    let (code, text) = reply(s).await?;
    if code != 250 {
        return Err(format!(
            "the server refused the message: {code} {}",
            text.join(" ")
        ));
    }
    // WHY: the message is taken; a server that drops the line at QUIT has still taken it.
    drop(command(s, "QUIT", 221).await);
    Ok(())
}

/// `EHLO`; answers the extensions offered, one a line, upper case (`STARTTLS`, `AUTH PLAIN LOGIN`).
async fn ehlo<S: AsyncRead + AsyncWrite + Unpin>(
    s: &mut BufReader<S>,
) -> Result<Vec<String>, String> {
    let text = command(s, "EHLO doze-cloud.local", 250).await?;
    Ok(text
        .iter()
        .skip(1)
        .map(|l| l.to_ascii_uppercase())
        .collect())
}

async fn auth<S: AsyncRead + AsyncWrite + Unpin>(
    s: &mut BufReader<S>,
    offered: &[String],
    user: &str,
    password: &str,
) -> Result<(), String> {
    let plain = offered
        .iter()
        .any(|l| l.starts_with("AUTH") && l.contains("PLAIN"));
    if plain {
        let token = aws_core::base64::encode(format!("\0{user}\0{password}").as_bytes());
        return command(s, &format!("AUTH PLAIN {token}"), 235)
            .await
            .map(drop)
            .map_err(|_| refused_login(user));
    }
    command(s, "AUTH LOGIN", 334).await?;
    command(s, &aws_core::base64::encode(user.as_bytes()), 334).await?;
    command(s, &aws_core::base64::encode(password.as_bytes()), 235)
        .await
        .map(drop)
        .map_err(|_| refused_login(user))
}

fn refused_login(user: &str) -> String {
    format!("the server refused the login of {user}")
}

/// Sends a line and reads the reply, which must carry `want`; answers its lines.
async fn command<S: AsyncRead + AsyncWrite + Unpin>(
    s: &mut BufReader<S>,
    line: &str,
    want: u16,
) -> Result<Vec<String>, String> {
    write(s, format!("{line}\r\n").as_bytes()).await?;
    let (code, text) = reply(s).await?;
    if code != want {
        let verb = line.split_whitespace().next().unwrap_or_default();
        let shown = if verb.eq_ignore_ascii_case("AUTH") || !line.is_ascii() {
            verb
        } else {
            line
        };
        let shown = if want == 235 || want == 334 {
            verb
        } else {
            shown
        };
        return Err(format!(
            "{shown}: the server answered {code} {}",
            text.join(" ")
        ));
    }
    Ok(text)
}

async fn write<S: AsyncRead + AsyncWrite + Unpin>(
    s: &mut BufReader<S>,
    bytes: &[u8],
) -> Result<(), String> {
    let w = s.get_mut();
    w.write_all(bytes)
        .await
        .map_err(|e| format!("the connection broke: {e}"))?;
    w.flush()
        .await
        .map_err(|e| format!("the connection broke: {e}"))
}

/// A reply: its code and the text of each line (`250-a`, `250 b`).
async fn reply<S: AsyncRead + Unpin>(s: &mut BufReader<S>) -> Result<(u16, Vec<String>), String> {
    let mut lines = Vec::new();
    loop {
        let mut line = String::new();
        let n = s
            .read_line(&mut line)
            .await
            .map_err(|e| format!("the connection broke: {e}"))?;
        if n == 0 {
            return Err("the server closed the connection".to_owned());
        }
        if line.len() > MAX_LINE || line.len() < 3 {
            return Err("the server's reply is not SMTP".to_owned());
        }
        let code: u16 = line
            .get(..3)
            .and_then(|c| c.parse().ok())
            .ok_or("the server's reply is not SMTP")?;
        let more = line.as_bytes().get(3) == Some(&b'-');
        lines.push(line.get(4..).unwrap_or_default().trim_end().to_owned());
        if !more {
            return Ok((code, lines));
        }
    }
}

/// The message for `DATA`: CRLF line ends, a dot doubled at the start of a line, and the closing `.`.
pub(crate) fn stuffed(raw: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(raw.len() + 16);
    for line in raw.split(|b| *b == b'\n') {
        let line = line.strip_suffix(b"\r").unwrap_or(line);
        if line.first() == Some(&b'.') {
            out.push(b'.');
        }
        out.extend_from_slice(line);
        out.extend_from_slice(b"\r\n");
    }
    if raw.ends_with(b"\n") {
        out.truncate(out.len().saturating_sub(2));
    }
    out.extend_from_slice(b".\r\n");
    out
}

#[cfg(test)]
mod tests;
