//! Lambda is told the account and the gateway's address when it is made and when the gateway listens; it never learns them from
//! the calls it serves, so a call from a peer or by another address does not change what a function is given.

use aws_wire::service::{Caller, Service, WebRequest, WebSignature};
use serde_json::json;

use super::{ACCOUNT, World, have};

/// Answers with the ARN the function was invoked by.
const ARN: &[u8] = b"import json\ndef handler(event, context):\n    return {'statusCode': 200, 'body': context.invoked_function_arn}\n";

#[tokio::test]
async fn a_function_url_runs_for_the_configured_account_whoever_called_last() {
    if !have("python3") {
        return;
    }
    let w = World::new();
    super::behaviour::function_with_role(&w, "u", &format!("arn:aws:iam::{ACCOUNT}:role/r"), ARN)
        .await
        .unwrap();
    let url = w
        .ok(
            "CreateFunctionUrlConfig",
            json!({"FunctionName": "u", "AuthType": "NONE"}),
        )
        .await;
    // A call from another account, by another address (a peer acting for it, say).
    let other = Caller {
        account_id: "999999999999".into(),
        endpoint: "http://10.0.0.9:4566".into(),
        ..World::caller()
    };
    let listed = w
        .peers
        .call("test", &other, "lambda", "ListFunctions", &json!({}))
        .await;
    assert!(listed.is_ok(), "{listed:?}");
    let host = url["FunctionUrl"]
        .as_str()
        .unwrap()
        .trim_start_matches("http://")
        .trim_end_matches('/')
        .to_owned();
    let reply = w
        .lambda
        .web()
        .unwrap()
        .serve(WebRequest {
            method: "GET".into(),
            host,
            path: "/".into(),
            query: String::new(),
            headers: Vec::new(),
            body: bytes::Bytes::new(),
            endpoint: "http://127.0.0.1:4566".into(),
            signature: WebSignature::Unsigned,
        })
        .await;
    let body = String::from_utf8_lossy(&reply.body).into_owned();
    assert_eq!(reply.status, 200, "{body}");
    assert!(
        body.starts_with(&format!("arn:aws:lambda:us-east-1:{ACCOUNT}:function:u")),
        "{body}"
    );
    w.stop().await;
}
