//! Stacks: what they make, what a failure takes back, what an update replaces, and what a delete leaves.

use serde_json::json;

use super::World;

fn queue(name: &str) -> serde_json::Value {
    json!({"Type": "AWS::SQS::Queue", "Properties": {"QueueName": name}})
}

#[tokio::test]
async fn a_stack_makes_its_resources_and_its_delete_takes_them_back() {
    let w = World::new();
    let t = json!({"Resources": {
        "Q": queue("cfn-q"),
        "T": {"Type": "AWS::SNS::Topic", "Properties": {"TopicName": "cfn-t"}},
        "P": {"Type": "AWS::SSM::Parameter", "Properties": {"Name": "/cfn/q", "Type": "String",
            "Value": {"Fn::GetAtt": ["Q", "Arn"]}}},
        "B": {"Type": "AWS::S3::Bucket", "Properties": {"BucketName": "cfn-bucket",
            "VersioningConfiguration": {"Status": "Enabled"}}},
        "D": {"Type": "AWS::DynamoDB::Table", "Properties": {"TableName": "cfn-table", "BillingMode": "PAY_PER_REQUEST",
            "AttributeDefinitions": [{"AttributeName": "id", "AttributeType": "S"}],
            "KeySchema": [{"AttributeName": "id", "KeyType": "HASH"}]}}},
        "Outputs": {"Url": {"Value": {"Ref": "Q"}, "Export": {"Name": "the-url"}}}});
    assert_eq!(w.create("s1", t, &[]).await, "CREATE_COMPLETE");
    let got = w
        .call("ssm", "GetParameter", json!({"Name": "/cfn/q"}))
        .await
        .unwrap();
    assert_eq!(
        got["Parameter"]["Value"],
        "arn:aws:sqs:us-east-1:111122223333:cfn-q"
    );
    let v = w.rest_versioning().await;
    assert_eq!(v, "Enabled");
    assert!(
        w.call(
            "dynamodb",
            "DescribeTable",
            json!({"TableName": "cfn-table"})
        )
        .await
        .is_ok()
    );
    let exports = w.cfn("ListExports", json!({})).await.unwrap();
    assert_eq!(exports["Exports"][0]["Name"], "the-url");
    assert_eq!(
        w.outputs("s1").await["Url"],
        "http://localhost:4566/111122223333/cfn-q"
    );
    assert_eq!(w.delete("s1").await, "DELETE_COMPLETE");
    assert!(
        w.call("sqs", "GetQueueUrl", json!({"QueueName": "cfn-q"}))
            .await
            .is_err()
    );
    assert!(
        w.call("ssm", "GetParameter", json!({"Name": "/cfn/q"}))
            .await
            .is_err()
    );
    assert!(
        w.call(
            "dynamodb",
            "DescribeTable",
            json!({"TableName": "cfn-table"})
        )
        .await
        .is_err()
    );
    let gone = w
        .cfn("DescribeStacks", json!({"StackName": "s1"}))
        .await
        .unwrap_err();
    assert_eq!(gone.message, "Stack with id s1 does not exist");
}

impl World {
    async fn rest_versioning(&self) -> String {
        let r = self
            .peers
            .call_rest(
                "test",
                &self.caller,
                "s3",
                "GetBucketVersioning",
                &json!({"Bucket": "cfn-bucket"}),
            )
            .await
            .unwrap();
        r.json["Status"].as_str().unwrap_or_default().to_owned()
    }
}

#[tokio::test]
async fn a_failed_create_takes_back_what_it_made() {
    let w = World::new();
    let t = json!({"Resources": {"Good": queue("cfn-good"),
        "Bad": {"Type": "AWS::SQS::Queue", "DependsOn": "Good", "Properties": {"VisibilityTimeout": 99999}}}});
    assert_eq!(w.create("s2", t, &[]).await, "ROLLBACK_COMPLETE");
    assert!(
        w.call("sqs", "GetQueueUrl", json!({"QueueName": "cfn-good"}))
            .await
            .is_err()
    );
    let why = w.reason("s2", "Bad", "CREATE_FAILED").await;
    assert!(
        why.starts_with("Resource handler returned message: "),
        "{why}"
    );
    let stack_reason = w.reason("s2", "s2", "ROLLBACK_IN_PROGRESS").await;
    assert_eq!(
        stack_reason,
        "The following resource(s) failed to create: [Bad]. Rollback requested by user."
    );
}

