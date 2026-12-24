//! `ImportExistingResources`: a retained, statically named resource that already exists is adopted by the change set, not made.

use serde_json::{Value, json};

use super::World;

fn template(policy: &str) -> String {
    json!({"Resources": {
        "Q": {"Type": "AWS::SQS::Queue", "DeletionPolicy": policy, "Properties": {"QueueName": "adopt-q"}},
        "P": {"Type": "AWS::SSM::Parameter", "Properties": {"Name": "/adopt", "Type": "String", "Value": {"Fn::GetAtt": ["Q", "Arn"]}}}}})
    .to_string()
}

async fn change_set(w: &World, stack: &str, body: String) -> Result<Value, aws_wire::ApiError> {
    let made = w
        .cfn(
            "CreateChangeSet",
            json!({"StackName": stack, "ChangeSetName": "cs", "ChangeSetType": "CREATE",
            "TemplateBody": body, "ImportExistingResources": true}),
        )
        .await?;
    w.cfn("DescribeChangeSet", json!({"ChangeSetName": made["Id"]}))
        .await
}

fn action(d: &Value, logical: &str) -> (String, Value) {
    let c = d["Changes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["ResourceChange"]["LogicalResourceId"] == logical)
        .unwrap();
    let rc = &c["ResourceChange"];
    (
        rc["Action"].as_str().unwrap().to_owned(),
        rc["PhysicalResourceId"].clone(),
    )
}

#[tokio::test]
async fn an_existing_retained_queue_is_adopted_and_kept_when_the_stack_goes() {
    let w = World::new();
    let made = w
        .call("sqs", "CreateQueue", json!({"QueueName": "adopt-q"}))
        .await
        .unwrap();
    let url = made["QueueUrl"].as_str().unwrap().to_owned();
    w.call(
        "sqs",
        "SendMessage",
        json!({"QueueUrl": url, "MessageBody": "kept"}),
    )
    .await
    .unwrap();
    let d = change_set(&w, "adopter", template("Retain")).await.unwrap();
    assert_eq!(action(&d, "Q"), ("Import".to_owned(), json!(url)));
    assert_eq!(action(&d, "P").0, "Add");
    w.cfn(
        "ExecuteChangeSet",
        json!({"ChangeSetName": d["ChangeSetId"]}),
    )
    .await
    .unwrap();
    assert_eq!(w.settle("adopter").await, "CREATE_COMPLETE");
    let events = w.events("adopter").await;
    assert!(
        events
            .iter()
            .any(|(l, s, _)| l == "Q" && s == "IMPORT_COMPLETE"),
        "{events:?}"
    );
    let p = w
        .call("ssm", "GetParameter", json!({"Name": "/adopt"}))
        .await
        .unwrap();
    assert_eq!(
        p["Parameter"]["Value"],
        "arn:aws:sqs:us-east-1:111122223333:adopt-q"
    );
    assert_eq!(w.delete("adopter").await, "DELETE_COMPLETE");
    // The queue was never the stack's to make: it stays, with what it held.
    let attrs = w
        .call(
            "sqs",
            "GetQueueAttributes",
            json!({"QueueUrl": url, "AttributeNames": ["ApproximateNumberOfMessages"]}),
        )
        .await
        .unwrap();
    assert_eq!(attrs["Attributes"]["ApproximateNumberOfMessages"], "1");
}

#[tokio::test]
async fn only_a_retained_resource_is_adopted_and_an_absent_one_is_made() {
    let w = World::new();
    let d = change_set(&w, "fresh", template("Retain")).await.unwrap();
    assert_eq!(action(&d, "Q").0, "Add");
    w.call("sqs", "CreateQueue", json!({"QueueName": "adopt-q"}))
        .await
        .unwrap();
    let d = change_set(&w, "deleting", template("Delete"))
        .await
        .unwrap();
    assert_eq!(action(&d, "Q").0, "Add");
}

#[tokio::test]
async fn a_named_type_that_cannot_be_adopted_is_refused_by_name() {
    let w = World::new();
    let body = json!({"Resources": {"B": {"Type": "AWS::Kinesis::Stream", "DeletionPolicy": "Retain", "Properties": {"Name": "stream"}}}});
    let e = change_set(&w, "stream", body.to_string())
        .await
        .unwrap_err();
    assert_eq!((e.status, e.code.as_ref()), (501, "NotImplemented"));
    assert!(e.message.contains("AWS::Kinesis::Stream"), "{}", e.message);
}
