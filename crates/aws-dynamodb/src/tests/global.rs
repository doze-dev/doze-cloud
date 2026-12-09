//! Global-table settings, stored and shown: replicas, witnesses, the consistency mode and the settings replication mode.

use serde_json::json;

use super::World;

#[test]
fn a_replica_is_listed_active_until_it_is_deleted_and_no_data_moves() {
    let mut w = World::new();
    w.table("glob", false);
    w.put("glob", json!({"pk": {"S": "a"}}));
    let up = w.ok(
        "UpdateTable",
        json!({"TableName": "glob", "ReplicaUpdates": [{"Create": {"RegionName": "us-west-2", "TableClassOverride": "STANDARD"}}]}),
    );
    let t = &up["TableDescription"];
    assert_eq!(t["Replicas"][0]["RegionName"], "us-west-2");
    assert_eq!(t["Replicas"][0]["ReplicaStatus"], "ACTIVE");
    assert_eq!(
        t["Replicas"][0]["ReplicaTableClassSummary"]["TableClass"],
        "STANDARD"
    );
    assert_eq!(t["GlobalTableVersion"], "2019.11.21");
    assert_eq!(
        t["StreamSpecification"]["StreamViewType"],
        "NEW_AND_OLD_IMAGES"
    );
    let again = w.err(
        "UpdateTable",
        json!({"TableName": "glob", "ReplicaUpdates": [{"Create": {"RegionName": "us-west-2"}}]}),
    );
    assert_eq!(again.code, "ValidationException");
    w.restart();
    let d = w.ok("DescribeTable", json!({"TableName": "glob"}));
    assert_eq!(d["Table"]["Replicas"].as_array().unwrap().len(), 1);
    assert_eq!(d["Table"]["ItemCount"], 1);
    w.ok(
        "UpdateTable",
        json!({"TableName": "glob", "ReplicaUpdates": [{"Delete": {"RegionName": "us-west-2"}}]}),
    );
    let d = w.ok("DescribeTable", json!({"TableName": "glob"}));
    assert!(d["Table"].get("Replicas").is_none(), "{d}");
    let absent = w.err(
        "UpdateTable",
        json!({"TableName": "glob", "ReplicaUpdates": [{"Delete": {"RegionName": "eu-west-1"}}]}),
    );
    assert_eq!(absent.code, "ValidationException");
}

#[test]
fn witnesses_consistency_and_the_settings_mode_are_kept() {
    let mut w = World::new();
    w.ok(
        "CreateTable",
        json!({"TableName": "mrsc", "KeySchema": [{"AttributeName": "pk", "KeyType": "HASH"}],
            "AttributeDefinitions": [{"AttributeName": "pk", "AttributeType": "S"}], "BillingMode": "PAY_PER_REQUEST",
            "GlobalTableSettingsReplicationMode": "ENABLED"}),
    );
    let d = w.ok("DescribeTable", json!({"TableName": "mrsc"}));
    assert_eq!(d["Table"]["GlobalTableSettingsReplicationMode"], "ENABLED");
    w.ok(
        "UpdateTable",
        json!({"TableName": "mrsc", "MultiRegionConsistency": "STRONG",
            "ReplicaUpdates": [{"Create": {"RegionName": "us-east-2"}}],
            "GlobalTableWitnessUpdates": [{"Create": {"RegionName": "us-west-2"}}]}),
    );
    let d = w.ok("DescribeTable", json!({"TableName": "mrsc"}));
    assert_eq!(d["Table"]["MultiRegionConsistency"], "STRONG");
    assert_eq!(
        d["Table"]["GlobalTableWitnesses"][0]["RegionName"],
        "us-west-2"
    );
    w.ok("DeleteTable", json!({"TableName": "mrsc"}));
}