#[tokio::test]
async fn an_update_replaces_or_updates_in_place_and_a_failed_one_goes_back() {
    let w = World::new();
    let v1 = json!({"Resources": {"Q": {"Type": "AWS::SQS::Queue", "Properties": {"VisibilityTimeout": 30}},
        "P": {"Type": "AWS::SSM::Parameter", "Properties": {"Name": "/cfn/u", "Type": "String", "Value": {"Ref": "Q"}}}}});
    assert_eq!(w.create("s3", v1, &[]).await, "CREATE_COMPLETE");
    let first = w
        .call("ssm", "GetParameter", json!({"Name": "/cfn/u"}))
        .await
        .unwrap()["Parameter"]["Value"]
        .clone();
    // FifoQueue is create-only: the queue is replaced, and what refers to it follows.
    let v2 = json!({"Resources": {"Q": {"Type": "AWS::SQS::Queue", "Properties": {"VisibilityTimeout": 30, "FifoQueue": true}},
        "P": {"Type": "AWS::SSM::Parameter", "Properties": {"Name": "/cfn/u", "Type": "String", "Value": {"Ref": "Q"}}}}});
    w.cfn(
        "UpdateStack",
        json!({"StackName": "s3", "TemplateBody": v2.to_string()}),
    )
    .await
    .unwrap();
    assert_eq!(w.settle("s3").await, "UPDATE_COMPLETE");
    let second = w
        .call("ssm", "GetParameter", json!({"Name": "/cfn/u"}))
        .await
        .unwrap()["Parameter"]["Value"]
        .clone();
    assert_ne!(first, second);
    assert!(second.as_str().unwrap().ends_with(".fifo"));
    let old_name = first
        .as_str()
        .unwrap()
        .rsplit('/')
        .next()
        .unwrap()
        .to_owned();
    assert!(
        w.call("sqs", "GetQueueUrl", json!({"QueueName": old_name}))
            .await
            .is_err()
    );
    // A failed update goes back to the template before it.
    let v3 = json!({"Resources": {"Q": {"Type": "AWS::SQS::Queue", "Properties": {"VisibilityTimeout": 31, "FifoQueue": true}},
        "P": {"Type": "AWS::SSM::Parameter", "Properties": {"Name": "/cfn/u", "Type": "String", "Value": {"Ref": "Q"}}},
        "Bad": {"Type": "AWS::SSM::Parameter", "DependsOn": "Q", "Properties": {"Name": "/has space", "Type": "String", "Value": "x"}}}});
    w.cfn(
        "UpdateStack",
        json!({"StackName": "s3", "TemplateBody": v3.to_string()}),
    )
    .await
    .unwrap();
    assert_eq!(w.settle("s3").await, "UPDATE_ROLLBACK_COMPLETE");
    let attrs = w
        .call(
            "sqs",
            "GetQueueAttributes",
            json!({"QueueUrl": second, "AttributeNames": ["VisibilityTimeout"]}),
        )
        .await
        .unwrap();
    assert_eq!(attrs["Attributes"]["VisibilityTimeout"], "30");
    let statuses: Vec<String> = w
        .events("s3")
        .await
        .into_iter()
        .filter(|(l, _, _)| l == "s3")
        .map(|(_, s, _)| s)
        .collect();
    assert_eq!(
        statuses.last().map(String::as_str),
        Some("UPDATE_ROLLBACK_COMPLETE")
    );
}

