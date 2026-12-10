#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpListener;

use super::*;

#[test]
fn dots_are_doubled_and_the_message_is_closed() {
    assert_eq!(stuffed(b"a\r\n.b\r\n..c"), b"a\r\n..b\r\n...c\r\n.\r\n");
    assert_eq!(stuffed(b"a\nb\n"), b"a\r\nb\r\n.\r\n");
}

/// A server that speaks just enough SMTP, and answers what it was told.
async fn server(listener: TcpListener, refuse_rcpt: bool) -> Vec<String> {
    let (sock, _) = listener.accept().await.unwrap();
    let (read, mut write) = sock.into_split();
    let mut lines = BufReader::new(read).lines();
    let mut said = Vec::new();
    write.write_all(b"220 test ESMTP\r\n").await.unwrap();
    let mut in_data = false;
    while let Some(line) = lines.next_line().await.unwrap() {
        said.push(line.clone());
        let answer: &[u8] = if in_data {
            if line != "." {
                continue;
            }
            in_data = false;
            b"250 2.0.0 queued\r\n"
        } else if line.starts_with("EHLO") {
            b"250-test\r\n250-AUTH PLAIN LOGIN\r\n250 8BITMIME\r\n"
        } else if line.starts_with("AUTH PLAIN") {
            b"235 ok\r\n"
        } else if line.starts_with("RCPT") && refuse_rcpt {
            b"550 5.1.1 no such user\r\n"
        } else if line == "DATA" {
            in_data = true;
            b"354 go\r\n"
        } else if line == "QUIT" {
            write.write_all(b"221 bye\r\n").await.unwrap();
            break;
        } else {
            b"250 ok\r\n"
        };
        write.write_all(answer).await.unwrap();
    }
    said
}

fn relay(port: u16) -> Relay {
    Relay {
        host: "127.0.0.1".into(),
        port,
        security: Security::None,
        username: Some("me".into()),
        password: Some("s3cret".into()),
        allow: vec!["*".into()],
        password_from: None,
    }
}

#[tokio::test]
async fn a_message_goes_through_a_plain_server() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let server = tokio::spawn(server(listener, false));
    let to = vec!["a@example.com".to_owned()];
    send(
        &relay(port),
        "o@shop.example",
        &to,
        b"Subject: x\r\n\r\n.hidden\r\n",
    )
    .await
    .unwrap();
    let said = server.await.unwrap();
    assert!(
        said.iter().any(|l| l == "MAIL FROM:<o@shop.example>"),
        "{said:?}"
    );
    assert!(
        said.iter().any(|l| l == "RCPT TO:<a@example.com>"),
        "{said:?}"
    );
    assert!(said.iter().any(|l| l == "..hidden"), "{said:?}");
    let plain = aws_core::base64::encode(b"\0me\0s3cret");
    assert!(
        said.iter().any(|l| *l == format!("AUTH PLAIN {plain}")),
        "{said:?}"
    );
}

#[tokio::test]
async fn a_refusal_is_said_without_the_password() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let _server = tokio::spawn(server(listener, true));
    let to = vec!["a@example.com".to_owned()];
    let err = send(&relay(port), "o@shop.example", &to, b"x")
        .await
        .unwrap_err();
    assert!(err.contains("550"), "{err}");
    assert!(!err.contains("s3cret"), "{err}");
}

#[tokio::test]
async fn starttls_is_required_when_asked_for() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let _server = tokio::spawn(server(listener, false));
    let r = Relay {
        security: Security::StartTls,
        ..relay(port)
    };
    let err = send(&r, "o@shop.example", &["a@example.com".to_owned()], b"x")
        .await
        .unwrap_err();
    assert!(err.contains("does not offer STARTTLS"), "{err}");
}
