//! What an account outside an organization is told, role templates that do not exist, and the account's properties.

use serde_json::json;

use super::World;

#[test]
fn centralized_root_access_needs_an_organization() {
    let mut w = World::new();
    for op in [
        "ListOrganizationsFeatures",
        "EnableOrganizationsRootCredentialsManagement",
        "DisableOrganizationsRootCredentialsManagement",
        "EnableOrganizationsRootSessions",
        "DisableOrganizationsRootSessions",
    ] {
        assert_eq!(
            w.err(op, &json!({})).0,
            "OrganizationNotFoundException",
            "{op}"
        );
    }
}

#[test]
fn an_organizations_access_report_fails_and_says_why() {
    let mut w = World::new();
    let job = w.ok(
        "GenerateOrganizationsAccessReport",
        &json!({"EntityPath": "o-a1b2c3d4e5/r-f6g7h8i9j0example"}),
    )["JobId"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(job.len(), 36);
    let got = w.ok("GetOrganizationsAccessReport", &json!({"JobId": job}));
    assert_eq!(got["JobStatus"], "FAILED");
    assert_eq!(
        got["ErrorDetails"]["Code"],
        "AWSOrganizationsNotInUseException"
    );
    let unknown = "00000000-0000-4000-8000-000000000000";
    assert_eq!(
        w.err("GetOrganizationsAccessReport", &json!({"JobId": unknown}))
            .0,
        "NoSuchEntityException"
    );
}

#[test]
fn there_are_no_role_templates() {
    let mut w = World::new();
    let arn = json!({"TemplateArn": "arn:aws:iam::aws:role-template/ReadOnly"});
    assert_eq!(w.err("AcquireRole", &arn).0, "NoSuchEntityException");
    assert_eq!(
        w.err("GetRoleTemplateVersion", &arn).0,
        "NoSuchEntityException"
    );
}

#[test]
fn account_properties_are_kept_and_their_keys_checked() {
    let mut w = World::new();
    assert_eq!(
        w.ok("GetAccountProperties", &json!({}))["Properties"],
        json!({})
    );
    w.ok(
        "PutAccountProperties",
        &json!({"Properties": {"RoleManager/Enabled": "true", "RoleManager/Limit": "5"}}),
    );
    w.ok(
        "PutAccountProperties",
        &json!({"Properties": {"RoleManager/Limit": "6"}}),
    );
    assert_eq!(
        w.ok("GetAccountProperties", &json!({}))["Properties"],
        json!({"RoleManager/Enabled": "true", "RoleManager/Limit": "6"})
    );
    for bad in [
        json!({"Properties": {"NoSlash": "x"}}),
        json!({"Properties": {"A/b/c": "x"}}),
        json!({"Properties": {"A/x": "1", "B/y": "2"}}),
    ] {
        assert_eq!(
            w.err("PutAccountProperties", &bad).0,
            "InvalidInputException",
            "{bad}"
        );
    }
}
