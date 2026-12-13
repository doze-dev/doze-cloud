//! The Resources API against real services on a real bus: each descriptor's create, list, detail, reveal and delete, made as
//! the caller `console`, seen in the Live record, and allowed under `--iam enforce`; IAM, API Gateway and CloudFormation with their
//! related lists; the console's own calls set apart, a bucket's region and its absent configuration, AWS managed keys set aside,
//! and a subscription added from its topic.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod support;
#[path = "resources/world.rs"]
mod world;

use aws_peers::Mode;
use axum::http::header;
use serde_json::{Value, json};
use support::{json as answer, keys, ts_keys};
use world::{World, encode, field, firsts, sub, world, write};

#[tokio::test]
async fn a_queue_is_created_listed_opened_and_deleted_as_the_console_and_live_shows_it() {
    let w = world("sqs", Mode::Enforce, &[]);
    let base = "/api/v1/resources/sqs/queues";
    let dlq = w
        .round_trip(base, &json!({"QueueName": "orders-dlq"}), "orders-dlq")
        .await;
    assert_eq!(dlq, "orders-dlq");
    let form = json!({"QueueName": "orders", "VisibilityTimeout": "45"});
    w.round_trip(base, &form, "orders").await;
    let (_, list) = w.get(base).await;
    assert_eq!(list["operation"], "ListQueues");
    let titles: Vec<&str> = list["columns"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["title"].as_str().unwrap())
        .collect();
    assert_eq!(
        titles,
        [
            "Type",
            "Messages available",
            "In flight",
            "Dead-letter queue",
            "Created",
            "SQS-managed encryption",
            "KMS key",
            "Content-based deduplication"
        ]
    );
    let (_, detail) = w.get(&format!("{base}/orders")).await;
    assert_eq!(field(&detail, "Visibility timeout")["value"], "45");
    assert_eq!(field(&detail, "Type")["value"], "Standard");
    assert!(
        field(&detail, "URL")["value"]
            .as_str()
            .unwrap()
            .ends_with("/000000000000/orders")
    );
    assert_eq!(
        detail["operations"],
        json!([
            "GetQueueUrl",
            "GetQueueAttributes",
            "ListEventSourceMappings",
            "ListSubscriptions",
            "ListDeadLetterSourceQueues"
        ])
    );
    // The detail's recent calls are the record's calls that acted on this queue.
    let calls = detail["calls"].as_array().unwrap();
    assert!(!calls.is_empty());
    assert!(calls.iter().all(|c| c["caller"] == "console"), "{calls:?}");
    // A missing queue is the service's own refusal.
    let (status, missing) = w.get(&format!("{base}/nope")).await;
    assert_eq!(
        (status, missing["code"].as_str()),
        (400, Some("QueueDoesNotExist")),
        "{missing}"
    );
    w.delete(base, "orders").await;
    let live = w.live();
    for want in [
        "console sqs CreateQueue",
        "console sqs ListQueues",
        "console sqs GetQueueAttributes",
        "console sqs DeleteQueue",
    ] {
        assert!(live.iter().any(|l| l == want), "{want} not in {live:?}");
    }
    assert!(live.iter().all(|l| l.starts_with("console ")), "{live:?}");
}

#[tokio::test]
async fn a_topic_and_its_subscription_link_to_each_other_and_to_the_queue() {
    let w = world("sns", Mode::Soft, &[]);
    w.send(
        "POST",
        "/api/v1/resources/sqs/queues",
        &json!({"QueueName": "inbox"}),
    )
    .await;
    let topic = w
        .round_trip(
            "/api/v1/resources/sns/topics",
            &json!({"Name": "orders"}),
            "orders",
        )
        .await;
    assert_eq!(topic, "orders");
    let arn = "arn:aws:sns:us-east-1:000000000000:orders";
    let form = json!({"TopicArn": arn, "Protocol": "sqs", "Endpoint": "arn:aws:sqs:us-east-1:000000000000:inbox"});
    let sub = w
        .round_trip("/api/v1/resources/sns/subscriptions", &form, "")
        .await;
    assert!(sub.starts_with(&format!("{arn}:")), "{sub}");
    let (_, detail) = w
        .get(&format!(
            "/api/v1/resources/sns/subscriptions/{}",
            encode(&sub)
        ))
        .await;
    assert_eq!(
        field(&detail, "Endpoint")["link"],
        json!({"service": "sqs", "kind": "queues", "name": "inbox"})
    );
    assert_eq!(
        field(&detail, "Topic")["link"],
        json!({"service": "sns", "kind": "topics", "name": "orders"})
    );
    let (_, topic) = w.get("/api/v1/resources/sns/topics/orders").await;
    let subs = &topic["subs"][0];
    assert_eq!(subs["title"], "Subscriptions");
    assert_eq!(subs["rows"][0]["link"]["name"], sub.as_str());
    w.delete("/api/v1/resources/sns/subscriptions", &sub).await;
    w.delete("/api/v1/resources/sns/topics", "orders").await;
}

