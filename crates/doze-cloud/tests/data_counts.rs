//! `doze-cloud aws data` counts what each service keeps: one of each kind is made over the wire, then the counts are read, as a
//! person reads them, from a running server and from the folder alone.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic
)]

mod names_support;

use std::path::Path;
use std::process::{Command, Stdio};

use names_support::{BIN, direct, signed, start, zip_bootstrap};

/// One call as the service's protocol speaks it.
enum Call {
    /// AWS JSON: the `X-Amz-Target` and the body.
    Json(&'static str, String),
    /// Query: a form.
    Form(&'static str),
    /// REST: method, path and body.
    Rest(&'static str, &'static str, Vec<u8>),
}

fn json(target: &'static str, body: &str) -> Call {
    Call::Json(target, body.to_owned())
}

/// What is made, by the service that signs for it.
fn one_of_each() -> Vec<(&'static str, Call)> {
    let role = "arn:aws:iam::000000000000:role/app";
    let machine = r#"{\"StartAt\":\"A\",\"States\":{\"A\":{\"Type\":\"Pass\",\"End\":true}}}"#;
    let zip = aws_core::base64::encode(&zip_bootstrap());
    let function = format!(
        r#"{{"FunctionName":"f","Runtime":"provided.al2023","Handler":"h","Role":"{role}","Code":{{"ZipFile":"{zip}"}}}}"#
    );
    let layer = format!(r#"{{"Content":{{"ZipFile":"{zip}"}}}}"#);
    vec![
        ("s3", Call::Rest("PUT", "/photos", Vec::new())),
        ("sqs", json("AmazonSQS.CreateQueue", r#"{"QueueName":"jobs"}"#)),
        ("sns", Call::Form("Action=CreateTopic&Version=2010-03-31&Name=news")),
        (
            "dynamodb",
            json(
                "DynamoDB_20120810.CreateTable",
                r#"{"TableName":"things","BillingMode":"PAY_PER_REQUEST","KeySchema":[{"AttributeName":"k","KeyType":"HASH"}],"AttributeDefinitions":[{"AttributeName":"k","AttributeType":"S"}]}"#,
            ),
        ),
        ("ssm", json("AmazonSSM.PutParameter", r#"{"Name":"/a","Value":"x","Type":"String"}"#)),
        ("secretsmanager", json("secretsmanager.CreateSecret", r#"{"Name":"s","SecretString":"x","ClientRequestToken":"00000000-0000-0000-0000-000000000001"}"#)),
        ("kms", json("TrentService.CreateKey", "{}")),
        (
            "iam",
            Call::Form("Action=CreateRole&Version=2010-05-08&RoleName=app&AssumeRolePolicyDocument=%7B%22Version%22%3A%222012-10-17%22%2C%22Statement%22%3A%5B%7B%22Effect%22%3A%22Allow%22%2C%22Principal%22%3A%7B%22Service%22%3A%22lambda.amazonaws.com%22%7D%2C%22Action%22%3A%22sts%3AAssumeRole%22%7D%5D%7D"),
        ),
        ("events", json("AWSEvents.PutRule", r#"{"Name":"r","EventPattern":"{\"source\":[\"a\"]}"}"#)),
        ("scheduler", Call::Rest("POST", "/schedules/nightly", format!(r#"{{"ScheduleExpression":"rate(1 day)","FlexibleTimeWindow":{{"Mode":"OFF"}},"Target":{{"Arn":"arn:aws:sqs:us-east-1:000000000000:jobs","RoleArn":"{role}"}}}}"#).into_bytes())),
        ("kinesis", json("Kinesis_20131202.CreateStream", r#"{"StreamName":"s","ShardCount":1}"#)),
        ("logs", json("Logs_20140328.CreateLogGroup", r#"{"logGroupName":"/app"}"#)),
        ("monitoring", json("GraniteServiceVersion20100801.PutMetricData", r#"{"Namespace":"App","MetricData":[{"MetricName":"m","Value":1}]}"#)),
        ("states", Call::Json("AWSStepFunctions.CreateStateMachine", format!(r#"{{"name":"m","definition":"{machine}","roleArn":"{role}"}}"#))),
        ("ecr", json("AmazonEC2ContainerRegistry_V20150921.CreateRepository", r#"{"repositoryName":"app"}"#)),
        ("ecs", json("AmazonEC2ContainerServiceV20141113.CreateCluster", r#"{"clusterName":"c"}"#)),
        ("apigateway", Call::Rest("POST", "/restapis", br#"{"name":"rest"}"#.to_vec())),
        ("apigateway", Call::Rest("POST", "/v2/apis", br#"{"name":"http","protocolType":"HTTP"}"#.to_vec())),
        ("lambda", Call::Rest("POST", "/2015-03-31/functions", function.into_bytes())),
        ("lambda", Call::Rest("POST", "/2018-10-31/layers/l/versions", layer.into_bytes())),
        (
            "cloudformation",
            Call::Form("Action=CreateStack&Version=2010-05-15&StackName=st&TemplateBody=%7B%22Resources%22%3A%7B%22W%22%3A%7B%22Type%22%3A%22AWS%3A%3ACloudFormation%3A%3AWaitConditionHandle%22%7D%7D%7D"),
        ),
        ("ses", Call::Rest("POST", "/v2/email/identities", br#"{"EmailIdentity":"me@example.com"}"#.to_vec())),
        ("ses", Call::Rest("POST", "/v2/email/outbound-emails", br#"{"FromEmailAddress":"me@example.com","Destination":{"ToAddresses":["you@example.com"]},"Content":{"Simple":{"Subject":{"Data":"s"},"Body":{"Text":{"Data":"b"}}}}}"#.to_vec())),
    ]
}

async fn make(endpoint: &str, service: &str, call: Call) {
    let mut headers = signed(service);
    let (method, path, kind, body) = match call {
        Call::Json(target, body) => {
            headers.push(("X-Amz-Target".into(), target.into()));
            ("POST", "/", "application/x-amz-json-1.1", body.into_bytes())
        }
        Call::Form(form) => (
            "POST",
            "/",
            "application/x-www-form-urlencoded",
            form.as_bytes().to_vec(),
        ),
        Call::Rest(method, path, body) => (method, path, "application/json", body),
    };
    headers.push(("Content-Type".into(), kind.into()));
    let got = direct(endpoint, method, path, &headers, &body).await;
    assert!(
        (200..300).contains(&got.status),
        "{service} {path}: {} {}",
        got.status,
        got.body
    );
}

/// `doze-cloud aws data` in `dir`: each service's line, spaces run together.
fn lines(dir: &Path) -> Vec<String> {
    let out = Command::new(BIN)
        .args(["aws", "data"])
        .current_dir(dir)
        .env("NO_COLOR", "1")
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .map(|l| l.split_whitespace().collect::<Vec<_>>().join(" "))
        .collect()
}

fn check(dir: &Path, when: &str) {
    let said = lines(dir);
    let mut wrong = Vec::new();
    for (title, holds) in [
        ("S3", "1 bucket"),
        ("SQS", "1 queue"),
        ("SNS", "1 topic"),
        ("SES", "1 region's sent mail"),
        ("DynamoDB", "1 table"),
        ("Lambda", "1 function, 1 layer"),
        ("ECR", "1 repository"),
        ("ECS", "1 cluster"),
        ("API Gateway", "2 APIs"),
        ("Step Functions", "1 state machine"),
        ("EventBridge", "1 rule"),
        ("EventBridge Scheduler", "1 schedule"),
        ("Kinesis", "1 stream"),
        ("CloudWatch Logs", "1 log group"),
        ("CloudWatch", "1 namespace"),
        ("Secrets Manager", "1 secret"),
        ("SSM Parameter Store", "1 parameter"),
        // The secret and the bucket have AWS's own key made for them.
        ("KMS", "1 key, 1 AWS managed key"),
        ("IAM", "1 role"),
        ("CloudFormation", "1 stack"),
    ] {
        // `<title> <size> <unit> <what it holds>[ largest: ...]`: a title that begins another's (CloudWatch) has no number next.
        let line = said.iter().find(|l| {
            l.strip_prefix(title)
                .is_some_and(|rest| rest.trim_start().starts_with(|c: char| c.is_ascii_digit()))
        });
        let held = line.map(|l| {
            let rest = l.get(title.len()..).unwrap_or_default();
            let words: Vec<&str> = rest.split_whitespace().skip(2).collect();
            let words = words.join(" ");
            words
                .split(" largest:")
                .next()
                .unwrap_or_default()
                .to_owned()
        });
        if held.as_deref() != Some(holds) {
            wrong.push(format!("{title}: {holds} expected, said {held:?}"));
        }
    }
    assert!(
        wrong.is_empty(),
        "{when}:\n{}\n\n{}",
        wrong.join("\n"),
        said.join("\n")
    );
}

#[tokio::test]
async fn one_of_each_kind_is_counted_as_one() {
    let dir = tempfile::tempdir().unwrap();
    let (server, endpoint) = start(dir.path(), "localhost");
    for (service, call) in one_of_each() {
        make(&endpoint, service, call).await;
    }
    check(dir.path(), "over the running server");
    drop(server);
    check(dir.path(), "from the folder");
}
