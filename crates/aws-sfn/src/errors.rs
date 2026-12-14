//! The errors handlers word the same way. The messages are AWS's where recorded (`Execution Does Not Exist: '<arn>'`,
//! `State Machine Does Not Exist: '<arn>'`, `Invalid Role Arn: '<arn>'`); the others follow the same pattern from memory.

use aws_wire::ApiError;

pub(crate) fn no_machine(arn: &str) -> ApiError {
    ApiError::modeled(
        "StateMachineDoesNotExist",
        format!("State Machine Does Not Exist: '{arn}'"),
    )
}

pub(crate) fn no_execution(arn: &str) -> ApiError {
    ApiError::modeled(
        "ExecutionDoesNotExist",
        format!("Execution Does Not Exist: '{arn}'"),
    )
}

pub(crate) fn no_activity(arn: &str) -> ApiError {
    ApiError::modeled(
        "ActivityDoesNotExist",
        format!("Activity Does Not Exist: '{arn}'"),
    )
}

pub(crate) fn invalid_arn(what: &str, arn: &str) -> ApiError {
    ApiError::modeled("InvalidArn", format!("Invalid {what}: '{arn}'"))
}

pub(crate) fn not_found(message: impl Into<String>) -> ApiError {
    ApiError::modeled("ResourceNotFound", message)
}

pub(crate) fn invalid(message: impl Into<String>) -> ApiError {
    ApiError::modeled("ValidationException", message)
}

pub(crate) fn conflict(message: impl Into<String>) -> ApiError {
    ApiError::modeled("ConflictException", message)
}

pub(crate) fn invalid_definition(message: impl Into<String>) -> ApiError {
    ApiError::modeled("InvalidDefinition", message)
}

/// The error an operation that is refused by name gives if it is reached anyway.
pub(crate) fn not_built() -> ApiError {
    ApiError::new(
        501,
        "NotImplemented",
        "This operation is not built in doze-cloud.",
    )
}
