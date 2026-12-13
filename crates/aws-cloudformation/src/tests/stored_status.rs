//! Statuses are kept as their names: a record written when each status was a `String` opens as the enums, and is written
//! back byte for byte. The `Old*` structs are the records' shapes before the enums, field for field (an empty list of a type
//! the test does not need is written as an empty list of strings: the same bytes).

use std::collections::BTreeMap;

use doze_store::record::{decode, encode};
use serde::{Deserialize, Serialize};

use crate::change_set_status::ChangeSetStatus;
use crate::detailed_status::DetailedStatus;
use crate::drift::detection_status::DetectionStatus;
use crate::drift::resource_drift_status::ResourceDriftStatus;
use crate::drift::stack_drift_status::StackDriftStatus;
use crate::drift::{Detection, ResourceDrift};
use crate::execution_status::ExecutionStatus;
use crate::model::{ChangeSet, Event, Stack};
use crate::status::Status;

#[derive(Default, Serialize, Deserialize)]
struct OldStack {
    id: String,
    name: String,
    status: String,
    reason: Option<String>,
    created_ms: i64,
    updated_ms: Option<i64>,
    deleted_ms: Option<i64>,
    description: Option<String>,
    body: String,
    processed: String,
    params: Vec<String>,
    tags: Vec<(String, String)>,
    capabilities: Vec<String>,
    notification_arns: Vec<String>,
    disable_rollback: bool,
    termination_protection: bool,
    role_arn: Option<String>,
    timeout: Option<i64>,
    policy: Option<String>,
    outputs: Vec<String>,
    resources: BTreeMap<String, OldRes>,
    last_op: Option<(String, String)>,
    change_set_id: Option<String>,
    parent_id: Option<String>,
    root_id: Option<String>,
    imports: Vec<String>,
    events: u64,
    retain_except_on_create: bool,
    previous: Option<OldPrevious>,
}

#[derive(Default, Serialize, Deserialize)]
struct OldPrevious {
    body: String,
    processed: String,
    params: Vec<String>,
    description: Option<String>,
    resources: BTreeMap<String, OldRes>,
}

#[derive(Default, Serialize, Deserialize)]
struct OldRes {
    ty: String,
    physical: Option<String>,
    status: String,
    reason: Option<String>,
    updated_ms: i64,
    props: String,
    attrs: String,
    metadata: Option<String>,
    description: Option<String>,
    skipped: bool,
}

#[derive(Default, Serialize, Deserialize)]
struct OldEvent {
    stack_id: String,
    id: String,
    stack_name: String,
    op_id: Option<String>,
    logical: String,
    physical: String,
    ty: String,
    at_ms: i64,
    status: String,
    reason: Option<String>,
    props: Option<String>,
    token: Option<String>,
    detailed: Option<String>,
}

#[derive(Default, Serialize, Deserialize)]
struct OldChangeSet {
    id: String,
    name: String,
    stack_id: String,
    stack_name: String,
    description: Option<String>,
    created_ms: i64,
    status: String,
    reason: Option<String>,
    execution: String,
    kind: String,
    body: String,
    processed: String,
    params: Vec<String>,
    capabilities: Vec<String>,
    tags: Vec<(String, String)>,
    notification_arns: Vec<String>,
    changes: String,
    include_nested: bool,
    on_failure: Option<String>,
    disable_rollback: bool,
    role_arn: Option<String>,
    parent_id: Option<String>,
    root_id: Option<String>,
    imports: Vec<String>,
}

#[derive(Default, Serialize, Deserialize)]
struct OldDetection {
    id: String,
    stack_id: String,
    started_ms: i64,
    status: String,
    reason: Option<String>,
    stack_status: Option<String>,
    drifted: Option<u32>,
}

#[derive(Default, Serialize, Deserialize)]
struct OldResourceDrift {
    stack_id: String,
    logical: String,
    physical: Option<String>,
    ty: String,
    status: String,
    expected: Option<String>,
    actual: Option<String>,
    diffs: Vec<String>,
    at_ms: i64,
    reason: Option<String>,
}

