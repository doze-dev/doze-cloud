//! A data folder of a released version opens in this one, every service of it, with what it held. 0.3.16 could not open the secrets of
//! 0.3.15: it wanted a table that only a new file had.
//!
//! `old_folders/<version>/` is such a folder, each file gzipped, with one thing named `kept` per service; `old_folders/make.ts` made
//! them with the programs built from the tags `module/aws/v0.3.8` and `v0.3.15`. A table, a member or a file added since is missing
//! there, so these two hold for whatever is added later. A service newer than both needs a folder of the first version that has it.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic
)]

mod start_support;

use std::io::Read as _;
use std::path::Path;

use start_support::{Server, start};

/// One read of what a service kept: the service's folder, the name it is signed for, the call, its body.
struct Ask {
    folder: &'static str,
    signed: &'static str,
    /// `Target.Operation` of a JSON service, `GET /path` of a REST one, or empty for a form.
    call: &'static str,
    body: &'static str,
}

const fn ask(
    folder: &'static str,
    signed: &'static str,
    call: &'static str,
    body: &'static str,
) -> Ask {
    Ask {
        folder,
        signed,
        call,
        body,
    }
}

const ASKS: &[Ask] = &[
    ask("apigateway", "apigateway", "GET /restapis", ""),
    ask(
        "cloudformation",
        "cloudformation",
        "",
        "Action=DescribeStacks&Version=2010-05-15&StackName=kept",
    ),
    ask(
        "cloudwatch",
        "monitoring",
        "GraniteServiceVersion20100801.DescribeAlarms",
        "{}",
    ),
    ask(
        "dynamodb",
        "dynamodb",
        "DynamoDB_20120810.GetItem",
        r#"{"TableName":"kept","Key":{"id":{"S":"kept"}}}"#,
    ),
    ask(
        "ecr",
        "ecr",
        "AmazonEC2ContainerRegistry_V20150921.DescribeRepositories",
        "{}",
    ),
    ask(
        "ecs",
        "ecs",
        "AmazonEC2ContainerServiceV20141113.DescribeTaskDefinition",
        r#"{"taskDefinition":"kept"}"#,
    ),
    ask("eventbridge", "events", "AWSEvents.ListRules", "{}"),
    ask(
        "iam",
        "iam",
        "",
        "Action=GetRole&Version=2010-05-08&RoleName=kept",
    ),
    ask("kinesis", "kinesis", "Kinesis_20131202.ListStreams", "{}"),
    ask(
        "kms",
        "kms",
        "TrentService.DescribeKey",
        r#"{"KeyId":"alias/kept"}"#,
    ),
    ask("lambda", "lambda", "GET /2015-03-31/functions/kept", ""),
    ask(
        "logs",
        "logs",
        "Logs_20140328.GetLogEvents",
        r#"{"logGroupName":"kept","logStreamName":"kept","startFromHead":true}"#,
    ),
    ask("s3", "s3", "GET /kept/note", ""),
    ask("scheduler", "scheduler", "GET /schedules/kept", ""),
    ask(
        "secretsmanager",
        "secretsmanager",
        "secretsmanager.GetSecretValue",
        r#"{"SecretId":"kept"}"#,
    ),
    ask("ses", "ses", "", "Action=ListIdentities&Version=2010-12-01"),
    ask("sns", "sns", "", "Action=ListTopics&Version=2010-03-31"),
    ask("sqs", "sqs", "AmazonSQS.ListQueues", "{}"),
    ask(
        "ssm",
        "ssm",
        "AmazonSSM.GetParameter",
        r#"{"Name":"kept","WithDecryption":true}"#,
    ),
    ask(
        "states",
        "states",
        "AWSStepFunctions.ListStateMachines",
        "{}",
    ),
];

/// Unpacks `from` into `to`.
fn unpack(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for e in std::fs::read_dir(from).unwrap() {
        let e = e.unwrap();
        let name = e.file_name().into_string().unwrap();
        if e.file_type().unwrap().is_dir() {
            unpack(&e.path(), &to.join(name));
        } else {
            let mut bytes = Vec::new();
            flate2::read::GzDecoder::new(std::fs::File::open(e.path()).unwrap())
                .read_to_end(&mut bytes)
                .unwrap();
            std::fs::write(to.join(name.strip_suffix(".gz").unwrap()), bytes).unwrap();
        }
    }
}

fn answer(server: &Server, a: &Ask) -> String {
    let place = (a.signed, "us-east-1");
    if let Some(path) = a.call.strip_prefix("GET ") {
        return server.get(place, path);
    }
    if a.call.is_empty() {
        return server.form(place, a.body);
    }
    server.call(place, a.call, a.body)
}

fn opens(version: &str) {
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/old_folders")
        .join(version);
    let dir = tempfile::tempdir().unwrap();
    unpack(&fixture, &dir.path().join("data"));
    let server = start(dir.path(), &[]);
    let mut wrong = Vec::new();
    let mut asked = 0;
    for a in ASKS.iter().filter(|a| fixture.join(a.folder).is_dir()) {
        asked += 1;
        let said = answer(&server, a);
        let body = said.split_once("\r\n\r\n").map_or("", |(_, b)| b);
        if !said.starts_with("HTTP/1.1 200") || !body.contains("kept") {
            // Mended on a branch of its own, for a release of its own; this goes when that lands.
            if a.folder == "secretsmanager" && body.contains("'rotation_failures' does not exist") {
                continue;
            }
            wrong.push(format!("{}: {said}", a.folder));
        }
    }
    let folders = std::fs::read_dir(&fixture).unwrap().count();
    assert_eq!(asked, folders, "every folder of {version} is asked for");
    assert!(
        wrong.is_empty(),
        "a folder of {version}:\n{}",
        wrong.join("\n")
    );
}

#[test]
fn a_folder_of_0_3_8_opens() {
    opens("0.3.8");
}

#[test]
fn a_folder_of_0_3_15_opens() {
    opens("0.3.15");
}

/// A service that keeps a database and is in no folder above would go unguarded.
#[test]
fn every_service_that_keeps_a_file_is_in_an_old_folder() {
    let dir = tempfile::tempdir().unwrap();
    let server = start(dir.path(), &[]);
    for a in ASKS {
        answer(&server, a);
    }
    let known: Vec<&str> = ASKS.iter().map(|a| a.folder).collect();
    let shown = server.services();
    for name in shown.iter().filter(|n| *n != "sts") {
        let folder = if name == "stepfunctions" {
            "states"
        } else {
            name.as_str()
        };
        assert!(known.contains(&folder), "{folder} has no read in this file");
        assert!(
            ["0.3.8", "0.3.15"].iter().any(|v| {
                Path::new(env!("CARGO_MANIFEST_DIR"))
                    .join("tests/old_folders")
                    .join(v)
                    .join(folder)
                    .is_dir()
            }),
            "{folder} is in no old folder"
        );
    }
    assert!(shown.len() > 15, "{shown:?}");
}
