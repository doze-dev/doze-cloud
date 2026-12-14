//! v1 (`email`, 2010-12-01, awsQuery): which operations are built, and the code each runs. Receipt rules and filters, custom
//! verification emails and `SendBounce` are not built (receiving comes later).

use aws_model_ses::Operation;
use aws_wire::ApiError;
use aws_wire::input::In;
use aws_wire::service::Call;
use serde_json::{Value, json};

use crate::api::Api;
use crate::core::Core;
use crate::errors::not_built;
use crate::identities::v2_word;

/// Whether doze-cloud serves `op`.
pub(crate) const fn built(op: Operation) -> bool {
    use Operation as O;
    !matches!(
        op,
        O::CloneReceiptRuleSet
            | O::CreateReceiptFilter
            | O::CreateReceiptRule
            | O::CreateReceiptRuleSet
            | O::DeleteReceiptFilter
            | O::DeleteReceiptRule
            | O::DeleteReceiptRuleSet
            | O::DescribeActiveReceiptRuleSet
            | O::DescribeReceiptRule
            | O::DescribeReceiptRuleSet
            | O::ListReceiptFilters
            | O::ListReceiptRuleSets
            | O::ReorderReceiptRuleSet
            | O::SetActiveReceiptRuleSet
            | O::SetReceiptRulePosition
            | O::UpdateReceiptRule
            | O::SendBounce
            | O::CreateCustomVerificationEmailTemplate
            | O::DeleteCustomVerificationEmailTemplate
            | O::GetCustomVerificationEmailTemplate
            | O::ListCustomVerificationEmailTemplates
            | O::UpdateCustomVerificationEmailTemplate
            | O::SendCustomVerificationEmail
    )
}

/// Runs a v1 call.
pub(crate) fn dispatch(core: &mut Core, call: &Call) -> Result<Value, ApiError> {
    let Some(op) = Operation::from_index(call.op).filter(|op| built(*op)) else {
        return Err(not_built());
    };
    let r = In::of(&aws_model_ses::tables::TABLES, call);
    match op {
        Operation::SendEmail => core.v1_send_email(&r),
        Operation::SendRawEmail => core.v1_send_raw(&r),
        Operation::SendTemplatedEmail => core.v1_send_templated(&r),
        Operation::SendBulkTemplatedEmail => core.v1_send_bulk(&r),
        Operation::CreateTemplate => core.v1_put_template(&r, false),
        Operation::UpdateTemplate => core.v1_put_template(&r, true),
        Operation::GetTemplate => core.v1_get_template(&r),
        Operation::DeleteTemplate => core.delete_template(Api::V1, r.region(), r.s("TemplateName")),
        Operation::ListTemplates => core.v1_list_templates(&r),
        Operation::TestRenderTemplate => core.v1_test_render(&r),
        Operation::GetSendQuota => Ok(core.v1_send_quota(&r)),
        Operation::GetSendStatistics => Ok(core.v1_send_statistics(&r)),
        Operation::GetAccountSendingEnabled => Ok(core.v1_sending_enabled(&r)),
        Operation::UpdateAccountSendingEnabled => {
            Ok(core.set_sending(r.region(), r.flag("Enabled").unwrap_or(false)))
        }
        _ => identities(core, op, &r),
    }
}

fn identities(core: &mut Core, op: Operation, r: &In<'_>) -> Result<Value, ApiError> {
    match op {
        Operation::VerifyEmailIdentity | Operation::VerifyEmailAddress => {
            core.v1_verify_email(r, "EmailAddress")
        }
        Operation::VerifyDomainIdentity => core.v1_verify_domain(r),
        Operation::VerifyDomainDkim => core.v1_verify_dkim(r),
        Operation::DeleteIdentity => core.v1_delete_identity(r, "Identity"),
        Operation::DeleteVerifiedEmailAddress => core.v1_delete_identity(r, "EmailAddress"),
        Operation::ListIdentities => core.v1_list_identities(r),
        Operation::ListVerifiedEmailAddresses => Ok(core.v1_list_verified(r)),
        Operation::GetIdentityVerificationAttributes => Ok(core.v1_verification_attributes(r)),
        Operation::GetIdentityDkimAttributes => Ok(core.v1_dkim_attributes(r)),
        Operation::SetIdentityDkimEnabled => core.v1_set_dkim(r),
        Operation::GetIdentityNotificationAttributes => Ok(core.v1_notification_attributes(r)),
        Operation::SetIdentityNotificationTopic => core.v1_set_topic(r),
        Operation::SetIdentityFeedbackForwardingEnabled => core.v1_set_forwarding(r),
        Operation::SetIdentityHeadersInNotificationsEnabled => core.v1_set_headers_in(r),
        Operation::GetIdentityMailFromDomainAttributes => Ok(core.v1_mail_from_attributes(r)),
        Operation::SetIdentityMailFromDomain => core.v1_set_mail_from(r),
        Operation::PutIdentityPolicy => core.v1_put_policy(r),
        Operation::DeleteIdentityPolicy => core.v1_delete_policy(r),
        Operation::GetIdentityPolicies => core.v1_get_policies(r),
        Operation::ListIdentityPolicies => core.v1_list_policies(r),
        _ => sets(core, op, r),
    }
}

fn sets(core: &mut Core, op: Operation, r: &In<'_>) -> Result<Value, ApiError> {
    let enabled = json!(r.flag("Enabled").unwrap_or(false));
    match op {
        Operation::CreateConfigurationSet => core.v1_create_set(r),
        Operation::DescribeConfigurationSet => core.v1_describe_set(r),
        Operation::ListConfigurationSets => core.v1_list_sets(r),
        Operation::DeleteConfigurationSet => {
            core.remove_set(Api::V1, r.region(), r.s("ConfigurationSetName"))?;
            Ok(json!({}))
        }
        Operation::CreateConfigurationSetEventDestination => core.v1_put_destination(r, false),
        Operation::UpdateConfigurationSetEventDestination => core.v1_put_destination(r, true),
        Operation::DeleteConfigurationSetEventDestination => {
            let (set, name) = (r.s("ConfigurationSetName"), r.s("EventDestinationName"));
            core.remove_destination(Api::V1, r.region(), set, name)?;
            Ok(json!({}))
        }
        Operation::CreateConfigurationSetTrackingOptions => core.v1_tracking(r, "create"),
        Operation::UpdateConfigurationSetTrackingOptions => core.v1_tracking(r, "update"),
        Operation::DeleteConfigurationSetTrackingOptions => core.v1_tracking(r, "delete"),
        Operation::PutConfigurationSetDeliveryOptions => {
            let policy = r
                .pointer("/DeliveryOptions/TlsPolicy")
                .and_then(|v| v.as_str())
                .unwrap_or("Optional");
            core.v1_set_option(r, ("DeliveryOptions", "TlsPolicy"), json!(v2_word(policy)))
        }
        Operation::UpdateConfigurationSetSendingEnabled => {
            core.v1_set_option(r, ("SendingOptions", "SendingEnabled"), enabled)
        }
        Operation::UpdateConfigurationSetReputationMetricsEnabled => core.v1_set_option(
            r,
            ("ReputationOptions", "ReputationMetricsEnabled"),
            enabled,
        ),
        _ => Err(not_built()),
    }
}