#[tokio::test]
async fn a_bucket_shows_its_objects_and_a_table_its_keys() {
    let w = world("data", Mode::Enforce, &[]);
    w.round_trip(
        "/api/v1/resources/s3/buckets",
        &json!({"Bucket": "photos"}),
        "photos",
    )
    .await;
    let (_, detail) = w.get("/api/v1/resources/s3/buckets/photos").await;
    // Its objects are its Objects tab, not a flat list repeated under the details: the only lists are what it notifies (none yet).
    let subs = detail["subs"].as_array().unwrap();
    assert!(
        subs.iter().all(
            |s| s["title"].as_str().unwrap().starts_with("Notifies ") && s["rows"] == json!([])
        )
    );
    assert_eq!(detail["deep"][0]["id"], "objects");
    w.delete("/api/v1/resources/s3/buckets", "photos").await;
    let form = json!({"TableName": "orders", "PartitionKey": "id", "PartitionKeyType": "S", "SortKey": "", "SortKeyType": "S"});
    w.round_trip("/api/v1/resources/dynamodb/tables", &form, "orders")
        .await;
    let (_, detail) = w.get("/api/v1/resources/dynamodb/tables/orders").await;
    assert_eq!(field(&detail, "Partition key")["value"], "id");
    assert_eq!(field(&detail, "Sort key")["value"], Value::Null);
    let form = json!({"TableName": "events", "PartitionKey": "pk", "PartitionKeyType": "S", "SortKey": "at", "SortKeyType": "N"});
    w.round_trip("/api/v1/resources/dynamodb/tables", &form, "events")
        .await;
    let (_, detail) = w.get("/api/v1/resources/dynamodb/tables/events").await;
    assert_eq!(field(&detail, "Sort key")["value"], "at");
    w.delete("/api/v1/resources/dynamodb/tables", "events")
        .await;
    // A select that is not one of its choices is the console's own refusal, before any call.
    let bad = json!({"TableName": "x", "PartitionKey": "id", "PartitionKeyType": "Q"});
    let (status, refused) = w
        .send("POST", "/api/v1/resources/dynamodb/tables", &bad)
        .await;
    assert_eq!(
        (status, refused["code"].as_str()),
        (400, Some("BAD_REQUEST")),
        "{refused}"
    );
}

#[tokio::test]
async fn a_secret_and_a_secure_parameter_stay_hidden_until_revealed() {
    let w = world("secrets", Mode::Enforce, &[]);
    let form = json!({"Name": "market/prod/stripe", "SecretString": "sk_live_1", "Description": "the key"});
    let name = w
        .round_trip(
            "/api/v1/resources/secretsmanager/secrets",
            &form,
            "market/prod/stripe",
        )
        .await;
    let one = format!("/api/v1/resources/secretsmanager/secrets/{}", encode(&name));
    let (_, detail) = w.get(&one).await;
    assert!(!detail.to_string().contains("sk_live_1"), "{detail}");
    assert_eq!(field(&detail, "Value")["hidden"], true);
    assert_eq!(detail["reveal"], "Reveal value");
    let before = w.live().len();
    let (status, shown) = w.send("POST", &format!("{one}/reveal"), &json!({})).await;
    assert_eq!(status, 200, "{shown}");
    assert_eq!(
        shown,
        json!({"value": "sk_live_1", "operation": "GetSecretValue"})
    );
    // Secrets Manager decrypts the value with KMS for the console: that call is the console's too.
    assert_eq!(
        w.live()[before..],
        [
            "console kms Decrypt",
            "console secretsmanager GetSecretValue"
        ]
    );
    // A secret is marked for deletion, not removed: it stays listed, with the day it was marked.
    let (status, _) = w.send("DELETE", &one, &json!({})).await;
    assert_eq!(status, 200);

    let form = json!({"Name": "/market/db", "Type": "SecureString", "Value": "hunter2"});
    let name = w
        .round_trip("/api/v1/resources/ssm/parameters", &form, "/market/db")
        .await;
    let one = format!("/api/v1/resources/ssm/parameters/{}", encode(&name));
    let (_, detail) = w.get(&one).await;
    assert!(!detail.to_string().contains("hunter2"), "{detail}");
    assert_eq!(field(&detail, "Value")["hidden"], true);
    let (_, shown) = w.send("POST", &format!("{one}/reveal"), &json!({})).await;
    assert_eq!(shown["value"], "hunter2");
    let form = json!({"Name": "plain", "Type": "String", "Value": "visible"});
    w.round_trip("/api/v1/resources/ssm/parameters", &form, "plain")
        .await;
    let (_, detail) = w.get("/api/v1/resources/ssm/parameters/plain").await;
    assert_eq!(field(&detail, "Value")["value"], "visible");
    w.delete("/api/v1/resources/ssm/parameters", "/market/db")
        .await;
}

