//! `DozePrincipals`: the user behind each access key IAM issued, for the console's caller names. A read.

use std::sync::Arc;

use aws_wire::service::{Service, WebRequest};
use doze_runtime::{Ctx, SystemClock, Tasks};
use serde_json::{Value, json};

use super::{World, temp};

#[test]
fn an_issued_key_names_its_user_and_any_other_key_names_nobody() {
    let mut w = World::new();
    w.ok(
        "CreateUser",
        &json!({"UserName": "payments", "Path": "/apps/"}),
    );
    let made = w.ok("CreateAccessKey", &json!({"UserName": "payments"}));
    let key = made["AccessKey"]["AccessKeyId"]
        .as_str()
        .unwrap()
        .to_owned();
    let before = w.core.seen.len();
    let owners = w.core.owners(&[key, "AKIANOBODY0000000000".into()]);
    assert_eq!(
        owners,
        [
            Some((
                "payments".to_owned(),
                "arn:aws:iam::000000000000:user/apps/payments".to_owned()
            )),
            None
        ]
    );
    // Asking noted nothing: no last use, no access log row.
    assert_eq!(w.core.seen.len(), before);
}

fn web(query: &str) -> WebRequest {
    WebRequest {
        method: "GET".into(),
        host: "localhost:4566".into(),
        path: "/_doze/iam/DozePrincipals".into(),
        query: query.into(),
        headers: Vec::new(),
        body: Default::default(),
        endpoint: "http://localhost:4566".into(),
        signature: aws_wire::service::WebSignature::Unsigned,
    }
}

#[tokio::test]
async fn keys_iam_cannot_have_issued_are_answered_without_waking_it() {
    let dir = temp();
    let ctx = Ctx {
        dir: dir.path().to_owned(),
        idle: std::time::Duration::from_secs(300),
        tasks: Tasks::new(),
        clock: Arc::new(SystemClock),
        ext: None,
    };
    let (iam, _sts) = crate::services(Arc::new(ctx));
    let web_side = iam.web().unwrap();
    assert!(web_side.owns("localhost", "/_doze/iam/DozePrincipals"));
    let reply = web_side.serve(web("AccessKeyIds=test,console")).await;
    assert_eq!(reply.status, 200);
    let body: Value = serde_json::from_slice(&reply.body).unwrap();
    assert_eq!(body, json!({"Principals": []}));
    assert!(
        !iam.0.driver.actor("").unwrap().is_live(),
        "no key asked about was IAM's"
    );
    // A key that looks issued is looked up, and one nobody issued names nobody.
    let reply = web_side
        .serve(web("AccessKeyIds=AKIANOBODY0000000000"))
        .await;
    let body: Value = serde_json::from_slice(&reply.body).unwrap();
    assert_eq!(body, json!({"Principals": []}));
}

#[tokio::test]
async fn a_browser_opening_a_delegation_link_goes_to_the_console_and_a_program_gets_json() {
    let dir = temp();
    let peers = aws_peers::Peers::new();
    let ext: Arc<dyn std::any::Any + Send + Sync> = peers.clone();
    let ctx = Ctx {
        dir: dir.path().to_owned(),
        idle: std::time::Duration::from_secs(300),
        tasks: Tasks::new(),
        clock: Arc::new(SystemClock),
        ext: Some(ext),
    };
    let (iam, _sts) = crate::services(Arc::new(ctx));
    let web_side = iam.web().unwrap();
    let ask = |accept: &str| WebRequest {
        path: "/_doze/iam/DozeDelegationRequest".into(),
        headers: vec![("accept".into(), accept.into())],
        ..web("DelegationRequestId=dr-0123abcd")
    };
    // No console yet: the browser is answered as a program is (the request is not there).
    assert_eq!(web_side.serve(ask("text/html,*/*")).await.status, 404);
    peers.set_console("http://127.0.0.1:4567/");
    let sent = web_side.serve(ask("text/html,application/xhtml+xml")).await;
    assert_eq!(sent.status, 302);
    assert_eq!(
        sent.headers,
        [(
            "location".to_owned(),
            "http://127.0.0.1:4567/resources/iam/delegation-requests/dr-0123abcd".to_owned()
        )]
    );
    assert_eq!(web_side.serve(ask("application/json")).await.status, 404);
}
