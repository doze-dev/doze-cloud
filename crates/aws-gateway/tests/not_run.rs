//! A request for an AWS service this build does not run, over a real socket, in the shape each SDK family sends: 501
//! `NotImplemented` in the service's own protocol with `X-Doze-Not-Built: service`, naming the service and the operation
//! where the request says it, and told to the observer as such. A signing name no AWS service has is still a 400.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic
)]

use std::net::SocketAddr;
use std::sync::{Arc, Mutex};

use aws_gateway::{Config, Finished, Gateway, Observer};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

/// What the observer was told of one call: signing name, SDK id, status, code, the operation of a service not run.
type Told = (&'static str, &'static str, u16, String, Option<String>);

#[derive(Debug, Default)]
struct Tape(Mutex<Vec<Told>>);

impl Observer for Tape {
    fn finished(&self, call: &Finished<'_>) {
        self.0.lock().unwrap().push((
            call.signing_name,
            call.sdk_id,
            call.status,
            call.code.to_owned(),
            call.not_run.map(str::to_owned),
        ));
    }
}

async fn start() -> (aws_gateway::Running, SocketAddr, Arc<Tape>) {
    let tape = Arc::new(Tape::default());
    let mut config = Config::new("127.0.0.1:0".parse().unwrap());
    config.observer = Some(tape.clone());
    let running = Gateway::new(config).bind().await.unwrap();
    let addr = running.local_addr();
    (running, addr, tape)
}

/// One request signed for `service`: the status, the head (lower-cased) and the body.
async fn send(
    addr: SocketAddr,
    first: &str,
    service: &str,
    headers: &str,
    body: &[u8],
) -> (u16, String, Vec<u8>) {
    let auth = format!(
        "AWS4-HMAC-SHA256 Credential=test/20130524/us-east-1/{service}/aws4_request,SignedHeaders=host;x-amz-date,Signature=00"
    );
    let mut request = format!(
        "{first} HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\nX-Amz-Date: 20130524T000000Z\r\nAuthorization: {auth}\r\n{headers}Content-Length: {}\r\n\r\n",
        body.len()
    )
    .into_bytes();
    request.extend_from_slice(body);
    let mut stream = TcpStream::connect(addr).await.unwrap();
    stream.write_all(&request).await.unwrap();
    let mut raw = Vec::new();
    stream.read_to_end(&mut raw).await.unwrap();
    let at = raw.windows(4).position(|w| w == b"\r\n\r\n").unwrap();
    let head = String::from_utf8_lossy(&raw[..at]).to_lowercase();
    let status = head.split(' ').nth(1).unwrap().parse().unwrap();
    (status, head, raw[at + 4..].to_vec())
}

#[tokio::test]
async fn a_json_request_is_answered_in_json_naming_its_target_s_operation() {
    let (_running, addr, tape) = start().await;

    // awsJson1_1, as every SDK sends it: the target names the operation.
    let (status, head, body) = send(
        addr,
        "POST /",
        "cognito-idp",
        "Content-Type: application/x-amz-json-1.1\r\nX-Amz-Target: AWSCognitoIdentityProviderService.InitiateAuth\r\n",
        b"{}",
    )
    .await;
    assert_eq!(status, 501, "{head}");
    assert!(head.contains("x-doze-not-built: service"), "{head}");
    assert!(
        head.contains("content-type: application/x-amz-json-1.1"),
        "{head}"
    );
    assert!(head.contains("x-amzn-errortype: notimplemented"), "{head}");
    let v: serde_json::Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(v["__type"], "com.amazon.coral.service#NotImplemented");
    assert_eq!(
        v["message"],
        "doze-cloud does not run Amazon Cognito Identity Provider (cognito-idp): InitiateAuth is not available."
    );
    assert_eq!(
        tape.0.lock().unwrap().clone(),
        [(
            "cognito-idp",
            "Cognito Identity Provider",
            501,
            "NotImplemented".to_owned(),
            Some("InitiateAuth".to_owned())
        )]
    );
}

