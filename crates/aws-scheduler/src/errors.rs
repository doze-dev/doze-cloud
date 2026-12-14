//! The errors every Scheduler handler words the same way. No Scheduler error has been recorded yet: every sentence here is from memory of AWS's answers and marked so.

use aws_wire::ApiError;

/// `ResourceNotFoundException`.
pub(crate) fn not_found(message: impl Into<String>) -> ApiError {
    ApiError::modeled("ResourceNotFoundException", message)
}

/// (memory)
pub(crate) fn no_schedule(name: &str) -> ApiError {
    not_found(format!("Schedule {name} does not exist."))
}

/// (memory)
pub(crate) fn no_group(name: &str) -> ApiError {
    not_found(format!("Schedule group {name} does not exist."))
}

/// `ConflictException`.
pub(crate) fn conflict(message: impl Into<String>) -> ApiError {
    ApiError::modeled("ConflictException", message)
}

/// `ValidationException`.
pub(crate) fn invalid(message: impl Into<String>) -> ApiError {
    ApiError::modeled("ValidationException", message)
}

/// The error an operation that is refused by name gives if it is reached anyway.
pub(crate) fn not_built() -> ApiError {
    ApiError::new(
        501,
        "NotImplemented",
        "This operation is not built in doze-cloud.",
    )
}