#[tokio::test]
async fn a_key_is_made_and_scheduled_for_deletion_and_functions_list_empty() {
    let w = world("kms", Mode::Enforce, &[]);
    let form = json!({"Description": "orders", "KeySpec": "SYMMETRIC_DEFAULT", "KeyUsage": "ENCRYPT_DECRYPT"});
    let id = w.round_trip("/api/v1/resources/kms/keys", &form, "").await;
    let (_, detail) = w.get(&format!("/api/v1/resources/kms/keys/{id}")).await;
    assert_eq!(field(&detail, "State")["value"], "Enabled");
    let (status, _) = w
        .send(
            "DELETE",
            &format!("/api/v1/resources/kms/keys/{id}"),
            &json!({}),
        )
        .await;
    assert_eq!(status, 200);
    let (_, detail) = w.get(&format!("/api/v1/resources/kms/keys/{id}")).await;
    assert_eq!(field(&detail, "State")["value"], "PendingDeletion");
    let (status, list) = w.get("/api/v1/resources/lambda/functions").await;
    assert_eq!((status, &list["rows"]), (200, &json!([])), "{list}");
    assert_eq!(list["create"], Value::Null);
}

#[tokio::test]
async fn the_index_counts_what_is_served_and_says_what_is_not_described() {
    let w = world("index", Mode::Soft, &["sqs", "kms"]);
    w.send(
        "POST",
        "/api/v1/resources/sqs/queues",
        &json!({"QueueName": "a"}),
    )
    .await;
    w.send(
        "POST",
        "/api/v1/resources/sqs/queues",
        &json!({"QueueName": "b"}),
    )
    .await;
    let (status, index) = w.get("/api/v1/resources").await;
    assert_eq!(status, 200, "{index}");
    assert_eq!(keys(&index), ts_keys("ResourcesIndex"));
    let svc = |n: &str| {
        index["services"]
            .as_array()
            .unwrap()
            .iter()
            .find(|s| s["name"] == n)
            .unwrap()
            .clone()
    };
    let sqs = svc("sqs");
    assert_eq!(keys(&sqs), ts_keys("ResourceService"));
    assert_eq!(
        (&sqs["group"], &sqs["served"], &sqs["described"]),
        (&json!("Messaging and events"), &json!(true), &json!(true))
    );
    assert_eq!(keys(&sqs["kinds"][0]), ts_keys("KindCount"));
    assert_eq!(
        (&sqs["kinds"][0]["count"], &sqs["kinds"][0]["names"]),
        (&json!(2), &json!(["a", "b"]))
    );
    // A service this run does not serve is not woken to be counted, and its pages say why.
    let sns = svc("sns");
    assert_eq!(
        (&sns["served"], &sns["kinds"][0]["count"]),
        (&json!(false), &Value::Null)
    );
    let (status, refused) = w.get("/api/v1/resources/sns/topics").await;
    assert_eq!(
        (status, refused["code"].as_str()),
        (409, Some("NOT_SERVED"))
    );
    assert_eq!(svc("iam")["described"], true);
    // Without counts nothing is called.
    let before = w.live().len();
    let (_, bare) = w.get("/api/v1/resources?counts=no").await;
    assert_eq!(w.live().len(), before);
    assert_eq!(bare["services"][0]["kinds"][0]["count"], Value::Null);
    assert!(
        svc("sts")["note"]
            .as_str()
            .unwrap()
            .contains("no resources")
    );
    // Writes need the same-origin proof.
    let mut req = write(
        "POST",
        "/api/v1/resources/sqs/queues",
        &json!({"QueueName": "c"}),
    );
    req.headers_mut().remove(header::ORIGIN);
    let (status, _) = answer(&w.app, req).await;
    assert_eq!(status, 403);
}