#[tokio::test]
async fn the_query_protocols_are_answered_in_xml_naming_the_form_s_action() {
    let (_running, addr, tape) = start().await;
    // awsQuery with the action in a form body (boto3, the Go and Java SDKs).
    let (status, head, body) = send(
        addr,
        "POST /",
        "rds",
        "Content-Type: application/x-www-form-urlencoded; charset=utf-8\r\n",
        b"Action=DescribeDBInstances&Version=2014-10-31",
    )
    .await;
    let body = String::from_utf8(body).unwrap();
    assert_eq!(status, 501, "{head}");
    assert!(
        body.contains("<ErrorResponse><Error><Type>Receiver</Type><Code>NotImplemented</Code>"),
        "{body}"
    );
    assert!(
        body.contains("DescribeDBInstances is not available."),
        "{body}"
    );

    // ec2Query.
    let (_, _, body) = send(
        addr,
        "POST /",
        "ec2",
        "Content-Type: application/x-www-form-urlencoded; charset=utf-8\r\n",
        b"Action=DescribeInstances&Version=2016-11-15",
    )
    .await;
    let body = String::from_utf8(body).unwrap();
    assert!(
        body.contains("<Response><Errors><Error><Code>NotImplemented</Code>"),
        "{body}"
    );
    assert!(body.contains("<RequestID>"), "{body}");
    let told = tape.0.lock().unwrap().clone();
    assert_eq!(told[0].4.as_deref(), Some("DescribeDBInstances"));
    assert_eq!(told[1].4.as_deref(), Some("DescribeInstances"));
}

#[tokio::test]
async fn rest_and_cbor_requests_are_answered_in_their_own_shapes() {
    let (_running, addr, tape) = start().await;
    // restJson1: the path names no operation the table could read.
    let (status, head, body) = send(addr, "GET /2021-01-01/domain", "es", "", b"").await;
    assert_eq!(status, 501, "{head}");
    assert!(head.contains("x-amzn-errortype: notimplemented"), "{head}");
    let v: serde_json::Value = serde_json::from_slice(&body).unwrap();
    assert!(
        v["message"]
            .as_str()
            .unwrap()
            .ends_with("none of its operations is available."),
        "{v}"
    );

    // restXml.
    let (status, _, body) = send(addr, "GET /2013-04-01/hostedzone", "route53", "", b"").await;
    assert_eq!(status, 501);
    assert!(
        String::from_utf8(body)
            .unwrap()
            .contains("<Code>NotImplemented</Code>")
    );

    // rpcv2Cbor.
    let (status, head, body) = send(
        addr,
        "POST /service/ACMPrivateCA/operation/ListCertificateAuthorities",
        "acm-pca",
        "Smithy-Protocol: rpc-v2-cbor\r\nContent-Type: application/cbor\r\nAccept: application/cbor\r\n",
        &[0xa0],
    )
    .await;
    assert_eq!(status, 501, "{head}");
    assert!(head.contains("content-type: application/cbor"), "{head}");
    assert_eq!(body[0], 0xa2, "a map of __type and message");

    let told = tape.0.lock().unwrap().clone();
    assert_eq!(told.len(), 3);
    assert_eq!(
        told[0].4.as_deref(),
        Some(""),
        "a REST call is told as not run, with no operation"
    );
    assert_eq!(told[2].4.as_deref(), Some("ListCertificateAuthorities"));
    assert!(
        told.iter().all(|t| t.2 == 501 && t.3 == "NotImplemented"),
        "{told:?}"
    );
}

#[tokio::test]
async fn a_signing_name_no_aws_service_has_is_still_a_400() {
    let (_running, addr, tape) = start().await;
    let (status, head, body) = send(
        addr,
        "POST /",
        "no-such-service",
        "Content-Type: application/x-amz-json-1.0\r\nX-Amz-Target: Nothing.Here\r\n",
        b"{}",
    )
    .await;
    assert_eq!(status, 400, "{head}");
    assert!(!head.contains("x-doze-not-built"), "{head}");
    assert!(String::from_utf8(body).unwrap().contains("no-such-service"));
    assert_eq!(tape.0.lock().unwrap()[0].4, None);
}
