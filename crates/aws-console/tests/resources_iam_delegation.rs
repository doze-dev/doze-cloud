//! The IAM pages' account settings and delegation requests (`POST …/iam/<kind>/op/<Operation>`): outbound web identity federation
//! (never enabled reads as no issuer, not as a refusal), a token its issuer signs, the account's properties, and a delegation
//! request taken, accepted and finalized from its page, listed once it has an owner.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing,
    clippy::too_many_lines
)]

mod support;
#[path = "resources/world.rs"]
mod world;

use aws_peers::Mode;
use serde_json::{Value, json};
use world::{World, world};

const BASE: &str = "/api/v1/resources/iam";

async fn op(w: &World, kind: &str, name: &str, input: Value) -> (u16, Value) {
    w.send("POST", &format!("{BASE}/{kind}/op/{name}"), &input)
        .await
}

async fn ok(w: &World, kind: &str, name: &str, input: Value) -> Value {
    let (status, out) = op(w, kind, name, input).await;
    assert_eq!(status, 200, "{kind} {name}: {out}");
    out
}

#[tokio::test]
async fn outbound_federation_reads_as_none_until_enabled_and_then_signs_a_token() {
    let w = world("iam-outbound", Mode::Soft, &[]);
    let never = ok(
        &w,
        "users",
        "GetOutboundWebIdentityFederationInfo",
        json!({}),
    )
    .await;
    assert_eq!(
        never,
        json!({}),
        "never enabled is no issuer, not a refusal"
    );
    let made = ok(
        &w,
        "users",
        "EnableOutboundWebIdentityFederation",
        json!({}),
    )
    .await;
    let issuer = made["IssuerIdentifier"].as_str().unwrap().to_owned();
    assert!(
        issuer.starts_with("http://127.0.0.1:4566/_doze/sts/issuer/"),
        "{issuer}"
    );
    let info = ok(
        &w,
        "users",
        "GetOutboundWebIdentityFederationInfo",
        json!({}),
    )
    .await;
    assert_eq!(info["JwtVendingEnabled"], true);
    let token = ok(
        &w,
        "users",
        "GetWebIdentityToken",
        json!({"Audience": ["my-service"], "SigningAlgorithm": "ES384", "DurationSeconds": 60}),
    )
    .await;
    assert_eq!(
        token["WebIdentityToken"]
            .as_str()
            .unwrap()
            .split('.')
            .count(),
        3
    );
    ok(
        &w,
        "users",
        "DisableOutboundWebIdentityFederation",
        json!({}),
    )
    .await;
    let off = ok(
        &w,
        "users",
        "GetOutboundWebIdentityFederationInfo",
        json!({}),
    )
    .await;
    assert_eq!(off["JwtVendingEnabled"], false);
    assert_eq!(off["IssuerIdentifier"], issuer.as_str());
    // A token is refused once it is off: the refusal is passed on, not calmed.
    let (status, _) = op(
        &w,
        "users",
        "GetWebIdentityToken",
        json!({"Audience": ["my-service"], "SigningAlgorithm": "RS256"}),
    )
    .await;
    assert_eq!(status, 403);
}

#[tokio::test]
async fn account_properties_are_kept_and_one_call_keeps_to_one_namespace() {
    let w = world("iam-properties", Mode::Soft, &[]);
    assert_eq!(
        ok(&w, "users", "GetAccountProperties", json!({})).await,
        json!({"Properties": {}})
    );
    ok(
        &w,
        "users",
        "PutAccountProperties",
        json!({"Properties": {"billing/contact": "ops@example.com", "billing/team": "market"}}),
    )
    .await;
    let (status, refused) = op(
        &w,
        "users",
        "PutAccountProperties",
        json!({"Properties": {"billing/a": "1", "security/b": "2"}}),
    )
    .await;
    assert_eq!(status, 400, "{refused}");
    let kept = ok(&w, "users", "GetAccountProperties", json!({})).await;
    assert_eq!(kept["Properties"]["billing/team"], "market");
}

#[tokio::test]
async fn a_delegation_request_is_taken_accepted_and_finalized_from_its_page() {
    let w = world("iam-delegation", Mode::Soft, &[]);
    let topic = w
        .app("sns", "CreateTopic", &json!({"Name": "partner"}))
        .await;
    let made = w
        .app(
            "iam",
            "CreateDelegationRequest",
            &json!({
                "Description": "Read the reports bucket", "RequestorWorkflowId": "workflow-1",
                "NotificationChannel": topic["TopicArn"], "SessionDuration": 900,
                "Permissions": {"PolicyTemplateArn": "arn:aws:iam::aws:delegation-template/reports"},
            }),
        )
        .await;
    let id = made["DelegationRequestId"].as_str().unwrap().to_owned();
    let page = format!("{BASE}/delegation-requests/{id}");

    // Unassigned: not listed (no owner yet), but its page opens.
    let (status, list) = w.get(&format!("{BASE}/delegation-requests")).await;
    assert_eq!(status, 200, "{list}");
    assert_eq!(list["rows"], json!([]));
    let (status, detail) = w.get(&page).await;
    assert_eq!(status, 200, "{detail}");
    assert_eq!(world::field(&detail, "State")["value"], "UNASSIGNED");

    let by_id = json!({"DelegationRequestId": id});
    ok(
        &w,
        "delegation-requests",
        "AssociateDelegationRequest",
        by_id.clone(),
    )
    .await;
    ok(
        &w,
        "delegation-requests",
        "UpdateDelegationRequest",
        json!({"DelegationRequestId": id, "Notes": "Fine for the nightly export"}),
    )
    .await;
    ok(
        &w,
        "delegation-requests",
        "AcceptDelegationRequest",
        by_id.clone(),
    )
    .await;
    ok(
        &w,
        "delegation-requests",
        "SendDelegationToken",
        by_id.clone(),
    )
    .await;
    let got = ok(
        &w,
        "delegation-requests",
        "GetDelegationRequest",
        by_id.clone(),
    )
    .await;
    assert_eq!(got["DelegationRequest"]["State"], "FINALIZED");
    assert_eq!(
        got["DelegationRequest"]["Notes"],
        "Fine for the nightly export"
    );
    let summary = ok(
        &w,
        "delegation-requests",
        "GetHumanReadableSummary",
        json!({"EntityArn": format!("arn:aws:iam::000000000000:delegation-request/{id}")}),
    )
    .await;
    assert!(
        summary["SummaryContent"]
            .as_str()
            .unwrap()
            .contains("finalized"),
        "{summary}"
    );

    // Owned now: listed, and counted by the dashboard's read.
    let (_, list) = w.get(&format!("{BASE}/delegation-requests")).await;
    assert_eq!(list["rows"][0]["name"], id.as_str());
    let counted = ok(&w, "users", "ListDelegationRequests", json!({})).await;
    assert_eq!(
        counted["DelegationRequests"].as_array().map(Vec::len),
        Some(1)
    );

    // A finalized request cannot be rejected: IAM's refusal is the page's to show.
    let (status, refused) = op(&w, "delegation-requests", "RejectDelegationRequest", by_id).await;
    assert_eq!(status, 400, "{refused}");
    assert!(refused.to_string().contains("FINALIZED"), "{refused}");
    // The kind makes only what it lists.
    let (status, _) = op(
        &w,
        "delegation-requests",
        "CreateDelegationRequest",
        json!({}),
    )
    .await;
    assert_eq!(status, 404);
}
