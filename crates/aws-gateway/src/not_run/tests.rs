#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use super::*;

fn parts(req: http::request::Builder) -> Parts {
    req.body(()).unwrap().into_parts().0
}

#[test]
fn the_table_holds_aws_s_services_by_their_names() {
    assert!(all().count() > 400, "{}", all().count());
    assert_eq!(
        all().count(),
        known::TABLE.lines().count(),
        "every line is read"
    );
    let idp = all().find(|k| k.prefix == "cognito-idp").unwrap();
    assert_eq!(
        (idp.signing, idp.target),
        ("cognito-idp", "AWSCognitoIdentityProviderService")
    );
    assert_eq!(idp.wires().collect::<Vec<_>>(), [Wire::Json11]);
    let ec2 = all().find(|k| k.prefix == "ec2").unwrap();
    assert_eq!(ec2.wires().collect::<Vec<_>>(), [Wire::Ec2]);
    let cw = all().find(|k| k.prefix == "monitoring").unwrap();
    assert_eq!(
        cw.wires().collect::<Vec<_>>(),
        [Wire::Cbor, Wire::Json10, Wire::Query]
    );
    // Every JSON service names its target prefix; none is listed twice.
    for k in all() {
        assert_eq!(k.wires().count(), k.wires.len(), "{}", k.prefix);
        assert!(k.wires().next().is_some(), "{}", k.prefix);
        if k.wires().any(|w| matches!(w, Wire::Json10 | Wire::Json11)) {
            assert!(!k.target.is_empty(), "{}", k.prefix);
        }
    }
    let mut keys: Vec<_> = all().map(|k| (k.signing, k.prefix, k.id)).collect();
    keys.dedup();
    assert_eq!(keys.len(), all().count());
}

#[test]
fn of_services_signed_alike_the_target_or_the_host_says_which() {
    let plain = parts(http::Request::post("http://localhost:4566/"));
    assert_eq!(which("execute-api", &plain).unwrap().prefix, "execute-api");
    let host = parts(
        http::Request::post("/").header("host", "participant.connect.us-east-1.amazonaws.com"),
    );
    assert_eq!(
        which("execute-api", &host).unwrap().prefix,
        "participant.connect"
    );
    let v2 = parts(http::Request::post("/").header("x-amz-target", "AWSEventsV2.PutEvents"));
    assert_eq!(which("events", &v2).unwrap().id, "EventBridgeV2");
    // RDS, Neptune and DocumentDB share one name and one address, which are RDS's own.
    assert_eq!(which("rds", &plain).unwrap().id, "RDS");
    let rds = parts(http::Request::post("/").header("host", "rds.us-east-1.amazonaws.com"));
    assert_eq!(which("rds", &rds).unwrap().id, "RDS");
    assert!(which("no-such-service", &plain).is_none());
}

#[test]
fn the_operation_is_read_where_the_request_says_it() {
    let json = parts(http::Request::post("/").header(
        "x-amz-target",
        "AWSCognitoIdentityProviderService.InitiateAuth",
    ));
    assert_eq!(operation(&json).as_deref(), Some("InitiateAuth"));
    let cbor = parts(http::Request::post(
        "/service/GraniteServiceVersion20100801/operation/GetMetricData",
    ));
    assert_eq!(operation(&cbor).as_deref(), Some("GetMetricData"));
    let query = parts(http::Request::get(
        "/?Version=2016-11-15&Action=DescribeInstances",
    ));
    assert_eq!(action(&query).as_deref(), Some("DescribeInstances"));
    assert_eq!(
        form_action(b"Version=2014-10-31&Action=DescribeDBInstances").as_deref(),
        Some("DescribeDBInstances")
    );
    // What is not a plain name is not repeated back.
    assert_eq!(form_action(b"Action=%3Cscript%3E"), None);
    assert_eq!(
        operation(&parts(http::Request::get("/2015-03-31/functions"))),
        None
    );
}

