//! SES: identities, templates, configuration sets and the account's suppression list, through SES v2 (the store is one: what
//! v1 made shows here too). The sent mail and the account are the service's own page in the app (`pages/resources/ses`), which
//! reads the sent mail from SES's doze-only address through [`crate::ses`].

use super::Format::{Flag, Json, Mono, Named, Text as Plain, Time};
use super::ops::free;
use super::{
    Create, Deep, Delete, Descriptor, Field, Input, InputKind, Kind, LinkTo, List, Op, Step, Text,
    col, field, input, op,
};

const IDENTITY_TYPES: &[(&str, &str)] = &[
    ("EMAIL_ADDRESS", "Address"),
    ("DOMAIN", "Domain"),
    ("MANAGED_DOMAIN", "Managed domain"),
];
const VERIFICATION: &[(&str, &str)] = &[
    ("SUCCESS", "Verified"),
    ("PENDING", "Pending"),
    ("FAILED", "Failed"),
    ("TEMPORARY_FAILURE", "Temporary failure"),
    ("NOT_STARTED", "Not started"),
];
/// A switch that is on unless it says false.
const ON_OFF: &[(&str, &str)] = &[("true", "On"), ("false", "Off")];
const REASONS: &[(&str, &str)] = &[("BOUNCE", "Bounce"), ("COMPLAINT", "Complaint")];

/// What the service's page reads and does without a resource: the account, its sending switch and what it suppresses, and the
/// Account tab's Send test email (a real `SendEmail`, kept, relayed and in Live as any send is).
const ACCOUNT_OPS: &[Op] = &[
    free("GetAccount"),
    free("PutAccountSendingAttributes"),
    free("PutAccountSuppressionAttributes"),
    free("SendEmail"),
];

const fn list(op: &'static str, body: &'static str, items: &'static str, id: &'static str) -> List {
    List {
        step: Step::new(op, body),
        items,
        item_as: id,
        token_out: "NextToken",
        id,
        name: Text::at(id),
        label: None,
        split: None,
    }
}

