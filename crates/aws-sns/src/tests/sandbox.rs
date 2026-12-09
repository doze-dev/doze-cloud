//! The SMS sandbox: a number is added, verified with the password no SMS carries, listed and removed.

use serde_json::json;

use super::World;

const PHONE: &str = "+14155552671";

fn otp(w: &World, number: &str) -> String {
    w.core.sandbox.get(number).unwrap().otp.clone()
}

#[test]
fn a_number_is_verified_with_the_password_doze_keeps() {
    let mut w = World::new();
    assert_eq!(
        w.ok("GetSMSSandboxAccountStatus", &json!({})),
        json!({"IsInSandbox": true})
    );
    assert_eq!(
        w.ok("ListSMSSandboxPhoneNumbers", &json!({}))["PhoneNumbers"],
        json!([])
    );
    w.ok(
        "CreateSMSSandboxPhoneNumber",
        &json!({"PhoneNumber": PHONE}),
    );
    let first = otp(&w, PHONE);
    assert_eq!(first.len(), 6);
    assert_eq!(
        w.ok("ListSMSSandboxPhoneNumbers", &json!({}))["PhoneNumbers"],
        json!([{"PhoneNumber": PHONE, "Status": "Pending"}])
    );
    let wrong = if first == "000000" {
        "111111"
    } else {
        "000000"
    };
    assert_eq!(
        w.err(
            "VerifySMSSandboxPhoneNumber",
            &json!({"PhoneNumber": PHONE, "OneTimePassword": wrong})
        )
        .0,
        "VerificationException"
    );
    w.ok(
        "VerifySMSSandboxPhoneNumber",
        &json!({"PhoneNumber": PHONE, "OneTimePassword": first}),
    );
    assert_eq!(
        w.ok("ListSMSSandboxPhoneNumbers", &json!({}))["PhoneNumbers"],
        json!([{"PhoneNumber": PHONE, "Status": "Verified"}])
    );
    assert_eq!(
        w.err(
            "CreateSMSSandboxPhoneNumber",
            &json!({"PhoneNumber": PHONE})
        )
        .0,
        "UserErrorException"
    );
    assert_eq!(
        w.core.sandbox_view()["PhoneNumbers"][0]["OneTimePassword"],
        first
    );
    removed(&mut w);
}

/// The number removed, and then unknown.
fn removed(w: &mut World) {
    w.ok(
        "DeleteSMSSandboxPhoneNumber",
        &json!({"PhoneNumber": PHONE}),
    );
    assert_eq!(
        w.err(
            "DeleteSMSSandboxPhoneNumber",
            &json!({"PhoneNumber": PHONE})
        )
        .0,
        "ResourceNotFoundException"
    );
    assert_eq!(
        w.err(
            "VerifySMSSandboxPhoneNumber",
            &json!({"PhoneNumber": PHONE, "OneTimePassword": "123456"})
        )
        .0,
        "ResourceNotFoundException"
    );
}

#[test]
fn the_sandbox_holds_ten_numbers_in_e164_and_no_origination_numbers() {
    let mut w = World::new();
    assert_eq!(
        w.err(
            "CreateSMSSandboxPhoneNumber",
            &json!({"PhoneNumber": "12345"})
        )
        .0,
        "InvalidParameterException"
    );
    for i in 0..10 {
        w.ok(
            "CreateSMSSandboxPhoneNumber",
            &json!({"PhoneNumber": format!("+1415555000{i}")}),
        );
    }
    assert_eq!(
        w.err(
            "CreateSMSSandboxPhoneNumber",
            &json!({"PhoneNumber": "+14155550100"})
        )
        .0,
        "UserErrorException"
    );
    // A pending number asked for again is sent a new password, and still counts once.
    w.ok(
        "CreateSMSSandboxPhoneNumber",
        &json!({"PhoneNumber": "+14155550000"}),
    );
    let two = w.ok("ListSMSSandboxPhoneNumbers", &json!({"MaxResults": 2}));
    assert_eq!(two["PhoneNumbers"].as_array().unwrap().len(), 2);
    assert_eq!(
        w.ok("ListOriginationNumbers", &json!({}))["PhoneNumbers"],
        json!([])
    );
}
