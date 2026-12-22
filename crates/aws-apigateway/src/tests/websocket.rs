//! A WebSocket API through a real gateway on a socket: the handshake, a routed message answered by a MOCK integration with a route
//! response, a post from the `@connections` API, reading the connection, and closing it from the server side.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use std::sync::Arc;

use serde_json::json;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

use super::World;

/// A masked client text frame.
fn text_frame(s: &str) -> Vec<u8> {
    let mask = [7u8, 1, 9, 3];
    let mut out = vec![0x81, 0x80 | u8::try_from(s.len()).unwrap()];
    out.extend_from_slice(&mask);
    out.extend(s.bytes().enumerate().map(|(i, b)| b ^ mask[i % 4]));
    out
}

/// One unmasked server frame: its opcode and payload.
async fn read_frame(s: &mut TcpStream) -> (u8, String) {
    let mut head = [0u8; 2];
    s.read_exact(&mut head).await.unwrap();
    let len = usize::from(head[1] & 0x7f);
    assert!(len < 126, "short frames only in this test");
    let mut payload = vec![0u8; len];
    s.read_exact(&mut payload).await.unwrap();
    (
        head[0] & 0x0f,
        String::from_utf8_lossy(&payload).into_owned(),
    )
}

async fn http(addr: std::net::SocketAddr, method: &str, path: &str, body: &str) -> (u16, String) {
    let mut s = TcpStream::connect(addr).await.unwrap();
    let req = format!(
        "{method} {path} HTTP/1.1\r\nHost: {addr}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    s.write_all(req.as_bytes()).await.unwrap();
    let mut out = String::new();
    s.read_to_string(&mut out).await.unwrap();
    let status = out.split(' ').nth(1).unwrap().parse().unwrap();
    (
        status,
        out.split("\r\n\r\n").nth(1).unwrap_or_default().to_owned(),
    )
}

#[tokio::test]
async fn a_websocket_api_connects_routes_answers_and_is_managed() {
    let w = World::new();
    let api = w
        .http("CreateApi", json!({"name": "ws", "protocolType": "WEBSOCKET", "routeSelectionExpression": "$request.body.action"}))
        .await
        .unwrap();
    let id = api["apiId"].as_str().unwrap().to_owned();
    assert!(api["apiEndpoint"].as_str().unwrap().starts_with("ws://"));
    let integ = w
        .http(
            "CreateIntegration",
            json!({"ApiId": id, "integrationType": "MOCK"}),
        )
        .await
        .unwrap();
    let iid = integ["integrationId"].as_str().unwrap().to_owned();
    w.http(
        "CreateIntegrationResponse",
        json!({"ApiId": id, "IntegrationId": iid, "integrationResponseKey": "$default",
        "responseTemplates": {"$default": "echo:$input.path('$.x'):$context.connectionId"}}),
    )
    .await
    .unwrap();
    let route = w
        .http("CreateRoute", json!({"ApiId": id, "routeKey": "echo", "target": format!("integrations/{iid}"), "routeResponseSelectionExpression": "$default"}))
        .await
        .unwrap();
    w.http(
        "CreateRouteResponse",
        json!({"ApiId": id, "RouteId": route["routeId"], "routeResponseKey": "$default"}),
    )
    .await
    .unwrap();
    w.http(
        "CreateStage",
        json!({"ApiId": id, "stageName": "prod", "autoDeploy": true}),
    )
    .await
    .unwrap();

    let gateway =
        aws_gateway::Gateway::new(aws_gateway::Config::new("127.0.0.1:0".parse().unwrap()))
            .with(Arc::new(w.v1.clone()))
            .with(Arc::new(w.v2.clone()))
            .with(Arc::new(w.v1.management()));
    let running = gateway.bind().await.unwrap();
    let addr = running.local_addr();

    let mut ws = TcpStream::connect(addr).await.unwrap();
    let hello = format!(
        "GET /_aws/execute-api/{id}/prod HTTP/1.1\r\nHost: {addr}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13\r\n\r\n"
    );
    ws.write_all(hello.as_bytes()).await.unwrap();
    let mut head = Vec::new();
    while !head.ends_with(b"\r\n\r\n") {
        let mut b = [0u8; 1];
        ws.read_exact(&mut b).await.unwrap();
        head.push(b[0]);
    }
    let head = String::from_utf8(head).unwrap();
    assert!(head.starts_with("HTTP/1.1 101"), "{head}");
    assert!(
        head.to_ascii_lowercase()
            .contains("sec-websocket-accept: s3pplmbitxaq9kygzzhzrbk+xoo="),
        "{head}"
    );

    ws.write_all(&text_frame(r#"{"action": "echo", "x": 7}"#))
        .await
        .unwrap();
    let (op, answer) = read_frame(&mut ws).await;
    assert_eq!(op, 1);
    let conn = answer.strip_prefix("echo:7:").unwrap().to_owned();
    // A route that is not there, and no `$default`: AWS's Forbidden message.
    ws.write_all(&text_frame(r#"{"action": "nope"}"#))
        .await
        .unwrap();
    let (_, forbidden) = read_frame(&mut ws).await;
    assert!(forbidden.contains("\"Forbidden\""), "{forbidden}");

    let at = format!(
        "/_aws/execute-api/{id}/prod/@connections/{}",
        conn.replace('=', "%3D")
            .replace('/', "%2F")
            .replace('+', "%2B")
    );
    assert_eq!(http(addr, "POST", &at, "pushed").await.0, 200);
    assert_eq!(read_frame(&mut ws).await, (1, "pushed".to_owned()));
    let (status, info) = http(addr, "GET", &at, "").await;
    assert_eq!(status, 200);
    assert!(info.contains("connectedAt"), "{info}");
    assert_eq!(http(addr, "DELETE", &at, "").await.0, 204);
    assert_eq!(read_frame(&mut ws).await.0, 8);
    // Once the session has ended the connection is gone.
    let mut gone = 0;
    for _ in 0..50 {
        gone = http(addr, "POST", &at, "late").await.0;
        if gone == 410 {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    assert_eq!(gone, 410);
    running.shutdown().await;
    w.tasks.shutdown().await;
}

/// `f`, or a failed test after ten seconds rather than a hung one.
async fn soon<T>(f: impl std::future::Future<Output = T>) -> T {
    tokio::time::timeout(std::time::Duration::from_secs(10), f)
        .await
        .expect("no answer within ten seconds")
}

/// A WebSocket API's integration, route and stage, the route answering through a route response.
async fn ws_route(w: &World, id: &str, key: &str, integration: serde_json::Value) -> String {
    let mut i = integration;
    i["ApiId"] = json!(id);
    let iid = w.http("CreateIntegration", i).await.unwrap()["integrationId"]
        .as_str()
        .unwrap()
        .to_owned();
    let route = w
        .http("CreateRoute", json!({"ApiId": id, "routeKey": key, "target": format!("integrations/{iid}"), "routeResponseSelectionExpression": "$default"}))
        .await
        .unwrap();
    w.http(
        "CreateRouteResponse",
        json!({"ApiId": id, "RouteId": route["routeId"], "routeResponseKey": "$default"}),
    )
    .await
    .unwrap();
    iid
}

/// A connection to the stage `prod` of `id`, the handshake read.
async fn open(addr: std::net::SocketAddr, id: &str) -> TcpStream {
    let mut ws = TcpStream::connect(addr).await.unwrap();
    let hello = format!(
        "GET /_aws/execute-api/{id}/prod HTTP/1.1\r\nHost: {addr}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13\r\n\r\n"
    );
    ws.write_all(hello.as_bytes()).await.unwrap();
    let mut head = Vec::new();
    while !head.ends_with(b"\r\n\r\n") {
        let mut b = [0u8; 1];
        ws.read_exact(&mut b).await.unwrap();
        head.push(b[0]);
    }
    assert!(head.starts_with(b"HTTP/1.1 101"));
    ws
}

#[tokio::test]
async fn websocket_routes_call_http_backends_with_and_without_templates() {
    let w = World::new();
    let url = super::plane_backend(200).await;
    let api = w
        .http("CreateApi", json!({"name": "ws", "protocolType": "WEBSOCKET", "routeSelectionExpression": "$request.body.action"}))
        .await
        .unwrap();
    let id = api["apiId"].as_str().unwrap().to_owned();
    ws_route(&w, &id, "p", json!({"integrationType": "HTTP_PROXY", "integrationMethod": "POST", "integrationUri": format!("{url}/p")})).await;
    let iid = ws_route(&w, &id, "m", json!({"integrationType": "HTTP", "integrationMethod": "PUT", "integrationUri": format!("{url}/m"),
        "templateSelectionExpression": "\\$default", "requestTemplates": {"$default": "#set($n = $input.path('$.n'))#if($n > 1)big#{else}small#end"}}))
    .await;
    w.http(
        "CreateIntegrationResponse",
        json!({"ApiId": id, "IntegrationId": iid, "integrationResponseKey": "/2\\d\\d/",
        "responseTemplates": {"$default": "$input.path('$.line').split(' ')[0]:$input.path('$.body')"}}),
    )
    .await
    .unwrap();
    w.http(
        "CreateStage",
        json!({"ApiId": id, "stageName": "prod", "autoDeploy": true}),
    )
    .await
    .unwrap();
    let gateway =
        aws_gateway::Gateway::new(aws_gateway::Config::new("127.0.0.1:0".parse().unwrap()))
            .with(Arc::new(w.v1.clone()))
            .with(Arc::new(w.v2.clone()))
            .with(Arc::new(w.v1.management()));
    let running = gateway.bind().await.unwrap();
    let mut ws = open(running.local_addr(), &id).await;

    ws.write_all(&text_frame(r#"{"action":"p"}"#))
        .await
        .unwrap();
    let (_, proxied) = read_frame(&mut ws).await;
    let proxied: serde_json::Value = serde_json::from_str(&proxied).unwrap();
    assert_eq!(proxied["line"], "POST /p HTTP/1.1");
    assert_eq!(proxied["body"], r#"{"action":"p"}"#);

    ws.write_all(&text_frame(r#"{"action":"m","n":2}"#))
        .await
        .unwrap();
    assert_eq!(soon(read_frame(&mut ws)).await.1, "PUT:big");
    // The session ends when the client goes, and only then does the gateway shut down.
    drop(ws);
    soon(running.shutdown()).await;
    w.tasks.shutdown().await;
}

#[tokio::test]
async fn a_deleted_apis_connections_are_closed_and_gone() {
    let w = World::new();
    let api = w
        .http("CreateApi", json!({"name": "ws", "protocolType": "WEBSOCKET", "routeSelectionExpression": "$request.body.action"}))
        .await
        .unwrap();
    let id = api["apiId"].as_str().unwrap().to_owned();
    let iid = ws_route(&w, &id, "echo", json!({"integrationType": "MOCK"})).await;
    w.http(
        "CreateIntegrationResponse",
        json!({"ApiId": id, "IntegrationId": iid, "integrationResponseKey": "$default",
        "responseTemplates": {"$default": "$context.connectionId"}}),
    )
    .await
    .unwrap();
    w.http(
        "CreateStage",
        json!({"ApiId": id, "stageName": "prod", "autoDeploy": true}),
    )
    .await
    .unwrap();
    let gateway =
        aws_gateway::Gateway::new(aws_gateway::Config::new("127.0.0.1:0".parse().unwrap()))
            .with(Arc::new(w.v1.clone()))
            .with(Arc::new(w.v2.clone()))
            .with(Arc::new(w.v1.management()));
    let running = gateway.bind().await.unwrap();
    let addr = running.local_addr();
    let mut ws = open(addr, &id).await;
    ws.write_all(&text_frame(r#"{"action": "echo"}"#))
        .await
        .unwrap();
    let conn = soon(read_frame(&mut ws)).await.1;
    let at = format!(
        "/_aws/execute-api/{id}/prod/@connections/{}",
        conn.replace('=', "%3D")
            .replace('/', "%2F")
            .replace('+', "%2B")
    );
    assert_eq!(http(addr, "GET", &at, "").await.0, 200);

    w.http("DeleteApi", json!({"ApiId": id})).await.unwrap();
    assert_eq!(
        soon(read_frame(&mut ws)).await.0,
        8,
        "the client is sent a close frame"
    );
    assert_eq!(http(addr, "POST", &at, "late").await.0, 410);
    running.shutdown().await;
    w.tasks.shutdown().await;
}
