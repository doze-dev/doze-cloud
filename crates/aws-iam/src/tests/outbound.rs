//! Outbound web identity federation: the feature's switch, the tokens STS signs, and the issuer's discovery document and keys that
//! verify them.

use std::sync::Arc;

use aws_testkit::Harness;
use aws_webhook::jwt::{decode, verifies};
use aws_wire::service::{Service, Web, WebRequest, WebSignature};
use doze_runtime::{Ctx, SystemClock, Tasks};
use serde_json::{Value, json};

use super::{TRUST, World, temp};
use crate::services;

#[test]
fn the_feature_is_switched_on_and_off_as_the_model_says() {
    let mut w = World::new();
    assert_eq!(
        w.err("GetOutboundWebIdentityFederationInfo", &json!({})).0,
        "FeatureDisabledException"
    );
    assert_eq!(
        w.err("DisableOutboundWebIdentityFederation", &json!({})).0,
        "FeatureDisabledException"
    );
    let token = json!({"Audience": ["app"], "SigningAlgorithm": "ES384"});
    assert_eq!(
        w.sts_err("GetWebIdentityToken", &token).0,
        "OutboundWebIdentityFederationDisabledException"
    );
    let issuer = w.ok("EnableOutboundWebIdentityFederation", &json!({}))["IssuerIdentifier"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(
        issuer.starts_with("http://localhost:4566/_doze/sts/issuer/"),
        "{issuer}"
    );
    assert_eq!(
        w.err("EnableOutboundWebIdentityFederation", &json!({})).0,
        "FeatureEnabledException"
    );
    let info = w.ok("GetOutboundWebIdentityFederationInfo", &json!({}));
    assert_eq!(
        (
            info["IssuerIdentifier"].as_str(),
            info["JwtVendingEnabled"].as_bool()
        ),
        (Some(issuer.as_str()), Some(true))
    );
    w.sts_ok("GetWebIdentityToken", &token);
    w.ok("DisableOutboundWebIdentityFederation", &json!({}));
    assert_eq!(
        w.ok("GetOutboundWebIdentityFederationInfo", &json!({}))["JwtVendingEnabled"],
        false
    );
    assert_eq!(
        w.sts_err("GetWebIdentityToken", &token).0,
        "OutboundWebIdentityFederationDisabledException"
    );
    // Enabled again: the same issuer.
    let again = w.ok("EnableOutboundWebIdentityFederation", &json!({}));
    assert_eq!(again["IssuerIdentifier"].as_str(), Some(issuer.as_str()));
}

#[test]
fn a_token_says_who_asked_for_whom_and_until_when() {
    let mut w = World::new();
    w.ok("EnableOutboundWebIdentityFederation", &json!({}));
    let asked = json!({"Audience": ["https://api.example.com"], "SigningAlgorithm": "ES384", "DurationSeconds": 120,
        "Tags": [{"Key": "team", "Value": "blue"}]});
    let out = w.sts_ok("GetWebIdentityToken", &asked);
    let token = decode(out["WebIdentityToken"].as_str().unwrap()).unwrap();
    assert_eq!(token.alg(), "ES384");
    assert_eq!(token.header["typ"], "JWT");
    let c = &token.claims;
    assert_eq!(c["aud"], "https://api.example.com");
    assert_eq!(c["sub"], "arn:aws:iam::000000000000:root");
    assert_eq!(c["exp"].as_i64().unwrap() - c["iat"].as_i64().unwrap(), 120);
    assert_eq!(
        out["Expiration"].as_f64().unwrap() as i64,
        c["exp"].as_i64().unwrap()
    );
    let aws = &c["https://sts.amazonaws.com/"];
    assert_eq!(aws["aws_account"], "000000000000");
    assert_eq!(aws["source_region"], "us-east-1");
    assert_eq!(aws["request_tags"], json!({"team": "blue"}));

    let two = json!({"Audience": ["a", "b"], "SigningAlgorithm": "RS256"});
    let token = decode(
        w.sts_ok("GetWebIdentityToken", &two)["WebIdentityToken"]
            .as_str()
            .unwrap(),
    )
    .unwrap();
    assert_eq!(
        (token.alg(), token.claims["aud"].clone()),
        ("RS256", json!(["a", "b"]))
    );

    let bad = json!({"Audience": ["a"], "SigningAlgorithm": "HS256"});
    assert_eq!(w.sts_err("GetWebIdentityToken", &bad).0, "ValidationError");
    let big: Vec<Value> = (0..50)
        .map(|i| json!({"Key": format!("k{i:0>127}"), "Value": "v".repeat(256)}))
        .collect();
    let auds: Vec<String> = (0..10).map(|i| format!("{i}{}", "a".repeat(200))).collect();
    let too_big = json!({"Audience": auds, "SigningAlgorithm": "ES384", "Tags": big});
    assert_eq!(
        w.sts_err("GetWebIdentityToken", &too_big).0,
        "JWTPayloadSizeExceededException"
    );
}

#[test]
fn a_session_cannot_ask_for_a_token_that_outlives_it() {
    let mut w = World::new();
    w.ok("EnableOutboundWebIdentityFederation", &json!({}));
    w.ok(
        "CreateRole",
        &json!({"RoleName": "r", "AssumeRolePolicyDocument": TRUST}),
    );
    let creds = w.sts_ok(
        "AssumeRole",
        &json!({"RoleArn": "arn:aws:iam::000000000000:role/r", "RoleSessionName": "s1", "DurationSeconds": 900}),
    )["Credentials"]
        .clone();
    w.sts.access_key_id = creds["AccessKeyId"].as_str().unwrap().to_owned();
    w.sts.session_token = Some(creds["SessionToken"].as_str().unwrap().to_owned());
    w.clock.advance(800_000);
    let long = json!({"Audience": ["a"], "SigningAlgorithm": "ES384", "DurationSeconds": 300});
    assert_eq!(
        w.sts_err("GetWebIdentityToken", &long).0,
        "SessionDurationEscalationException"
    );
    let short = json!({"Audience": ["a"], "SigningAlgorithm": "ES384", "DurationSeconds": 60});
    let token = decode(
        w.sts_ok("GetWebIdentityToken", &short)["WebIdentityToken"]
            .as_str()
            .unwrap(),
    )
    .unwrap();
    assert_eq!(
        token.claims["sub"],
        "arn:aws:sts::000000000000:assumed-role/r/s1"
    );
    assert_eq!(
        token.claims["https://sts.amazonaws.com/"]["principal_id"],
        "arn:aws:iam::000000000000:role/r"
    );
}

fn get(path: &str) -> WebRequest {
    WebRequest {
        method: "GET".into(),
        host: "localhost:4566".into(),
        path: path.into(),
        query: String::new(),
        headers: Vec::new(),
        body: Default::default(),
        endpoint: "http://localhost:4566".into(),
        signature: WebSignature::Unsigned,
    }
}

fn ctx(dir: std::path::PathBuf) -> Arc<Ctx> {
    Arc::new(Ctx {
        dir,
        idle: std::time::Duration::from_secs(300),
        tasks: Tasks::new(),
        clock: Arc::new(SystemClock),
        ext: None,
    })
}

#[tokio::test]
async fn the_issuer_serves_its_discovery_document_and_the_keys_that_verify_its_tokens() {
    let dir = temp();
    let (iam, sts) = services(ctx(dir.path().to_owned()));
    let (bi, bs) = services(ctx(std::env::temp_dir().join("doze-cloud-iam-unused")));
    let (bi, bs) = (Harness::new(bi), Harness::new(bs));
    let ix = bi.op("EnableOutboundWebIdentityFederation");
    let out = iam.call(bi.call(ix, &json!({})).unwrap()).await.unwrap();
    let issuer = bi.json(ix, &out)["IssuerIdentifier"]
        .as_str()
        .unwrap()
        .to_owned();
    let path = issuer.trim_start_matches("http://localhost:4566");
    assert!(sts.owns("localhost:4566", path));

    let config = sts
        .serve(get(&format!("{path}/.well-known/openid-configuration")))
        .await;
    assert_eq!(config.status, 200);
    let config: Value = serde_json::from_slice(&config.body).unwrap();
    assert_eq!(config["issuer"], issuer);
    assert_eq!(
        config["jwks_uri"],
        format!("{issuer}/.well-known/jwks.json")
    );
    let keys = sts
        .serve(get(&format!("{path}/.well-known/jwks.json")))
        .await;
    assert_eq!(keys.status, 200);
    let keys: Value = serde_json::from_slice(&keys.body).unwrap();
    assert_eq!(keys["keys"].as_array().unwrap().len(), 2);
    assert_eq!(
        sts.serve(get("/_doze/sts/issuer/nobody/.well-known/jwks.json"))
            .await
            .status,
        404
    );

    let ix = bs.op("GetWebIdentityToken");
    for alg in ["ES384", "RS256"] {
        let asked = json!({"Audience": ["app"], "SigningAlgorithm": alg});
        let out = sts.call(bs.call(ix, &asked).unwrap()).await.unwrap();
        let raw = bs.json(ix, &out)["WebIdentityToken"]
            .as_str()
            .unwrap()
            .to_owned();
        let token = decode(&raw).unwrap();
        assert_eq!(token.claims["iss"], issuer);
        let (signed, signature) = raw.rsplit_once('.').unwrap();
        let signature = aws_webhook::jwt::b64url(signature).unwrap();
        let key = keys["keys"]
            .as_array()
            .unwrap()
            .iter()
            .find(|k| k["kid"] == token.header["kid"])
            .unwrap();
        assert!(verifies(key, alg, signed.as_bytes(), &signature), "{alg}");
        assert!(!verifies(key, alg, b"something else", &signature), "{alg}");
    }
}