/// `old` encoded, decoded as `New`, encoded again: the same bytes. The decoded record is returned for its fields to be read.
fn same_bytes<Old: Serialize, New: Serialize + serde::de::DeserializeOwned>(old: &Old) -> New {
    let bytes = encode("old", 1, old).unwrap();
    let new: New = decode("new", 1, &bytes).unwrap();
    assert_eq!(encode("new", 1, &new).unwrap(), bytes);
    new
}

fn res(status: &str) -> OldRes {
    OldRes {
        ty: "AWS::SQS::Queue".into(),
        status: status.into(),
        ..OldRes::default()
    }
}

#[test]
fn every_stack_resource_and_event_status_opens_and_is_written_back_the_same() {
    for name in Status::NAMES {
        let old = OldStack {
            name: "app".into(),
            status: (*name).into(),
            resources: BTreeMap::from([("Q".into(), res(name))]),
            previous: Some(OldPrevious {
                resources: BTreeMap::from([("Q".into(), res(name))]),
                ..OldPrevious::default()
            }),
            ..OldStack::default()
        };
        let stack: Stack = same_bytes(&old);
        assert_eq!(stack.status.as_str(), *name);
        assert_eq!(stack.resources["Q"].status.as_str(), *name);
        for detailed in [None, Some("CONFIGURATION_COMPLETE")] {
            let old = OldEvent {
                logical: "Q".into(),
                status: (*name).into(),
                detailed: detailed.map(str::to_owned),
                ..OldEvent::default()
            };
            let event: Event = same_bytes(&old);
            assert_eq!(event.status.as_str(), *name);
            assert_eq!(
                event.detailed,
                detailed.map(|_| DetailedStatus::ConfigurationComplete)
            );
        }
    }
}

#[test]
fn every_change_set_and_drift_status_opens_and_is_written_back_the_same() {
    for (status, execution) in [
        ("CREATE_COMPLETE", ExecutionStatus::NAMES),
        ("FAILED", &["UNAVAILABLE"][..]),
    ] {
        for exec in execution {
            let old = OldChangeSet {
                status: status.into(),
                execution: (*exec).into(),
                kind: "UPDATE".into(),
                ..OldChangeSet::default()
            };
            let c: ChangeSet = same_bytes(&old);
            assert_eq!(c.status.as_str(), status);
            assert_eq!(c.execution.as_str(), *exec);
        }
    }
    assert_eq!(ChangeSetStatus::NAMES, ["CREATE_COMPLETE", "FAILED"]);
    for status in DetectionStatus::NAMES {
        for stack_status in [None, Some("DRIFTED"), Some("IN_SYNC"), Some("UNKNOWN")] {
            let old = OldDetection {
                status: (*status).into(),
                stack_status: stack_status.map(str::to_owned),
                ..OldDetection::default()
            };
            let d: Detection = same_bytes(&old);
            assert_eq!(d.status.as_str(), *status);
            assert_eq!(d.stack_status.map(StackDriftStatus::as_str), stack_status);
        }
    }
    for status in ResourceDriftStatus::NAMES {
        let old = OldResourceDrift {
            status: (*status).into(),
            ..OldResourceDrift::default()
        };
        let d: ResourceDrift = same_bytes(&old);
        assert_eq!(d.status.as_str(), *status);
    }
}

#[test]
fn a_status_no_variant_has_is_refused_not_guessed() {
    let old = OldEvent {
        status: "CREATE_PENDING".into(),
        ..OldEvent::default()
    };
    let bytes = encode("old", 1, &old).unwrap();
    // postcard words every refusal alike; the record is refused (not opened as some other status).
    assert!(decode::<Event>("event", 1, &bytes).is_err());
    assert_eq!(Status::parse("CREATE_PENDING"), None);
}