fn answer_of(signing: &str, req: http::request::Builder) -> (Response<Vec<u8>>, String) {
    let p = parts(req);
    let k = which(signing, &p).unwrap();
    let w = wire(&k, &p);
    let op = match w {
        Wire::Query | Wire::Ec2 => action(&p),
        _ => operation(&p),
    };
    let message = format!(
        "doze-cloud does not run {} ({}): {} is not available.",
        k.title,
        k.prefix,
        op.unwrap_or_default()
    );
    let r = render(w, &k, &RequestId::new(), false, &message);
    let body = String::from_utf8_lossy(r.body()).into_owned();
    (r, body)
}

#[test]
fn each_protocol_answers_501_not_implemented_in_its_own_shape() {
    let (r, body) = answer_of(
        "cognito-idp",
        http::Request::post("/")
            .header("content-type", "application/x-amz-json-1.1")
            .header(
                "x-amz-target",
                "AWSCognitoIdentityProviderService.InitiateAuth",
            ),
    );
    assert_eq!(r.status(), 501);
    assert_eq!(r.headers()[HEADER], SERVICE);
    assert_eq!(r.headers()["content-type"], "application/x-amz-json-1.1");
    assert_eq!(r.headers()["x-amzn-errortype"], "NotImplemented");
    let v: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert_eq!(v["__type"], "com.amazon.coral.service#NotImplemented");
    assert_eq!(
        v["message"],
        "doze-cloud does not run Amazon Cognito Identity Provider (cognito-idp): InitiateAuth is not available."
    );

    let (r, body) = answer_of(
        "ec2",
        http::Request::get("/?Action=DescribeInstances&Version=2016-11-15"),
    );
    assert_eq!(r.headers()["content-type"], "text/xml");
    assert!(
        body.contains("<Response><Errors><Error><Code>NotImplemented</Code>"),
        "{body}"
    );
    assert!(
        body.contains("DescribeInstances is not available"),
        "{body}"
    );

    let (_, body) = answer_of("rds", http::Request::get("/?Action=DescribeDBInstances"));
    assert!(
        body.contains("<ErrorResponse><Error><Type>Receiver</Type><Code>NotImplemented</Code>"),
        "{body}"
    );

    let (r, body) = answer_of("es", http::Request::get("/2021-01-01/opensearch/domain"));
    assert_eq!(r.headers()["content-type"], "application/json");
    assert_eq!(r.headers()["x-amzn-errortype"], "NotImplemented");
    assert!(
        body.starts_with("{\"message\":\"doze-cloud does not run Amazon"),
        "{body}"
    );

    let (_, body) = answer_of("route53", http::Request::get("/2013-04-01/hostedzone"));
    assert!(body.contains("<ErrorResponse><Error>"), "{body}");
}

#[test]
fn a_cbor_request_is_answered_in_cbor() {
    let k = all()
        .find(|k| k.wires().next() == Some(Wire::Cbor) && k.signing != "monitoring")
        .unwrap();
    let p = parts(
        http::Request::post(format!("/service/{}/operation/ListThings", k.target))
            .header("smithy-protocol", "rpc-v2-cbor")
            .header("content-type", "application/cbor"),
    );
    assert_eq!(wire(&k, &p), Wire::Cbor);
    let r = render(Wire::Cbor, &k, &RequestId::new(), false, "m");
    assert_eq!(r.headers()["smithy-protocol"], "rpc-v2-cbor");
    assert_eq!(r.headers()["content-type"], "application/cbor");
    // A map of two: `__type` and `message`.
    assert_eq!(r.body()[0], 0xa2);
}

#[test]
fn a_head_request_has_no_body() {
    let k = all().find(|k| k.prefix == "route53").unwrap();
    let r = render(Wire::RestXml, &k, &RequestId::new(), true, "m");
    assert!(r.body().is_empty());
    assert_eq!(r.status(), 501);
}
