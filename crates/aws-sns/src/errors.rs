//! The errors every SNS handler words the same way.

use aws_wire::ApiError;

/// `Invalid parameter: <what>`.
pub(crate) fn invalid(what: impl AsRef<str>) -> ApiError {
    ApiError::modeled(
        "InvalidParameterException",
        format!("Invalid parameter: {}", what.as_ref()),
    )
}

/// `Invalid parameter: <name> Reason: <reason>`.
pub(crate) fn invalid_because(name: &str, reason: impl AsRef<str>) -> ApiError {
    invalid(format!("{name} Reason: {}", reason.as_ref()))
}

pub(crate) fn not_found(message: &str) -> ApiError {
    ApiError::modeled("NotFoundException", message)
}

/// The words AWS gave for a topic that is not there (recorded 2026-11-09).
pub(crate) fn no_topic() -> ApiError {
    not_found("Topic does not exist")
}

pub(crate) fn no_subscription() -> ApiError {
    // (memory)
    not_found("Subscription does not exist")
}

pub(crate) fn no_resource() -> ApiError {
    // (memory)
    ApiError::modeled("ResourceNotFoundException", "Resource does not exist")
}

/// A refusal of an attribute check as `SetTopicAttributes` and `SetSubscriptionAttributes` word it: the attribute names itself, with
/// no `Attributes Reason:` before it (recorded 2026-11-15: `Invalid parameter: FilterPolicy: ...`, `Invalid parameter:
/// MaximumMessageSize: ...`, `Invalid parameter: DeliveryPolicy: ...`), where `CreateTopic` and `Subscribe` say `Invalid parameter:
/// Attributes Reason: FilterPolicy: ...` (recorded 2026-11-09).
pub(crate) fn as_set(mut e: ApiError) -> ApiError {
    if let Some(rest) = e
        .message
        .strip_prefix("Invalid parameter: Attributes Reason: ")
    {
        e.message = format!("Invalid parameter: {rest}");
    }
    e
}
