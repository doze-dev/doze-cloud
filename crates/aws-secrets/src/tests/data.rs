//! `doze-cloud aws data` on Secrets Manager: a secret with versions is listed with a note, `--old-versions` removes the versions with no
//! staging label and keeps the current and previous values, other prunes are refused, and a reset removes every secret.

use aws_wire::storage::{Emptied, Prune, StorageError};
use serde_json::json;

use super::{Bus, START, World, temp};
use crate::core::Core;
use aws_actor::{DataAsk, DataReply};

fn on_disk(dir: &std::path::Path) -> World {
    let clock = std::sync::Arc::new(doze_runtime::ManualClock::at(START));
    let bus = Bus::new();
    let core = Core::open_in(dir, clock.clone(), Some(bus.peers.clone())).unwrap();
    World::with(core, clock, bus)
}

/// The service stopped and started again over the same directory, with the same KMS beside it.
fn reopen(w: World, dir: &std::path::Path) -> World {
    let mut w = w;
    w.core.db.take().unwrap().close();
    w.core = Core::open_in(dir, w.clock.clone(), Some(w.bus.peers.clone())).unwrap();
    w
}

fn ask(w: &mut World, ask: DataAsk) -> Result<Emptied, StorageError> {
    match data_now(&mut w.core, "us-east-1", ask) {
        DataReply::Emptied(done) => done,
        other => panic!("{other:?}"),
    }
}

fn old_versions(name: &str, dry_run: bool) -> DataAsk {
    DataAsk::Empty {
        name: name.into(),
        prune: Prune {
            old_versions: true,
            dry_run,
            ..Prune::default()
        },
    }
}

#[test]
fn secrets_are_listed_and_the_unlabelled_versions_of_one_removed() {
    let dir = temp();
    let mut w = on_disk(dir.path());
    let big = "s".repeat(4000);
    w.ok(
        "CreateSecret",
        &json!({"Name": "db", "SecretString": format!("0{big}")}),
    );
    for n in 1..40 {
        w.ok(
            "PutSecretValue",
            &json!({"SecretId": "db", "SecretString": format!("{n}{big}")}),
        );
    }
    w.ok("CreateSecret", &json!({"Name": "one", "SecretString": "x"}));

    let DataReply::Usage(Ok((resources, _))) = data_now(&mut w.core, "us-east-1", DataAsk::Usage)
    else {
        panic!()
    };
    assert_eq!(resources.len(), 2, "both secrets: {resources:?}");
    assert_eq!((resources[1].items, resources[1].notes.len()), (1, 0));
    assert_eq!(resources[0].items, 40);
    assert_eq!(
        resources[0].notes[0].text,
        "in 38 versions with no staging label"
    );

    let would = ask(&mut w, old_versions("db", true)).unwrap();
    assert_eq!((would.items, would.freed), (38, 0));
    let done = ask(&mut w, old_versions("db", false)).unwrap();
    assert_eq!(done.items, 38);
    assert!(done.freed > 0, "the file shrank: {done:?}");

    let mut w = reopen(w, dir.path());
    let got = w.ok("GetSecretValue", &json!({"SecretId": "db"}));
    assert!(got["SecretString"].as_str().unwrap().starts_with("39"));
    let previous = w.ok(
        "GetSecretValue",
        &json!({"SecretId": "db", "VersionStage": "AWSPREVIOUS"}),
    );
    assert!(previous["SecretString"].as_str().unwrap().starts_with("38"));
    let listed = w.ok(
        "ListSecretVersionIds",
        &json!({"SecretId": "db", "IncludeDeprecated": true}),
    );
    assert_eq!(listed["Versions"].as_array().unwrap().len(), 2);

    assert!(matches!(
        ask(
            &mut w,
            DataAsk::Empty {
                name: "db".into(),
                prune: Prune::default()
            }
        ),
        Err(StorageError::Unsupported(_))
    ));
    assert_eq!(
        ask(&mut w, old_versions("nope", false)),
        Err(StorageError::NotFound)
    );
}

#[test]
fn a_reset_removes_every_secret_and_the_name_is_free() {
    let dir = temp();
    let mut w = on_disk(dir.path());
    w.ok("CreateSecret", &json!({"Name": "db", "SecretString": "x"}));
    w.ok(
        "DeleteSecret",
        &json!({"SecretId": "db", "RecoveryWindowInDays": 7}),
    );
    let done = ask(&mut w, DataAsk::Reset { dry_run: false }).unwrap();
    assert_eq!(done.items, 1);
    let mut w = reopen(w, dir.path());
    let all = w.ok("ListSecrets", &json!({"IncludePlannedDeletion": true}));
    assert!(all["SecretList"].as_array().unwrap().is_empty());
    // A secret scheduled for deletion holds its name on AWS; after a reset it is free at once.
    w.ok("CreateSecret", &json!({"Name": "db", "SecretString": "x"}));
}

/// A data question, on a runtime of one thread as the server's (a compaction goes to its blocking pool).
fn data_now(
    core: &mut crate::core::Core,
    region: &str,
    ask: aws_actor::DataAsk,
) -> aws_actor::DataReply {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(core.data(region, ask))
}

#[test]
fn a_failed_rotation_is_not_tried_again_because_the_region_was_closed_and_opened() {
    let dir = super::temp();
    let mut w = on_disk(dir.path());
    w.create("db", "orig");
    let started = w.ok(
        "RotateSecret",
        &serde_json::json!({"SecretId": "db", "RotationLambdaARN": "arn:aws:lambda:us-east-1:000000000000:function:rotate",
            "RotationRules": {"AutomaticallyAfterDays": 1}}),
    );
    let token = started["VersionId"].as_str().unwrap().to_owned();
    w.core.close_failed("db", &token);
    // Two days on the timer tries again, and it fails again.
    w.clock.advance(2 * 86_400_000);
    let mut ticked = w.core.tick();
    let again = ticked.runs.pop().expect("the timer started it").token;
    w.core.close_failed("db", &again);
    let held = w.core.next_due().expect("the schedule waits for a window");
    w.core.flush().unwrap();
    // The region is quiet, its actor closed, and a timer or a call opens it again.
    let w = reopen(w, dir.path());
    assert_eq!(
        w.core.next_due(),
        Some(held),
        "the window after the failure is still what is waited for"
    );
}
