//! Conditions on what a key is: its aliases, tags, spec, usage and origin, as AWS documents them (developer guide, "AWS KMS condition
//! keys" and "ABAC for AWS KMS"). The policies are evaluated as IAM evaluates them.

use aws_iam_policy::{Context, Policies, Request, Subject, evaluate, parse};
use serde_json::{Value, json};

use super::World;

const ACCOUNT: &str = "000000000000";

/// Whether a user whose one policy allows `action` on every key under `condition` may make the call.
fn allowed(w: &World, op: &str, request: &Value, condition: &Value) -> bool {
    let call = w.h.call(w.h.op(op), request).unwrap();
    let statement = json!({"Effect": "Allow", "Action": format!("kms:{op}"), "Resource": "*", "Condition": condition});
    let policy = parse(&json!({"Version": "2012-10-17", "Statement": [statement]}).to_string())
        .unwrap()
        .unwrap();
    let subject = Subject {
        arns: vec![format!("arn:aws:iam::{ACCOUNT}:user/payments")],
        account: ACCOUNT.to_owned(),
        service: None,
    };
    w.core.needs(&call).iter().all(|need| {
        let mut context = Context::new();
        for (key, values) in &need.context {
            context.set_many(key, values.clone());
        }
        let on = parse(need.policy.as_deref().unwrap_or("{\"Statement\":[]}"))
            .unwrap()
            .unwrap();
        evaluate(
            &Policies {
                identity: &[&policy],
                resource: need.gate.then_some(&[&on][..]),
                resource_gate: need.gate,
                ..Policies::default()
            },
            &Request {
                action: &need.action,
                resource: &need.resource,
                context: &context,
                subject: &subject,
            },
        )
        .allowed()
    })
}

fn alias(w: &mut World, name: &str, key: &str) {
    w.ok(
        "CreateAlias",
        &json!({"AliasName": name, "TargetKeyId": key}),
    );
}

#[test]
fn a_resource_aliases_condition_is_met_by_the_keys_alias_however_the_key_is_named() {
    let mut w = World::new();
    let key = w.key(&json!({}));
    let bare = w.key(&json!({}));
    alias(&mut w, "alias/finance-key", &key);
    alias(&mut w, "alias/other", &key);
    let any = json!({"ForAnyValue:StringEquals": {"kms:ResourceAliases": "alias/finance-key"}});
    let ask = |id: &str| json!({"KeyId": id, "KeySpec": "AES_256"});
    let arn = format!("arn:aws:kms:us-east-1:{ACCOUNT}:key/{key}");
    for id in ["alias/finance-key", "alias/other", &key, &arn] {
        assert!(allowed(&w, "GenerateDataKey", &ask(id), &any), "{id}");
    }
    assert!(!allowed(&w, "GenerateDataKey", &ask(&bare), &any));
    // A management operation is on the key too, and a pattern fits.
    let like = json!({"ForAnyValue:StringLike": {"kms:ResourceAliases": "alias/fin*"}});
    let rotate = json!({"KeyId": key});
    assert!(allowed(&w, "EnableKeyRotation", &rotate, &like));
    // Every alias of the key must fit under ForAllValues, which a key with none passes.
    let all = json!({"ForAllValues:StringLike": {"kms:ResourceAliases": "alias/fin*"}});
    assert!(!allowed(&w, "GenerateDataKey", &ask(&key), &all));
    assert!(allowed(&w, "GenerateDataKey", &ask(&bare), &all));
}

#[test]
fn a_request_alias_condition_is_met_only_by_that_alias_in_the_request() {
    let mut w = World::new();
    let key = w.key(&json!({}));
    alias(&mut w, "alias/finance-key", &key);
    alias(&mut w, "alias/other", &key);
    let cond = json!({"StringEquals": {"kms:RequestAlias": "alias/finance-key"}});
    let arn = format!("arn:aws:kms:us-east-1:{ACCOUNT}:alias/finance-key");
    for (id, want) in [
        ("alias/finance-key", true),
        (&arn, true),
        ("alias/other", false),
        (&key, false),
    ] {
        let ask = json!({"KeyId": id, "Plaintext": "aGk="});
        assert_eq!(allowed(&w, "Encrypt", &ask, &cond), want, "{id}");
    }
}

#[test]
fn a_condition_may_ask_the_keys_tags_spec_usage_and_origin() {
    let mut w = World::new();
    let tags = json!([{"TagKey": "team", "TagValue": "payments"}]);
    let key = w.key(&json!({"KeySpec": "RSA_2048", "KeyUsage": "SIGN_VERIFY", "Tags": tags}));
    let ask = json!({"KeyId": key});
    for (name, yes, no) in [
        ("aws:ResourceTag/team", "payments", "web"),
        ("kms:KeySpec", "RSA_2048", "SYMMETRIC_DEFAULT"),
        ("kms:KeyUsage", "SIGN_VERIFY", "ENCRYPT_DECRYPT"),
        ("kms:KeyOrigin", "AWS_KMS", "EXTERNAL"),
    ] {
        let cond = |v: &str| json!({"StringEquals": {name: v}});
        assert!(allowed(&w, "DescribeKey", &ask, &cond(yes)), "{name}");
        assert!(!allowed(&w, "DescribeKey", &ask, &cond(no)), "{name}");
    }
    let single = json!({"Bool": {"kms:MultiRegion": "false"}});
    assert!(allowed(&w, "DescribeKey", &ask, &single));
    // A key about to be made is what the request says.
    let spec = json!({"StringLike": {"kms:KeySpec": "RSA_*"}});
    let make = |s: &str| json!({"KeySpec": s, "KeyUsage": "SIGN_VERIFY"});
    assert!(allowed(&w, "CreateKey", &make("RSA_4096"), &spec));
    assert!(!allowed(&w, "CreateKey", &make("ECC_NIST_P256"), &spec));
}
