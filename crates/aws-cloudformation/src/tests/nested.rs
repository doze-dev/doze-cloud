//! Nested stacks and what a request sends that only matters when it is there: a child stack made from its parent's template
//! (its request built here and read through the decoded input like a caller's), and a list sent empty to clear it.

use serde_json::json;

use super::World;

#[tokio::test]
async fn a_nested_stack_is_made_with_the_settings_its_parent_wrote_as_text() {
    let w = World::new();
    w.peers
        .call_rest(
            "test",
            &w.caller,
            "s3",
            "CreateBucket",
            &json!({"Bucket": "templates"}),
        )
        .await
        .unwrap();
    let child = json!({"Parameters": {"Name": {"Type": "String"}},
        "Resources": {"Q": {"Type": "AWS::SQS::Queue", "Properties": {"QueueName": {"Ref": "Name"}}}},
        "Outputs": {"Url": {"Value": {"Ref": "Q"}}}});
    w.peers
        .call_rest_with_body(
            "test",
            &w.caller,
            ("s3", "PutObject"),
            &json!({"Bucket": "templates", "Key": "child.json"}),
            bytes::Bytes::from(child.to_string()),
        )
        .await
        .unwrap();
    // Templates write numbers as text as often as not; CloudFormation takes both.
    let parent = json!({"Resources": {"Child": {"Type": "AWS::CloudFormation::Stack", "Properties": {
        "TemplateURL": "https://templates.s3.amazonaws.com/child.json", "TimeoutInMinutes": "5",
        "Parameters": {"Name": "nested-q"}}}},
        "Outputs": {"Url": {"Value": {"Fn::GetAtt": ["Child", "Outputs.Url"]}}}});
    let status = w.create("parent", parent, &[]).await;
    assert_eq!(status, "CREATE_COMPLETE", "{:?}", w.events("parent").await);
    let url = w.outputs("parent").await["Url"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(url.ends_with("/nested-q"), "{url}");
}

#[tokio::test]
async fn an_update_that_sends_no_topics_clears_them_and_one_that_says_nothing_keeps_them() {
    let w = World::new();
    let topic = w
        .call("sns", "CreateTopic", json!({"Name": "stack-events"}))
        .await
        .unwrap()["TopicArn"]
        .as_str()
        .unwrap()
        .to_owned();
    let t = |name: &str| {
        json!({"Resources": {"Q": {"Type": "AWS::SQS::Queue", "Properties": {"QueueName": name}}}})
            .to_string()
    };
    w.cfn(
        "CreateStack",
        json!({"StackName": "n", "TemplateBody": t("n1"), "NotificationARNs": [topic]}),
    )
    .await
    .unwrap();
    w.settle("n").await;
    let arns = |d: serde_json::Value| d["Stacks"][0]["NotificationARNs"].clone();
    w.cfn(
        "UpdateStack",
        json!({"StackName": "n", "TemplateBody": t("n2")}),
    )
    .await
    .unwrap();
    w.settle("n").await;
    let kept = w
        .cfn("DescribeStacks", json!({"StackName": "n"}))
        .await
        .unwrap();
    assert_eq!(arns(kept), json!([topic]));
    w.cfn(
        "UpdateStack",
        json!({"StackName": "n", "TemplateBody": t("n3"), "NotificationARNs": []}),
    )
    .await
    .unwrap();
    w.settle("n").await;
    let cleared = w
        .cfn("DescribeStacks", json!({"StackName": "n"}))
        .await
        .unwrap();
    assert_eq!(arns(cleared), json!([]));
}
