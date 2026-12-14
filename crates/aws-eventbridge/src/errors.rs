//! The refusals every EventBridge handler words the same way.

use aws_wire::ApiError;

/// `ResourceNotFoundException`.
pub(crate) fn not_found(message: impl Into<String>) -> ApiError {
    ApiError::modeled("ResourceNotFoundException", message)
}

pub(crate) fn no_bus(name: &str) -> ApiError {
    not_found(format!("Event bus {name} does not exist."))
}

pub(crate) fn no_rule(bus: &str, name: &str) -> ApiError {
    not_found(format!("Rule {name} does not exist on EventBus {bus}."))
}

pub(crate) fn exists(message: impl Into<String>) -> ApiError {
    ApiError::modeled("ResourceAlreadyExistsException", message)
}

pub(crate) fn invalid(message: impl Into<String>) -> ApiError {
    ApiError::modeled("ValidationException", message)
}

pub(crate) fn invalid_pattern(message: impl Into<String>) -> ApiError {
    ApiError::modeled("InvalidEventPatternException", message)
}

pub(crate) fn limit(message: impl Into<String>) -> ApiError {
    ApiError::modeled("LimitExceededException", message)
}

/// The error an operation that is refused by name gives if it is reached anyway.
pub(crate) fn not_built() -> ApiError {
    ApiError::new(
        501,
        "NotImplemented",
        "This operation is not built in doze-cloud.",
    )
}
