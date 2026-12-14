//! v2 (`sesv2`, 2019-09-27, REST JSON): which operations are built, and the code each runs. Dedicated IPs, the deliverability
//! dashboard, Virtual Deliverability Manager, export and import jobs, tenants, multi-region endpoints, reputation entities and
//! custom verification emails are not built.

use aws_model_sesv2::Operation;
use aws_wire::ApiError;
use aws_wire::input::In;
use aws_wire::service::Call;
use serde_json::{Value, json};

use crate::api::Api;
use crate::core::Core;
use crate::errors::not_built;

/// Whether doze-cloud serves `op`.
pub(crate) const fn built(op: Operation) -> bool {
    use Operation as O;
    sending_built(op)
        || identities_built(op)
        || configuration_sets_built(op)
        || recipients_built(op)
        || matches!(
            op,
            O::TagResource | O::UntagResource | O::ListTagsForResource
        )
}

/// Sending, templates and the account's sending settings.
const fn sending_built(op: Operation) -> bool {
    use Operation as O;
    matches!(
        op,
        O::SendEmail
            | O::SendBulkEmail
            | O::CreateEmailTemplate
            | O::GetEmailTemplate
            | O::UpdateEmailTemplate
            | O::DeleteEmailTemplate
            | O::ListEmailTemplates
            | O::TestRenderEmailTemplate
            | O::GetAccount
            | O::PutAccountDetails
            | O::PutAccountSendingAttributes
            | O::PutAccountSuppressionAttributes
    )
}

/// Identities and their policies.
const fn identities_built(op: Operation) -> bool {
    use Operation as O;
    matches!(
        op,
        O::CreateEmailIdentity
            | O::GetEmailIdentity
            | O::ListEmailIdentities
            | O::DeleteEmailIdentity
            | O::PutEmailIdentityDkimAttributes
            | O::PutEmailIdentityDkimSigningAttributes
            | O::PutEmailIdentityFeedbackAttributes
            | O::PutEmailIdentityMailFromAttributes
            | O::PutEmailIdentityConfigurationSetAttributes
            | O::CreateEmailIdentityPolicy
            | O::UpdateEmailIdentityPolicy
            | O::DeleteEmailIdentityPolicy
            | O::GetEmailIdentityPolicies
    )
}

/// Configuration sets and their event destinations.
const fn configuration_sets_built(op: Operation) -> bool {
    use Operation as O;
    matches!(
        op,
        O::CreateConfigurationSet
            | O::GetConfigurationSet
            | O::ListConfigurationSets
            | O::DeleteConfigurationSet
            | O::UpdateConfigurationSet
            | O::PutConfigurationSetDeliveryOptions
            | O::PutConfigurationSetReputationOptions
            | O::PutConfigurationSetSendingOptions
            | O::PutConfigurationSetSuppressionOptions
            | O::PutConfigurationSetTrackingOptions
            | O::CreateConfigurationSetEventDestination
            | O::GetConfigurationSetEventDestinations
            | O::UpdateConfigurationSetEventDestination
            | O::DeleteConfigurationSetEventDestination
    )
}

/// Who mail goes to: the suppression list, contact lists and contacts.
const fn recipients_built(op: Operation) -> bool {
    use Operation as O;
    matches!(
        op,
        O::PutSuppressedDestination
            | O::GetSuppressedDestination
            | O::DeleteSuppressedDestination
            | O::ListSuppressedDestinations
            | O::CreateContactList
            | O::GetContactList
            | O::ListContactLists
            | O::UpdateContactList
            | O::DeleteContactList
            | O::CreateContact
            | O::GetContact
            | O::ListContacts
            | O::UpdateContact
            | O::DeleteContact
    )
}

