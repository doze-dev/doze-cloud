//! A start that finds none of the data a person expects says that there is other data and where: another Region of the same folder; and a
//! data folder on a disk that is not there is refused, not made anew.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic
)]

mod start_support;

use start_support::{refused, start};

const QUEUE: &str = r#"{"QueueName":"orders"}"#;

#[test]
fn a_start_in_another_region_says_where_the_data_is() {
    let dir = tempfile::tempdir().unwrap();
    let said = || std::fs::read_to_string(dir.path().join("stderr")).unwrap();
    let server = start(dir.path(), &[]);
    let made = server.call(("sqs", "us-east-1"), "AmazonSQS.CreateQueue", QUEUE);
    assert!(made.starts_with("HTTP/1.1 200"), "{made}");
    assert!(!said().contains("holds data of"), "{}", said());
    drop(server);

    // Until something is there: looking makes a file for the region, and a default bus.
    for _ in 0..2 {
        let server = start(dir.path(), &["--region", "eu-west-1"]);
        assert!(
            said().contains("holds data of us-east-1 (SQS)"),
            "{}",
            said()
        );
        for (place, target) in [
            ("sqs", "AmazonSQS.ListQueues"),
            ("dynamodb", "DynamoDB_20120810.ListTables"),
            ("events", "AWSEvents.ListEventBuses"),
            ("kms", "TrentService.ListKeys"),
            ("logs", "Logs_20140328.DescribeLogGroups"),
            ("ssm", "AmazonSSM.DescribeParameters"),
            ("secretsmanager", "secretsmanager.ListSecrets"),
        ] {
            let listed = server.call((place, "eu-west-1"), target, "{}");
            assert!(listed.starts_with("HTTP/1.1 200"), "{target}: {listed}");
        }
        let groups = server.get(("scheduler", "eu-west-1"), "/schedule-groups");
        assert!(groups.starts_with("HTTP/1.1 200"), "{groups}");
        // What they changed is on disk.
        std::thread::sleep(std::time::Duration::from_millis(300));
    }

    let server = start(dir.path(), &["--region", "eu-west-1"]);
    assert!(
        said().contains("holds data of us-east-1 (SQS) and none of eu-west-1"),
        "{}",
        said()
    );
    let made = server.call(("sqs", "eu-west-1"), "AmazonSQS.CreateQueue", QUEUE);
    assert!(made.starts_with("HTTP/1.1 200"), "{made}");
    drop(server);

    let server = start(dir.path(), &["--region", "eu-west-1"]);
    assert!(!said().contains("holds data of"), "{}", said());
    drop(server);
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[test]
fn a_data_folder_on_a_disk_that_is_not_there_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let disk = if cfg!(target_os = "macos") {
        "/Volumes/no-such-disk-of-doze"
    } else {
        "/media/nobody/no-such-disk-of-doze"
    };
    let out = refused(dir.path(), &["--data-dir", &format!("{disk}/data")]);
    let said = String::from_utf8_lossy(&out.stderr).into_owned();
    assert!(!out.status.success());
    assert!(said.contains(&format!("{disk} is not there")), "{said}");
}