#[tokio::test]
async fn a_custom_named_resource_cannot_be_replaced() {
    let w = World::new();
    assert_eq!(
        w.create("s4", json!({"Resources": {"Q": queue("cfn-named")}}), &[])
            .await,
        "CREATE_COMPLETE"
    );
    let v2 = json!({"Resources": {"Q": {"Type": "AWS::SQS::Queue", "Properties": {"QueueName": "cfn-named", "FifoQueue": true}}}});
    w.cfn(
        "UpdateStack",
        json!({"StackName": "s4", "TemplateBody": v2.to_string()}),
    )
    .await
    .unwrap();
    assert_eq!(w.settle("s4").await, "UPDATE_ROLLBACK_COMPLETE");
    let why = w.reason("s4", "Q", "UPDATE_FAILED").await;
    assert!(
        why.contains("custom-named resource requires replacing"),
        "{why}"
    );
}

#[tokio::test]
async fn roles_and_policies_land_in_iam() {
    let w = World::new();
    let trust = json!({"Version": "2012-10-17", "Statement": [{"Effect": "Allow", "Principal": {"Service": "lambda.amazonaws.com"}, "Action": "sts:AssumeRole"}]});
    let t = json!({"Resources": {
        "R": {"Type": "AWS::IAM::Role", "Properties": {"RoleName": "cfn-role", "AssumeRolePolicyDocument": trust,
            "Policies": [{"PolicyName": "inline", "PolicyDocument": {"Version": "2012-10-17", "Statement": [{"Effect": "Allow", "Action": "sqs:*", "Resource": "*"}]}}]}},
        "M": {"Type": "AWS::IAM::ManagedPolicy", "Properties": {"Roles": [{"Ref": "R"}],
            "PolicyDocument": {"Version": "2012-10-17", "Statement": [{"Effect": "Allow", "Action": "s3:*", "Resource": "*"}]}}},
        "U": {"Type": "AWS::IAM::User", "Properties": {"UserName": "cfn-user"}},
        "K": {"Type": "AWS::IAM::AccessKey", "Properties": {"UserName": {"Ref": "U"}}}},
        "Outputs": {"Secret": {"Value": {"Fn::GetAtt": ["K", "SecretAccessKey"]}}, "Arn": {"Value": {"Fn::GetAtt": ["R", "Arn"]}}}});
    assert_eq!(w.create("s5", t, &[]).await, "CREATE_COMPLETE");
    let role = w
        .call("iam", "GetRole", json!({"RoleName": "cfn-role"}))
        .await
        .unwrap();
    assert_eq!(
        role["Role"]["Arn"],
        "arn:aws:iam::111122223333:role/cfn-role"
    );
    let attached = w
        .call(
            "iam",
            "ListAttachedRolePolicies",
            json!({"RoleName": "cfn-role"}),
        )
        .await
        .unwrap();
    assert_eq!(attached["AttachedPolicies"].as_array().unwrap().len(), 1);
    assert!(!w.outputs("s5").await["Secret"].as_str().unwrap().is_empty());
    assert_eq!(w.delete("s5").await, "DELETE_COMPLETE");
    assert!(
        w.call("iam", "GetRole", json!({"RoleName": "cfn-role"}))
            .await
            .is_err()
    );
}