#[tokio::test]
async fn under_iam_enforce_a_user_with_no_policy_is_refused_where_the_console_is_allowed() {
    let w = world("enforce", Mode::Enforce, &[]);
    let peers = w.state.facts.peers.clone().unwrap();
    let root = aws_wire::service::Caller {
        access_key_id: "test".to_owned(),
        account_id: "000000000000".to_owned(),
        region: "us-east-1".to_owned(),
        endpoint: "http://127.0.0.1:4566".to_owned(),
        service: None,
        session_token: None,
    };
    peers
        .call_as(&root, "iam", "CreateUser", &json!({"UserName": "dev"}))
        .await
        .unwrap();
    let key = peers
        .call_as(&root, "iam", "CreateAccessKey", &json!({"UserName": "dev"}))
        .await
        .unwrap();
    let dev = aws_wire::service::Caller {
        access_key_id: key["AccessKey"]["AccessKeyId"].as_str().unwrap().to_owned(),
        ..root
    };
    let refused = peers
        .call_as(&dev, "sqs", "ListQueues", &json!({}))
        .await
        .unwrap_err();
    assert_eq!(refused.code, "AccessDeniedException", "{refused:?}");
    let (status, list) = w.get("/api/v1/resources/sqs/queues").await;
    assert_eq!(status, 200, "{list}");
}

