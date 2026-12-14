//! The refusals CloudWatch words the same way everywhere.

use aws_wire::ApiError;

/// `InvalidParameterValue`, the code CloudWatch uses for most bad values.
pub(crate) fn bad_value(message: impl Into<String>) -> ApiError {
    ApiError::modeled("InvalidParameterValueException", message)
}

/// `ValidationException` (the Query code is `ValidationError`).
pub(crate) fn validation(message: impl Into<String>) -> ApiError {
    ApiError::modeled("ValidationException", message)
}