#[tokio::test]
async fn types_of_services_doze_cloud_does_not_run_are_skipped_and_the_deploy_goes_on() {
    let w = World::new();
    let t = json!({"Resources": {"V": {"Type": "AWS::EC2::VPC", "Properties": {"CidrBlock": "10.0.0.0/16"}},
        "S": {"Type": "AWS::EC2::Subnet", "Properties": {"VpcId": {"Ref": "V"}, "CidrBlock": "10.0.1.0/24"}},
        "I": {"Type": "AWS::EC2::Instance", "Properties": {"ImageId": "ami-1", "SubnetId": {"Ref": "S"}}},
        "Db": {"Type": "AWS::RDS::DBInstance", "Properties": {"DBInstanceClass": "db.t3.micro"}},
        "Pool": {"Type": "AWS::Cognito::UserPool"},
        "Win": {"Type": "AWS::SSM::MaintenanceWindow", "Properties": {"Name": "w", "Schedule": "rate(1 day)", "Duration": 2, "Cutoff": 1, "AllowUnassociatedTargets": true}},
        "P": {"Type": "AWS::SSM::Parameter", "Properties": {"Type": "String", "Value": {"Ref": "S"}}}},
        "Outputs": {"Host": {"Value": {"Fn::GetAtt": ["Db", "Endpoint.Address"]}},
            "PoolArn": {"Value": {"Fn::GetAtt": ["Pool", "Arn"]}}}});
    assert_eq!(w.create("s6", t, &[]).await, "CREATE_COMPLETE");
    for (logical, cause) in [
        ("V", "doze-cloud does not run EC2"),
        ("I", "doze-cloud does not run EC2"),
        ("Db", "doze-cloud does not run RDS"),
        ("Pool", "doze-cloud does not run Cognito"),
        ("Win", "doze-cloud runs SSM but not SSM maintenance windows"),
    ] {
        let why = w.reason("s6", logical, "CREATE_COMPLETE").await;
        assert!(
            why.starts_with(&format!("Not created: {cause}")),
            "{logical}: {why}"
        );
    }
    let out = w.outputs("s6").await;
    assert!(
        out["Host"].as_str().unwrap().ends_with(".invalid"),
        "{out:?}"
    );
    assert!(
        out["PoolArn"]
            .as_str()
            .unwrap()
            .starts_with("arn:aws:cognito:"),
        "{out:?}"
    );
    // A family nobody has heard of is a service doze-cloud does not run, too; a type with no family is not a type.
    let t = json!({"Resources": {"X": {"Type": "AWS::Nope::Thing"}}});
    assert_eq!(w.create("s7", t, &[]).await, "CREATE_COMPLETE");
    let unknown = w
        .cfn("CreateStack", json!({"StackName": "s8", "TemplateBody": json!({"Resources": {"X": {"Type": "AWS::Nope"}}}).to_string()}))
        .await
        .unwrap_err();
    assert_eq!(
        unknown.message,
        "Template format error: Unrecognized resource types: [AWS::Nope]"
    );
}

#[tokio::test]
async fn a_near_miss_of_a_type_doze_cloud_makes_is_refused_as_aws_refuses_it_with_the_type_it_is_probably()
 {
    let w = World::new();
    for (ty, meant) in [
        ("AWS::Lambda::Funtion", "AWS::Lambda::Function"),
        ("AWS::Lamda::Function", "AWS::Lambda::Function"),
        ("AWS::SQS::queue", "AWS::SQS::Queue"),
    ] {
        let refused = w
            .cfn("CreateStack", json!({"StackName": "n1", "TemplateBody": json!({"Resources": {"F": {"Type": ty}}}).to_string()}))
            .await
            .unwrap_err();
        assert_eq!(
            refused.message,
            format!(
                "Template format error: Unrecognized resource types: [{ty}] ({ty} is probably {meant})"
            )
        );
    }
}

#[tokio::test]
async fn strict_mode_refuses_what_would_be_skipped_and_a_type_named_alone_is_skipped() {
    let w = World::with(crate::Config {
        unsupported: crate::Unsupported::Fail,
        overrides: vec![("AWS::EC2::VPC".into(), crate::Unsupported::Skip)],
        ..crate::Config::default()
    });
    let refused = w
        .cfn("CreateStack", json!({"StackName": "s9", "TemplateBody": json!({"Resources": {"Db": {"Type": "AWS::RDS::DBInstance"}}}).to_string()}))
        .await
        .unwrap_err();
    assert!(
        refused.message.starts_with("Template error: doze-cloud refuses Db (AWS::RDS::DBInstance): doze-cloud does not run RDS. Strict mode"),
        "{}",
        refused.message
    );
    let t = json!({"Resources": {"V": {"Type": "AWS::EC2::VPC", "Properties": {"CidrBlock": "10.0.0.0/16"}}}});
    assert_eq!(w.create("s10", t, &[]).await, "CREATE_COMPLETE");
}

