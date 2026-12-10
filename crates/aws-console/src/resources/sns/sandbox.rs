//! SNS's SMS sandbox: the destination phone numbers an account has added, each pending until it is verified with the one-time
//! password AWS would text it. No SMS is sent locally, so the console reads the passwords from SNS's doze-only view
//! (`crate::api::sns`), and verifies a number with `VerifySMSSandboxPhoneNumber` as the phone's owner would.
//!
//! A number has no page of its own: the list is the whole of it (its status, its password, Verify and Delete). The account's
//! sandbox status and its origination numbers are kind operations the page reads beside the list.

use super::super::Format::Text as Plain;
use super::super::{Create, Delete, Input, InputKind, Kind, List, Step, Text, col, input, ops};

/// The languages `CreateSMSSandboxPhoneNumber` takes for the password's message (the model's `LanguageCodeString`).
const LANGUAGES: &[&str] = &[
    "en-US", "en-GB", "es-419", "es-ES", "de-DE", "fr-CA", "fr-FR", "it-IT", "ja-JP", "pt-BR",
    "kr-KR", "zh-CN", "zh-TW",
];

pub(super) const SANDBOX: Kind = Kind {
    id: "sms-sandbox",
    title: "Sandbox phone numbers",
    one: "sandbox phone number",
    about: "The destination phone numbers of the SMS sandbox, each pending until it is verified with its one-time password.",
    // Not `PhoneNumber`: Publish names a phone number too, and a text is not sent to a number of the sandbox.
    members: &[],
    list: List {
        step: Step::new("ListSMSSandboxPhoneNumbers", r#"{"NextToken":"{token}"}"#),
        items: "PhoneNumbers",
        item_as: "PhoneNumber",
        token_out: "NextToken",
        id: "PhoneNumber",
        name: Text::at("PhoneNumber"),
        label: None,
        split: None,
    },
    columns: &[col("Status", "Status", Plain)],
    create: Some(Create {
        inputs: &[
            Input {
                required: true,
                placeholder: "+14255550100",
                ..input(
                    "PhoneNumber",
                    "Phone number",
                    "In E.164 form: a plus sign, the country code and the number.",
                    InputKind::Text,
                )
            },
            Input {
                value: "en-US",
                ..input(
                    "LanguageCode",
                    "Verification message language",
                    "The language AWS would text the one-time password in.",
                    InputKind::Select(LANGUAGES),
                )
            },
        ],
        steps: &[Step::new(
            "CreateSMSSandboxPhoneNumber",
            r#"{"PhoneNumber":"{form:PhoneNumber}","LanguageCode":"{form:LanguageCode}"}"#,
        )],
        name: Text::at("PhoneNumber"),
        key: "PhoneNumber",
    }),
    delete: Some(Delete {
        verb: "Delete",
        step: Step::new("DeleteSMSSandboxPhoneNumber", r#"{"PhoneNumber":"{id}"}"#),
        words: "The number leaves the SMS sandbox. Adding it again gives it a new one-time password, and it waits to be verified again.",
    }),
    // Verify names its number in the input; the account's status and its origination numbers name nothing.
    ops: &[
        ops::free("VerifySMSSandboxPhoneNumber"),
        ops::free("GetSMSSandboxAccountStatus"),
        ops::free("ListOriginationNumbers"),
    ],
    ..Kind::BARE
};