const IDENTITIES: Kind = Kind {
    id: "identities",
    title: "Identities",
    one: "identity",
    about: "The addresses and domains mail may be sent from. Locally an identity is verified the moment it is made.",
    members: &["EmailIdentity", "Identity"],
    list: list(
        "ListEmailIdentities",
        r#"{"PageSize":1000,"NextToken":"{token}"}"#,
        "EmailIdentities",
        "IdentityName",
    ),
    columns: &[
        col("Type", "IdentityType", Named(IDENTITY_TYPES)),
        col("Verification", "VerificationStatus", Named(VERIFICATION)),
        col("Sending", "SendingEnabled", Flag("On", "Off")),
    ],
    detail: &[Step::new("GetEmailIdentity", r#"{"EmailIdentity":"{id}"}"#)],
    fields: &[
        field("Type", "IdentityType", Named(IDENTITY_TYPES)),
        field("Verification", "VerificationStatus", Named(VERIFICATION)),
        field(
            "Verified for sending",
            "VerifiedForSendingStatus",
            Flag("Yes", "No"),
        ),
        field("DKIM", "DkimAttributes.Status", Named(VERIFICATION)),
        field("DKIM tokens", "DkimAttributes.Tokens", Json),
        field(
            "Feedback forwarding",
            "FeedbackForwardingStatus",
            Flag("On", "Off"),
        ),
        field(
            "MAIL FROM domain",
            "MailFromAttributes.MailFromDomain",
            Mono,
        ),
        Field {
            link: &[LinkTo {
                service: "ses",
                kind: "configuration-sets",
                after: "",
                when: None,
            }],
            ..field("Default configuration set", "ConfigurationSetName", Mono)
        },
        field("Policies", "Policies", Json),
    ],
    create: Some(Create {
        inputs: &[Input {
            required: true,
            placeholder: "example.com or orders@example.com",
            ..input(
                "EmailIdentity",
                "Address or domain",
                "A domain lets any address at it send. Verified at once: there is no DNS or inbox to check locally.",
                InputKind::Text,
            )
        }],
        steps: &[Step::new(
            "CreateEmailIdentity",
            r#"{"EmailIdentity":"{form:EmailIdentity}"}"#,
        )],
        name: Text::at(""),
        key: "EmailIdentity",
    }),
    delete: Some(Delete {
        verb: "Delete",
        step: Step::new("DeleteEmailIdentity", r#"{"EmailIdentity":"{id}"}"#),
        words: "Mail can no longer be sent from it. The sent mail is kept.",
    }),
    ops: ACCOUNT_OPS,
    ..Kind::BARE
};

const TEMPLATES: Kind = Kind {
    id: "templates",
    title: "Templates",
    one: "template",
    about: "Messages with {{placeholders}}, filled in by SendEmail and SendBulkEmail.",
    members: &["TemplateName"],
    list: list(
        "ListEmailTemplates",
        r#"{"PageSize":100,"NextToken":"{token}"}"#,
        "TemplatesMetadata",
        "TemplateName",
    ),
    columns: &[col("Created", "CreatedTimestamp", Time)],
    detail: &[Step::new("GetEmailTemplate", r#"{"TemplateName":"{id}"}"#)],
    fields: &[
        field("Subject", "TemplateContent.Subject", Plain),
        field("Text", "TemplateContent.Text", Plain),
        field("HTML", "TemplateContent.Html", Mono),
    ],
    create: Some(Create {
        inputs: &[
            Input {
                required: true,
                placeholder: "order-shipped",
                ..input("TemplateName", "Name", "", InputKind::Text)
            },
            Input {
                required: true,
                placeholder: "Your order {{order}} is on its way",
                ..input("Subject", "Subject", "", InputKind::Text)
            },
            input("Text", "Text", "", InputKind::Textarea),
            input("Html", "HTML", "", InputKind::Textarea),
        ],
        steps: &[Step::new(
            "CreateEmailTemplate",
            r#"{"TemplateName":"{form:TemplateName}","TemplateContent":{"Subject":"{form:Subject}","Text":"{form:Text}","Html":"{form:Html}"}}"#,
        )],
        name: Text::at(""),
        key: "TemplateName",
    }),
    delete: Some(Delete {
        verb: "Delete",
        step: Step::new("DeleteEmailTemplate", r#"{"TemplateName":"{id}"}"#),
        words: "A send that names it is refused from now on.",
    }),
    deep: &[Deep {
        id: "preview",
        title: "Preview",
        ops: &[
            op("GetEmailTemplate", r#"{"TemplateName":"{id}"}"#),
            op("TestRenderEmailTemplate", r#"{"TemplateName":"{id}"}"#),
            op("UpdateEmailTemplate", r#"{"TemplateName":"{id}"}"#),
        ],
    }],
    ..Kind::BARE
};

const SETS: Kind = Kind {
    id: "configuration-sets",
    title: "Configuration sets",
    one: "configuration set",
    about: "Rules a send names: where its events go, and what it suppresses.",
    members: &["ConfigurationSetName"],
    list: list(
        "ListConfigurationSets",
        r#"{"PageSize":1000,"NextToken":"{token}"}"#,
        "ConfigurationSets",
        "Name",
    ),
    detail: &[
        Step::new("GetConfigurationSet", r#"{"ConfigurationSetName":"{id}"}"#),
        Step::new(
            "GetConfigurationSetEventDestinations",
            r#"{"ConfigurationSetName":"{id}"}"#,
        ),
    ],
    fields: &[
        // A set made without SendingOptions sends: only SendingEnabled false pauses it.
        Field {
            empty: "On",
            ..field("Sending", "SendingOptions.SendingEnabled", Named(ON_OFF))
        },
        field(
            "Reputation metrics",
            "ReputationOptions.ReputationMetricsEnabled",
            Flag("On", "Off"),
        ),
        field(
            "Suppressed for",
            "SuppressionOptions.SuppressedReasons",
            Json,
        ),
        field("TLS", "DeliveryOptions.TlsPolicy", Plain),
        field(
            "Click and open domain",
            "TrackingOptions.CustomRedirectDomain",
            Mono,
        ),
        field("Event destinations", "EventDestinations", Json),
    ],
    create: Some(Create {
        inputs: &[Input {
            required: true,
            placeholder: "transactional",
            ..input("ConfigurationSetName", "Name", "", InputKind::Text)
        }],
        steps: &[Step::new(
            "CreateConfigurationSet",
            r#"{"ConfigurationSetName":"{form:ConfigurationSetName}"}"#,
        )],
        name: Text::at(""),
        key: "ConfigurationSetName",
    }),
    delete: Some(Delete {
        verb: "Delete",
        step: Step::new(
            "DeleteConfigurationSet",
            r#"{"ConfigurationSetName":"{id}"}"#,
        ),
        words: "A send that names it is refused from now on; its event destinations go with it.",
    }),
    ..Kind::BARE
};

const SUPPRESSED: Kind = Kind {
    id: "suppressed",
    title: "Suppression list",
    one: "suppressed address",
    about: "Addresses the account will not send to: a send to one bounces at once.",
    members: &["EmailAddress"],
    list: list(
        "ListSuppressedDestinations",
        r#"{"PageSize":1000,"NextToken":"{token}"}"#,
        "SuppressedDestinationSummaries",
        "EmailAddress",
    ),
    columns: &[
        col("Reason", "Reason", Named(REASONS)),
        col("Since", "LastUpdateTime", Time),
    ],
    detail: &[Step::new(
        "GetSuppressedDestination",
        r#"{"EmailAddress":"{id}"}"#,
    )],
    fields: &[
        field("Reason", "SuppressedDestination.Reason", Named(REASONS)),
        field("Since", "SuppressedDestination.LastUpdateTime", Time),
        field(
            "Message",
            "SuppressedDestination.Attributes.MessageId",
            Mono,
        ),
        field(
            "Feedback",
            "SuppressedDestination.Attributes.FeedbackId",
            Mono,
        ),
    ],
    create: Some(Create {
        inputs: &[
            Input {
                required: true,
                placeholder: "ann@example.com",
                ..input("EmailAddress", "Address", "", InputKind::Text)
            },
            Input {
                required: true,
                ..input(
                    "Reason",
                    "Reason",
                    "",
                    InputKind::Select(&["BOUNCE", "COMPLAINT"]),
                )
            },
        ],
        steps: &[Step::new(
            "PutSuppressedDestination",
            r#"{"EmailAddress":"{form:EmailAddress}","Reason":"{form:Reason}"}"#,
        )],
        name: Text::at(""),
        key: "EmailAddress",
    }),
    delete: Some(Delete {
        verb: "Remove",
        step: Step::new("DeleteSuppressedDestination", r#"{"EmailAddress":"{id}"}"#),
        words: "Mail to the address is sent again.",
    }),
    ..Kind::BARE
};

pub(super) static SES: Descriptor = Descriptor {
    service: "ses",
    target: "sesv2",
    kinds: &[IDENTITIES, TEMPLATES, SETS, SUPPRESSED],
};

/// Whether a send's sender (`Shop <orders@market.example>`) is SES identity `name`: that address, or the domain it is at.
pub(super) fn sent_by(sender: &str, name: &str) -> bool {
    let bare = match (sender.rfind('<'), sender.rfind('>')) {
        (Some(open), Some(close)) if open < close => sender.get(open + 1..close).unwrap_or(sender),
        _ => sender,
    }
    .trim();
    bare.eq_ignore_ascii_case(name)
        || bare
            .rsplit_once('@')
            .is_some_and(|(_, domain)| domain.eq_ignore_ascii_case(name))
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_send_is_its_sender_s_address_or_domain_identity() {
        assert!(super::sent_by("orders@market.example", "market.example"));
        assert!(super::sent_by(
            "Market <Orders@Market.example>",
            "orders@market.example"
        ));
        assert!(super::sent_by(
            "hello@market.example",
            "HELLO@market.example"
        ));
        assert!(!super::sent_by("hello@shop.example", "market.example"));
        assert!(!super::sent_by("market.example", "example"));
    }
}
