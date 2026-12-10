//! Delegation requests through their states, the exchange token, and the credentials it is traded for.

use serde_json::{Value, json};

use super::{START, World};

const DAY_MS: i64 = 24 * 60 * 60 * 1000;

fn create(w: &mut World, workflow: &str) -> String {
    let asked = json!({
        "Description": "Read the reports bucket", "RequestorWorkflowId": workflow,
        "NotificationChannel": "arn:aws:sns:us-east-1:000000000000:partner", "SessionDuration": 7200,
        "Permissions": {"PolicyTemplateArn": "arn:aws:iam::aws:delegation-template/reports-read",
            "Parameters": [{"Name": "BucketName", "Values": ["reports"], "Type": "string"}]},
        "RequestMessage": "For the quarterly export",
    });
    let out = w.ok("CreateDelegationRequest", &asked);
    let id = out["DelegationRequestId"].as_str().unwrap().to_owned();
    assert!(id.starts_with("dr-"));
    assert!(out["ConsoleDeepLink"].as_str().unwrap().ends_with(&id));
    id
}

fn state(w: &mut World, id: &str) -> Value {
    w.ok("GetDelegationRequest", &json!({"DelegationRequestId": id}))["DelegationRequest"]["State"]
        .clone()
}

fn step(w: &mut World, op: &str, id: &str) {
    w.ok(op, &json!({"DelegationRequestId": id}));
}

#[test]
fn a_request_goes_from_unassigned_to_finalized_and_its_token_gives_the_accepters_credentials() {
    let mut w = World::new();
    let id = create(&mut w, "wf-0001");
    assert_eq!(state(&mut w, &id), "UNASSIGNED");
    // An unowned request is not listed.
    assert_eq!(
        w.ok("ListDelegationRequests", &json!({}))["DelegationRequests"],
        json!([])
    );
    // Out of order: nothing to accept yet.
    let (code, _) = w.err(
        "AcceptDelegationRequest",
        &json!({"DelegationRequestId": id}),
    );
    assert_eq!(code, "InvalidInputException");

    step(&mut w, "AssociateDelegationRequest", &id);
    assert_eq!(state(&mut w, &id), "ASSIGNED");
    w.ok(
        "UpdateDelegationRequest",
        &json!({"DelegationRequestId": id, "Notes": "please approve"}),
    );
    let got = w.ok(
        "GetDelegationRequest",
        &json!({"DelegationRequestId": id, "DelegationPermissionCheck": true}),
    );
    let d = &got["DelegationRequest"];
    assert_eq!(
        (d["State"].as_str(), d["Notes"].as_str()),
        (Some("PENDING_APPROVAL"), Some("please approve"))
    );
    assert_eq!(d["OwnerId"], "arn:aws:iam::000000000000:root");
    assert_eq!(d["OwnerAccountId"], "000000000000");
    assert_eq!(got["PermissionCheckStatus"], "COMPLETE");
    let listed = w.ok("ListDelegationRequests", &json!({}));
    assert_eq!(listed["DelegationRequests"][0]["DelegationRequestId"], id);
    finalize_and_trade(&mut w, &id);
}

fn finalize_and_trade(w: &mut World, id: &str) {
    let id = id.to_owned();
    step(w, "AcceptDelegationRequest", &id);
    assert_eq!(state(w, &id), "ACCEPTED");
    w.core.outbox.clear();
    step(w, "SendDelegationToken", &id);
    assert_eq!(state(w, &id), "FINALIZED");
    // Settled: neither rejected nor sent twice.
    assert_eq!(
        w.err(
            "RejectDelegationRequest",
            &json!({"DelegationRequestId": id})
        )
        .0,
        "InvalidInputException"
    );
    assert_eq!(
        w.err("SendDelegationToken", &json!({"DelegationRequestId": id}))
            .0,
        "InvalidInputException"
    );

    // The token went to the partner's topic.
    let d = w.core.held.delegations.get(&id).unwrap().clone();
    let token = w.core.trade_in_token(&d);
    let out = w.sts_ok("GetDelegatedAccessToken", &json!({"TradeInToken": token}));
    assert_eq!(out["AssumedPrincipal"], "arn:aws:iam::000000000000:root");
    let expires = out["Credentials"]["Expiration"].as_f64().unwrap() as i64;
    assert_eq!(expires, START / 1000 + 7200);
    assert!(
        out["Credentials"]["AccessKeyId"]
            .as_str()
            .unwrap()
            .starts_with("ASIA")
    );

    // Two hours on, the token is spent.
    w.clock.advance(7200 * 1000);
    assert_eq!(
        w.sts_err("GetDelegatedAccessToken", &json!({"TradeInToken": token}))
            .0,
        "ExpiredTradeInTokenException"
    );
    assert_eq!(
        w.sts_err("GetDelegatedAccessToken", &json!({"TradeInToken": "a.b.c"}))
            .0,
        "ValidationError"
    );
}