#[tokio::test]
async fn dynamic_references_resolve_and_an_unresolvable_one_fails() {
    let w = World::new();
    w.call(
        "ssm",
        "PutParameter",
        json!({"Name": "/src", "Value": "from-ssm", "Type": "String"}),
    )
    .await
    .unwrap();
    w.call(
        "secretsmanager",
        "CreateSecret",
        json!({"Name": "sec", "SecretString": "{\"pw\":\"hunter2\"}"}),
    )
    .await
    .unwrap();
    let t = json!({"Resources": {
        "A": {"Type": "AWS::SSM::Parameter", "Properties": {"Name": "/a", "Type": "String", "Value": "{{resolve:ssm:/src}}"}},
        "B": {"Type": "AWS::SSM::Parameter", "Properties": {"Name": "/b", "Type": "String", "Value": "x-{{resolve:secretsmanager:sec:SecretString:pw}}"}}}});
    assert_eq!(w.create("d1", t, &[]).await, "CREATE_COMPLETE");
    assert_eq!(
        w.call("ssm", "GetParameter", json!({"Name": "/b"}))
            .await
            .unwrap()["Parameter"]["Value"],
        "x-hunter2"
    );
    let bad = json!({"Resources": {"C": {"Type": "AWS::SSM::Parameter", "Properties": {"Name": "/c", "Type": "String", "Value": "{{resolve:ssm:/nope}}"}}}});
    assert_eq!(w.create("d2", bad, &[]).await, "ROLLBACK_COMPLETE");
    assert!(
        w.call("ssm", "GetParameter", json!({"Name": "/c"}))
            .await
            .is_err()
    );
}

#[tokio::test]
async fn an_export_in_use_keeps_its_stack() {
    let w = World::new();
    let a = json!({"Resources": {"Q": queue("cfn-ex")}, "Outputs": {"U": {"Value": {"Ref": "Q"}, "Export": {"Name": "shared"}}}});
    assert_eq!(w.create("ea", a, &[]).await, "CREATE_COMPLETE");
    let b = json!({"Resources": {"P": {"Type": "AWS::SSM::Parameter", "Properties": {"Type": "String", "Value": {"Fn::ImportValue": "shared"}}}}});
    assert_eq!(w.create("eb", b, &[]).await, "CREATE_COMPLETE");
    let imports = w
        .cfn("ListImports", json!({"ExportName": "shared"}))
        .await
        .unwrap();
    assert_eq!(imports["Imports"], json!(["eb"]));
    // The delete is canceled and the stack is as it was (recorded 2026-11-15).
    assert_eq!(w.delete("ea").await, "CREATE_COMPLETE");
    assert_eq!(w.delete("eb").await, "DELETE_COMPLETE");
    assert_eq!(w.delete("ea").await, "DELETE_COMPLETE");
}

#[tokio::test]
async fn a_document_and_a_public_image_parameter_deploy() {
    let w = World::new();
    let t = json!({"Parameters": {"Image": {"Type": "AWS::SSM::Parameter::Value<AWS::EC2::Image::Id>",
            "Default": "/aws/service/ami-amazon-linux-latest/al2023-ami-kernel-default-x86_64"}},
        "Resources": {"Doc": {"Type": "AWS::SSM::Document", "Properties": {"Name": "cfn-doc", "DocumentType": "Command",
            "Content": {"schemaVersion": "2.2", "mainSteps": [{"action": "aws:runShellScript", "name": "run",
                "inputs": {"runCommand": ["echo hi"]}}]}}}},
        "Outputs": {"Image": {"Value": {"Ref": "Image"}}, "Doc": {"Value": {"Ref": "Doc"}}}});
    assert_eq!(w.create("docs", t, &[]).await, "CREATE_COMPLETE");
    let outputs = w.outputs("docs").await;
    assert!(outputs["Image"].as_str().unwrap().starts_with("ami-0"));
    assert_eq!(outputs["Doc"], "cfn-doc");
    let got = w
        .call("ssm", "GetDocument", json!({"Name": "cfn-doc"}))
        .await
        .unwrap();
    assert!(got["Content"].as_str().unwrap().contains("echo hi"));
    assert_eq!(w.delete("docs").await, "DELETE_COMPLETE");
    assert!(
        w.call("ssm", "GetDocument", json!({"Name": "cfn-doc"}))
            .await
            .is_err()
    );
}