/// Runs a v2 call.
pub(crate) fn dispatch(core: &mut Core, call: &Call) -> Result<Value, ApiError> {
    let Some(op) = Operation::from_index(call.op).filter(|op| built(*op)) else {
        return Err(not_built());
    };
    let r = In::of(&aws_model_sesv2::tables::TABLES, call);
    match op {
        Operation::SendEmail => core.v2_send_email(&r),
        Operation::SendBulkEmail => core.v2_send_bulk(&r),
        Operation::CreateEmailTemplate => core.v2_put_template(&r, false),
        Operation::UpdateEmailTemplate => core.v2_put_template(&r, true),
        Operation::GetEmailTemplate => core.v2_get_template(&r),
        Operation::DeleteEmailTemplate => {
            core.delete_template(Api::V2, r.region(), r.s("TemplateName"))
        }
        Operation::ListEmailTemplates => core.v2_list_templates(&r),
        Operation::TestRenderEmailTemplate => core.v2_test_render(&r),
        Operation::GetAccount => Ok(core.v2_get_account(&r)),
        Operation::PutAccountDetails => Ok(core.v2_put_details(&r)),
        Operation::PutAccountSendingAttributes => {
            Ok(core.set_sending(r.region(), r.flag("SendingEnabled").unwrap_or(true)))
        }
        Operation::PutAccountSuppressionAttributes => Ok(core.v2_put_suppression(&r)),
        Operation::PutSuppressedDestination => core.v2_put_suppressed(&r),
        Operation::GetSuppressedDestination => core.v2_get_suppressed(&r),
        Operation::DeleteSuppressedDestination => core.v2_delete_suppressed(&r),
        Operation::ListSuppressedDestinations => core.v2_list_suppressed(&r),
        Operation::TagResource => core.v2_tag(&r),
        Operation::UntagResource => core.v2_untag(&r),
        Operation::ListTagsForResource => core.v2_list_tags(&r),
        _ => identities(core, op, &r),
    }
}

fn identities(core: &mut Core, op: Operation, r: &In<'_>) -> Result<Value, ApiError> {
    match op {
        Operation::CreateEmailIdentity => core.v2_create_identity(r),
        Operation::GetEmailIdentity => core.v2_get_identity(r),
        Operation::ListEmailIdentities => core.v2_list_identities(r),
        Operation::DeleteEmailIdentity => core.v2_delete_identity(r),
        Operation::PutEmailIdentityDkimAttributes => core.v2_put_dkim(r),
        Operation::PutEmailIdentityDkimSigningAttributes => core.v2_put_dkim_signing(r),
        Operation::PutEmailIdentityFeedbackAttributes => core.v2_put_feedback(r),
        Operation::PutEmailIdentityMailFromAttributes => core.v2_put_mail_from(r),
        Operation::PutEmailIdentityConfigurationSetAttributes => core.v2_put_identity_set(r),
        Operation::CreateEmailIdentityPolicy => core.v2_put_policy(r, true),
        Operation::UpdateEmailIdentityPolicy => core.v2_put_policy(r, false),
        Operation::DeleteEmailIdentityPolicy => core.v2_delete_policy(r),
        Operation::GetEmailIdentityPolicies => core.v2_get_policies(r),
        Operation::CreateContactList => core.v2_create_list(r),
        Operation::GetContactList => core.v2_get_list(r),
        Operation::ListContactLists => core.v2_list_lists(r),
        Operation::UpdateContactList => core.v2_update_list(r),
        Operation::DeleteContactList => core.v2_delete_list(r),
        Operation::CreateContact => core.v2_put_contact(r, true),
        Operation::UpdateContact => core.v2_put_contact(r, false),
        Operation::GetContact => core.v2_get_contact(r),
        Operation::ListContacts => core.v2_list_contacts(r),
        Operation::DeleteContact => core.v2_delete_contact(r),
        _ => sets(core, op, r),
    }
}

fn sets(core: &mut Core, op: Operation, r: &In<'_>) -> Result<Value, ApiError> {
    match op {
        Operation::CreateConfigurationSet => core.v2_create_set(r),
        Operation::GetConfigurationSet => core.v2_get_set(r),
        Operation::ListConfigurationSets => core.v2_list_sets(r),
        Operation::DeleteConfigurationSet => {
            core.remove_set(Api::V2, r.region(), r.s("ConfigurationSetName"))?;
            Ok(json!({}))
        }
        Operation::UpdateConfigurationSet => core.v2_put_options(r, ""),
        Operation::PutConfigurationSetDeliveryOptions => core.v2_put_options(r, "DeliveryOptions"),
        Operation::PutConfigurationSetReputationOptions => {
            core.v2_put_options(r, "ReputationOptions")
        }
        Operation::PutConfigurationSetSendingOptions => core.v2_put_options(r, "SendingOptions"),
        Operation::PutConfigurationSetSuppressionOptions => {
            core.v2_put_options(r, "SuppressionOptions")
        }
        Operation::PutConfigurationSetTrackingOptions => core.v2_put_options(r, "TrackingOptions"),
        Operation::CreateConfigurationSetEventDestination => core.v2_put_destination(r, false),
        Operation::UpdateConfigurationSetEventDestination => core.v2_put_destination(r, true),
        Operation::GetConfigurationSetEventDestinations => core.v2_event_destinations(r),
        Operation::DeleteConfigurationSetEventDestination => {
            let (set, name) = (r.s("ConfigurationSetName"), r.s("EventDestinationName"));
            core.remove_destination(Api::V2, r.region(), set, name)?;
            Ok(json!({}))
        }
        _ => Err(not_built()),
    }
}
