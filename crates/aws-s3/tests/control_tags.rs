//! A bucket's tags through S3 Control, as Terraform's AWS provider reads them, over a real socket.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic
)]

mod support;

use support::{Reply, Server, head, parse, request, start};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

const TAGS: &str = "/v20180820/tags/arn%3Aaws%3As3%3A%3A%3Aphotos";

/// Signed now: the gateway checks the time of a signature on an address a service owns.
async fn control(s: &Server, method: &str, path: &str, body: &str) -> Reply {
    let headers = [("x-amz-account-id", "000000000000")];
    // The client puts the account before the endpoint's host.
    let host = "000000000000.localhost";
    let secs = std::time::UNIX_EPOCH.elapsed().unwrap().as_secs();
    let now = aws_core::time::format_amz_date(i64::try_from(secs).unwrap());
    let head = head(method, host, path, &headers, body.len())
        .replace("20260101T000000Z", &now)
        .replace("20260101", &now[..8]);
    let mut c = TcpStream::connect(s.addr).await.unwrap();
    c.write_all(format!("{head}{body}").as_bytes())
        .await
        .unwrap();
    let mut raw = Vec::new();
    c.read_to_end(&mut raw).await.unwrap();
    parse(&raw)
}

#[tokio::test]
async fn a_buckets_tags_are_listed_added_and_removed() {
    let dir = std::env::temp_dir().join(format!("aws-s3-control-{}", std::process::id()));
    std::fs::remove_dir_all(&dir).ok();
    let s = start(&dir).await;
    let made = request(s.addr, "PUT", "127.0.0.1", "/photos", &[], b"").await;
    assert_eq!(made.status, 200, "{}", made.text());

    let none = control(&s, "GET", TAGS, "").await;
    assert_eq!(none.status, 200, "{}", none.text());
    assert!(none.text().contains("<Tags></Tags>"), "{}", none.text());

    let first = "<Tagging><TagSet><Tag><Key>Team</Key><Value>shop &amp; co</Value></Tag></TagSet></Tagging>";
    let put = request(
        s.addr,
        "PUT",
        "127.0.0.1",
        "/photos?tagging",
        &[],
        first.as_bytes(),
    )
    .await;
    assert_eq!(put.status, 204, "{}", put.text());
    let more = "<TagResourceRequest xmlns=\"http://awss3control.amazonaws.com/doc/2018-08-20/\"><Tags><Tag><Key>Env</Key><Value>dev</Value></Tag></Tags></TagResourceRequest>";
    assert_eq!(control(&s, "POST", TAGS, more).await.status, 204);
    let both = control(&s, "GET", TAGS, "").await.text();
    assert!(
        both.contains("<Tag><Key>Team</Key><Value>shop &amp; co</Value></Tag>"),
        "{both}"
    );
    assert!(
        both.contains("<Tag><Key>Env</Key><Value>dev</Value></Tag>"),
        "{both}"
    );

    let gone = control(&s, "DELETE", &format!("{TAGS}?tagKeys=Team"), "").await;
    assert_eq!(gone.status, 204);
    let left = request(s.addr, "GET", "127.0.0.1", "/photos?tagging", &[], b"")
        .await
        .text();
    assert!(left.contains("Env") && !left.contains("Team"), "{left}");

    let absent = control(&s, "GET", &TAGS.replace("photos", "nothing"), "").await;
    assert_eq!(absent.status, 404);
    assert!(
        absent
            .text()
            .contains("<ErrorResponse><Error><Code>NoSuchBucket</Code>"),
        "{}",
        absent.text()
    );
    s.stop().await;
    std::fs::remove_dir_all(&dir).ok();
}

#[tokio::test]
async fn a_bucket_takes_fifty_tags_and_no_more() {
    let dir = std::env::temp_dir().join(format!("aws-s3-fifty-{}", std::process::id()));
    std::fs::remove_dir_all(&dir).ok();
    let s = start(&dir).await;
    request(s.addr, "PUT", "127.0.0.1", "/photos", &[], b"").await;
    let doc = |n: usize| {
        let tags: String = (0..n)
            .map(|i| format!("<Tag><Key>k{i}</Key><Value>v</Value></Tag>"))
            .collect();
        format!("<Tagging><TagSet>{tags}</TagSet></Tagging>")
    };
    for (n, status) in [(50, 204), (51, 400)] {
        let put = request(
            s.addr,
            "PUT",
            "127.0.0.1",
            "/photos?tagging",
            &[],
            doc(n).as_bytes(),
        )
        .await;
        assert_eq!(put.status, status, "{n}: {}", put.text());
    }
    s.stop().await;
    std::fs::remove_dir_all(&dir).ok();
}