#[tokio::test]
async fn a_role_is_made_from_its_trust_template_and_a_user_never_shows_a_secret() {
    let w = world("iam", Mode::Enforce, &[]);
    let (_, list) = w.get("/api/v1/resources/iam/roles").await;
    let trust = list["create"]["inputs"][1]["value"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(trust.contains("lambda.amazonaws.com"), "{trust}");
    let form = json!({"RoleName": "orders-handler", "AssumeRolePolicyDocument": trust, "Description": "runs orders"});
    w.round_trip("/api/v1/resources/iam/roles", &form, "orders-handler")
        .await;
    let (_, detail) = w.get("/api/v1/resources/iam/roles/orders-handler").await;
    let doc: Value =
        serde_json::from_str(field(&detail, "Trust policy")["value"].as_str().unwrap()).unwrap();
    assert_eq!(
        doc["Statement"][0]["Principal"]["Service"],
        "lambda.amazonaws.com"
    );
    assert_eq!(field(&detail, "Last used")["value"], "Never");
    w.delete("/api/v1/resources/iam/roles", "orders-handler")
        .await;

    w.round_trip(
        "/api/v1/resources/iam/users",
        &json!({"UserName": "ci"}),
        "ci",
    )
    .await;
    let key = w
        .app("iam", "CreateAccessKey", &json!({"UserName": "ci"}))
        .await;
    let secret = key["AccessKey"]["SecretAccessKey"].as_str().unwrap();
    let id = key["AccessKey"]["AccessKeyId"].as_str().unwrap();
    let (_, user) = w.get("/api/v1/resources/iam/users/ci").await;
    assert_eq!(firsts(sub(&user, "Access keys")), [id]);
    assert!(!user.to_string().contains(secret), "{user}");
    // A user with a key is refused by IAM itself, in its words.
    let (status, refused) = w
        .send("DELETE", "/api/v1/resources/iam/users/ci", &json!({}))
        .await;
    assert!(
        status >= 400
            && refused["code"]
                .as_str()
                .unwrap()
                .starts_with("DeleteConflict"),
        "{refused}"
    );
}

#[tokio::test]
async fn a_policy_shows_what_it_is_attached_to_and_a_group_its_users() {
    let w = world("iam-policies", Mode::Enforce, &[]);
    w.app("iam", "CreateUser", &json!({"UserName": "ci"})).await;
    let (_, list) = w.get("/api/v1/resources/iam/policies").await;
    let document = list["create"]["inputs"][1]["value"]
        .as_str()
        .unwrap()
        .to_owned();
    let form = json!({"PolicyName": "orders-read", "PolicyDocument": document});
    let arn = w
        .round_trip("/api/v1/resources/iam/policies", &form, "orders-read")
        .await;
    assert_eq!(arn, "arn:aws:iam::000000000000:policy/orders-read");
    w.app(
        "iam",
        "AttachUserPolicy",
        &json!({"UserName": "ci", "PolicyArn": arn}),
    )
    .await;
    let (_, policy) = w
        .get(&format!("/api/v1/resources/iam/policies/{}", encode(&arn)))
        .await;
    assert!(
        field(&policy, "Document")["value"]
            .as_str()
            .unwrap()
            .contains("s3:GetObject"),
        "{policy}"
    );
    assert_eq!(sub(&policy, "Users")["rows"][0]["link"]["name"], "ci");
    let (_, user) = w.get("/api/v1/resources/iam/users/ci").await;
    assert_eq!(
        sub(&user, "Attached policies")["rows"][0]["link"],
        json!({"service": "iam", "kind": "policies", "name": arn})
    );
    w.round_trip(
        "/api/v1/resources/iam/groups",
        &json!({"GroupName": "devs"}),
        "devs",
    )
    .await;
    w.app(
        "iam",
        "AddUserToGroup",
        &json!({"UserName": "ci", "GroupName": "devs"}),
    )
    .await;
    let (_, group) = w.get("/api/v1/resources/iam/groups/devs").await;
    assert_eq!(firsts(sub(&group, "Users")), ["ci"]);
}

#[tokio::test]
async fn apis_of_both_kinds_show_their_stages_and_a_stack_its_resources_and_outputs() {
    let w = world("apis", Mode::Soft, &[]);
    let id = w
        .round_trip(
            "/api/v1/resources/apigateway/restapis",
            &json!({"name": "orders-api", "endpointType": "REGIONAL"}),
            "orders-api",
        )
        .await;
    let (_, detail) = w
        .get(&format!("/api/v1/resources/apigateway/restapis/{id}"))
        .await;
    assert_eq!(firsts(sub(&detail, "Resources")), ["/"]);
    assert_eq!(sub(&detail, "Stages")["error"], Value::Null);
    w.delete("/api/v1/resources/apigateway/restapis", &id).await;
    let id = w
        .round_trip(
            "/api/v1/resources/apigateway/apis",
            &json!({"Name": "orders-http", "ProtocolType": "HTTP"}),
            "orders-http",
        )
        .await;
    let (_, detail) = w
        .get(&format!("/api/v1/resources/apigateway/apis/{id}"))
        .await;
    assert_eq!(field(&detail, "Protocol")["value"], "HTTP");
    w.delete("/api/v1/resources/apigateway/apis", &id).await;
}

#[tokio::test]
async fn a_stack_made_from_a_template_shows_its_resources_outputs_and_events() {
    let w = world("stack", Mode::Soft, &[]);
    let template = json!({"Resources": {"Inbox": {"Type": "AWS::SQS::Queue", "Properties": {"QueueName": "stack-inbox"}}},
        "Outputs": {"InboxUrl": {"Value": {"Ref": "Inbox"}, "Description": "the queue"}}});
    w.app(
        "cloudformation",
        "CreateStack",
        &json!({"StackName": "market", "TemplateBody": template.to_string()}),
    )
    .await;
    let mut detail = Value::Null;
    for _ in 0..100 {
        detail = w
            .get("/api/v1/resources/cloudformation/stacks/market")
            .await
            .1;
        if field(&detail, "Status")["value"] == "CREATE_COMPLETE" {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    assert_eq!(
        field(&detail, "Status")["value"],
        "CREATE_COMPLETE",
        "{detail}"
    );
    assert_eq!(firsts(sub(&detail, "Resources")), ["Inbox"]);
    let outputs = sub(&detail, "Outputs");
    assert_eq!(outputs["operation"], "DescribeStacks");
    assert_eq!(outputs["rows"][0]["cells"][0], "InboxUrl");
    assert!(
        outputs["rows"][0]["cells"][1]
            .as_str()
            .unwrap()
            .ends_with("/stack-inbox")
    );
    // Its events are a page of their own.
    let (_, events) = w
        .send(
            "POST",
            "/api/v1/resources/cloudformation/stacks/market/op/DescribeStackEvents",
            &json!({}),
        )
        .await;
    assert!(
        !events["StackEvents"].as_array().unwrap().is_empty(),
        "{events}"
    );
    // A stack is deleted in the background: it is DELETE_IN_PROGRESS first.
    let (status, done) = w
        .send(
            "DELETE",
            "/api/v1/resources/cloudformation/stacks/market",
            &json!({}),
        )
        .await;
    assert_eq!((status, &done["operation"]), (200, &json!("DeleteStack")));
}

/// The calls of `detail` made by the console, and by others.
fn callers(detail: &Value) -> (usize, usize) {
    let calls = detail["calls"].as_array().unwrap();
    let mine = calls.iter().filter(|c| c["caller"] == "console").count();
    (mine, calls.len() - mine)
}

async fn bucket_and_key_checks(w: &World) {
    w.round_trip(
        "/api/v1/resources/s3/buckets",
        &json!({"Bucket": "photos"}),
        "photos",
    )
    .await;
    let (_, detail) = w.get("/api/v1/resources/s3/buckets/photos").await;
    assert_eq!(field(&detail, "Region")["value"], "us-east-1");
    assert_eq!(field(&detail, "Versioning")["value"], "Disabled");
    assert_ne!(field(&detail, "Created")["value"], Value::Null);
    w.app("s3", "HeadBucket", &json!({"Bucket": "photos"}))
        .await;
    let (_, detail) = w.get("/api/v1/resources/s3/buckets/photos").await;
    let (mine, theirs) = callers(&detail);
    assert!(mine > 0 && theirs == 1, "{mine} {theirs}");
}

#[tokio::test]
async fn the_console_sets_its_own_calls_and_aws_managed_keys_apart() {
    let w = world("apart", Mode::Soft, &[]);
    bucket_and_key_checks(&w).await;
    let form = json!({"Description": "mine", "KeySpec": "SYMMETRIC_DEFAULT", "KeyUsage": "ENCRYPT_DECRYPT"});
    let mine = w.round_trip("/api/v1/resources/kms/keys", &form, "").await;
    // A secret with no key of its own is encrypted with the AWS managed aws/secretsmanager key.
    w.app(
        "secretsmanager",
        "CreateSecret",
        &json!({"Name": "s", "SecretString": "v"}),
    )
    .await;
    let (_, list) = w.get("/api/v1/resources/kms/keys").await;
    let names: Vec<&str> = list["rows"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, [mine.as_str()]);
    assert_eq!(keys(&list["others"]), ts_keys("SetAside"));
    assert_eq!(list["others"]["what"], "AWS managed keys");
    let managed = list["others"]["count"].as_u64().unwrap();
    let (_, all) = w.get("/api/v1/resources/kms/keys?all=yes").await;
    assert_eq!(
        all["rows"].as_array().unwrap().len(),
        1 + usize::try_from(managed).unwrap()
    );
    assert_eq!(all["all"], true);
    let (_, index) = w.get("/api/v1/resources").await;
    let kms = index["services"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["name"] == "kms")
        .unwrap();
    assert_eq!(kms["kinds"][0]["count"], 1);
    assert_eq!(kms["kinds"][0]["others"]["count"], managed);
    assert_eq!(kms["kinds"][1]["id"], "aliases");
    // Every service but STS is described.
    for s in index["services"].as_array().unwrap() {
        assert_eq!(s["described"], s["name"] != "sts", "{s}");
    }
    // The map's lines say which are the console's.
    let (_, flows) = w.get("/api/v1/flows").await;
    let flows = flows["flows"].as_array().unwrap();
    assert!(
        flows
            .iter()
            .any(|f| f["console"] == true && f["caller"] == "console")
    );
    assert!(
        flows
            .iter()
            .any(|f| f["console"] == false && f["caller"] == "app")
    );
}

#[tokio::test]
async fn a_topic_offers_a_subscription_to_itself() {
    let w = world("add", Mode::Soft, &[]);
    w.round_trip(
        "/api/v1/resources/sns/topics",
        &json!({"Name": "orders"}),
        "orders",
    )
    .await;
    let (_, topic) = w.get("/api/v1/resources/sns/topics/orders").await;
    let add = &sub(&topic, "Subscriptions")["add"];
    assert_eq!(keys(add), ts_keys("SubAdd"));
    assert_eq!(
        (&add["kind"], &add["key"], &add["value"]),
        (
            &json!("subscriptions"),
            &json!("TopicArn"),
            &json!("arn:aws:sns:us-east-1:000000000000:orders")
        )
    );
    assert_eq!(add["create"]["operations"], json!(["Subscribe"]));
}