async fn topic_names(w: &World) -> Vec<String> {
    let got = w.call("sns", "ListTopics", json!({})).await.unwrap();
    got["Topics"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|t| {
            let arn = t["TopicArn"].as_str().unwrap();
            arn.rsplit(':').next().unwrap().to_owned()
        })
        .collect()
}

#[tokio::test]
async fn a_create_that_fails_after_making_its_resource_is_rolled_back_through_its_service() {
    let w = World::new();
    // The topic is made, then its subscription is refused: the create fails holding a topic.
    let half = json!({"Resources": {"T": {"Type": "AWS::SNS::Topic", "Properties": {"TopicName": "half-made",
        "Subscription": [{"Protocol": "carrier-pigeon", "Endpoint": "loft"}]}}}});
    assert_eq!(w.create("half", half, &[]).await, "ROLLBACK_COMPLETE");
    assert!(
        !topic_names(&w).await.contains(&"half-made".to_owned()),
        "the rollback deleted the topic the failed create had made"
    );
    // So the name is free for the corrected template.
    let fixed = json!({"Resources": {"T": {"Type": "AWS::SNS::Topic", "Properties": {"TopicName": "half-made"}}}});
    assert_eq!(w.create("fixed", fixed, &[]).await, "CREATE_COMPLETE");
}

async fn queue_names(w: &World) -> Vec<String> {
    let got = w.call("sqs", "ListQueues", json!({})).await.unwrap();
    let mut names: Vec<String> = got["QueueUrls"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|u| u.as_str().unwrap().rsplit('/').next().unwrap().to_owned())
        .collect();
    names.sort();
    names
}

async fn update_to(w: &World, name: &str, template: &serde_json::Value) -> String {
    w.cfn(
        "UpdateStack",
        json!({"StackName": name, "TemplateBody": template.to_string()}),
    )
    .await
    .unwrap();
    w.settle(name).await
}

#[tokio::test]
async fn a_replaced_resource_stays_the_stacks_and_goes_with_it() {
    let w = World::new();
    let queue = |name: &str, visibility: u32| {
        json!({"Resources": {"Q": {"Type": "AWS::SQS::Queue",
            "Properties": {"QueueName": name, "VisibilityTimeout": visibility}}}})
    };
    assert_eq!(
        w.create("rep", queue("first", 30), &[]).await,
        "CREATE_COMPLETE"
    );
    // A new name replaces the queue; the old one is deleted in the clean-up.
    assert_eq!(
        update_to(&w, "rep", &queue("second", 30)).await,
        "UPDATE_COMPLETE"
    );
    assert_eq!(queue_names(&w).await, ["second"]);
    let shown = w
        .cfn("DescribeStackResources", json!({"StackName": "rep"}))
        .await
        .unwrap();
    let q = &shown["StackResources"][0];
    assert_eq!(
        q["ResourceStatus"], "UPDATE_COMPLETE",
        "the new queue is the stack's, not deleted"
    );
    assert!(
        q["PhysicalResourceId"]
            .as_str()
            .unwrap()
            .ends_with("/second")
    );
    // An update in place changes that queue; it does not make another.
    assert_eq!(
        update_to(&w, "rep", &queue("second", 45)).await,
        "UPDATE_COMPLETE"
    );
    assert_eq!(queue_names(&w).await, ["second"]);
    // And the stack's delete takes it.
    assert_eq!(w.delete("rep").await, "DELETE_COMPLETE");
    assert_eq!(queue_names(&w).await, Vec::<String>::new());
}