#[test]
fn the_send_and_the_state_changes_are_queued_for_the_partners_topic() {
    let mut w = World::new();
    let id = create(&mut w, "wf-0002");
    step(&mut w, "AssociateDelegationRequest", &id);
    step(&mut w, "AcceptDelegationRequest", &id);
    w.core.outbox.clear();
    step(&mut w, "SendDelegationToken", &id);
    let sent: Vec<Value> = w
        .core
        .outbox
        .iter()
        .map(|(topic, m)| {
            assert_eq!(topic, "arn:aws:sns:us-east-1:000000000000:partner");
            serde_json::from_str(m).unwrap()
        })
        .collect();
    assert_eq!(sent.len(), 2);
    assert_eq!(
        (sent[0]["Type"].as_str(), sent[0]["State"].as_str()),
        (Some("StateChange"), Some("FINALIZED"))
    );
    assert_eq!(sent[1]["Type"], "ExchangeToken");
    assert_eq!(sent[1]["RequestorWorkflowId"], "wf-0002");
    assert!(
        sent[1]["ExchangeToken"]
            .as_str()
            .unwrap()
            .starts_with("eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9.")
    );
}

#[test]
fn a_request_is_rejected_or_expires_and_a_workflow_id_is_used_once() {
    let mut w = World::new();
    let id = create(&mut w, "wf-0003");
    assert_eq!(
        w.err("CreateDelegationRequest", &json!({"Description": "x", "RequestorWorkflowId": "wf-0003",
            "NotificationChannel": "arn:aws:sns:us-east-1:000000000000:p", "SessionDuration": 900, "Permissions": {}})).0,
        "EntityAlreadyExistsException"
    );
    step(&mut w, "AssociateDelegationRequest", &id);
    w.ok(
        "RejectDelegationRequest",
        &json!({"DelegationRequestId": id, "Notes": "not now"}),
    );
    let d = w.ok("GetDelegationRequest", &json!({"DelegationRequestId": id}))["DelegationRequest"]
        .clone();
    assert_eq!(
        (d["State"].as_str(), d["RejectionReason"].as_str()),
        (Some("REJECTED"), Some("not now"))
    );
    assert_eq!(
        w.err(
            "AcceptDelegationRequest",
            &json!({"DelegationRequestId": id})
        )
        .0,
        "InvalidInputException"
    );

    // An unassigned request lives a day.
    let other = create(&mut w, "wf-0004");
    w.clock.advance(DAY_MS);
    assert_eq!(state(&mut w, &other), "EXPIRED");
    assert_eq!(
        w.err(
            "AssociateDelegationRequest",
            &json!({"DelegationRequestId": other})
        )
        .0,
        "InvalidInputException"
    );
    assert_eq!(
        w.err(
            "GetDelegationRequest",
            &json!({"DelegationRequestId": "dr-0000000000000000"})
        )
        .0,
        "NoSuchEntityException"
    );
}

#[test]
fn the_summary_is_plain_and_says_what_is_asked() {
    let mut w = World::new();
    let id = create(&mut w, "wf-0005");
    let arn = format!("arn:aws:iam::000000000000:delegation-request/{id}");
    let out = w.ok(
        "GetHumanReadableSummary",
        &json!({"EntityArn": arn, "Locale": "en-GB"}),
    );
    assert_eq!(
        (out["SummaryState"].as_str(), out["Locale"].as_str()),
        (Some("AVAILABLE"), Some("en-GB"))
    );
    assert_eq!(
        out["SummaryContent"],
        "Account 000000000000 asks for temporary access to any account that takes this request for 2 hours. \
         The permissions come from the policy template arn:aws:iam::aws:delegation-template/reports-read. \
         BucketName is reports. The requestor describes it as \"Read the reports bucket\". \
         Its message: \"For the quarterly export\". The request is unassigned."
    );
    assert_eq!(
        w.err(
            "GetHumanReadableSummary",
            &json!({"EntityArn": "arn:aws:iam::000000000000:role/r"})
        )
        .0,
        "InvalidInputException"
    );
}