#[tokio::test]
async fn an_update_refused_for_its_during_update_policy_leaves_the_stack_as_it_was() {
    let w = World::new();
    let queue = |visibility: u32| json!({"Resources": {"Q": {"Type": "AWS::SQS::Queue", "Properties": {"VisibilityTimeout": visibility}}}});
    assert_eq!(w.create("pol", queue(30), &[]).await, "CREATE_COMPLETE");
    w.cfn(
        "UpdateStack",
        json!({"StackName": "pol", "TemplateBody": queue(45).to_string(),
            "StackPolicyDuringUpdateURL": "https://no-such-bucket.s3.amazonaws.com/policy.json"}),
    )
    .await
    .unwrap_err();
    let shown = w
        .cfn("DescribeStacks", json!({"StackName": "pol"}))
        .await
        .unwrap();
    assert_eq!(
        shown["Stacks"][0]["StackStatus"], "CREATE_COMPLETE",
        "refused before anything was written: not left in progress"
    );
    // And it can still be updated and deleted.
    assert_eq!(update_to(&w, "pol", &queue(45)).await, "UPDATE_COMPLETE");
    assert_eq!(w.delete("pol").await, "DELETE_COMPLETE");
}

#[tokio::test]
async fn a_rule_that_was_there_is_not_written_over_or_deleted_by_a_stack_that_names_it() {
    let w = World::new();
    w.call(
        "events",
        "PutRule",
        json!({"Name": "nightly", "ScheduleExpression": "rate(1 day)", "Description": "by hand"}),
    )
    .await
    .unwrap();
    // The stack's rule has the same name and a target the service refuses.
    let t = json!({"Resources": {"R": {"Type": "AWS::Events::Rule", "Properties": {"Name": "nightly",
        "ScheduleExpression": "rate(1 hour)", "Targets": [{"Id": "", "Arn": "not-an-arn"}]}}}});
    assert_eq!(w.create("taker", t, &[]).await, "ROLLBACK_COMPLETE");
    let rule = w
        .call("events", "DescribeRule", json!({"Name": "nightly"}))
        .await
        .expect("the rule made by hand is still there");
    assert_eq!(rule["Description"], "by hand");
    assert_eq!(rule["ScheduleExpression"], "rate(1 day)");
}

#[tokio::test]
async fn an_update_changes_a_buckets_canned_acl() {
    let w = World::new();
    let with = |acl: Option<&str>| {
        let mut p = json!({"BucketName": "acl-bucket",
            "OwnershipControls": {"Rules": [{"ObjectOwnership": "BucketOwnerPreferred"}]},
            "PublicAccessBlockConfiguration": {"BlockPublicAcls": false, "IgnorePublicAcls": false}});
        if let Some(acl) = acl {
            p["AccessControl"] = json!(acl);
        }
        json!({"Resources": {"B": {"Type": "AWS::S3::Bucket", "Properties": p}}}).to_string()
    };
    let grants = async || {
        let r = w
            .peers
            .call_rest(
                "test",
                &w.caller,
                "s3",
                "GetBucketAcl",
                &json!({"Bucket": "acl-bucket"}),
            )
            .await
            .unwrap();
        r.json.to_string().matches("AllUsers").count()
    };
    let first: serde_json::Value = serde_json::from_str(&with(None)).unwrap();
    assert_eq!(w.create("acl", first, &[]).await, "CREATE_COMPLETE");
    assert_eq!(grants().await, 0);
    for (acl, public) in [(Some("PublicRead"), 1), (None, 0)] {
        w.cfn(
            "UpdateStack",
            json!({"StackName": "acl", "TemplateBody": with(acl)}),
        )
        .await
        .unwrap();
        assert_eq!(w.settle("acl").await, "UPDATE_COMPLETE");
        assert_eq!(grants().await, public, "{acl:?}");
    }
}
