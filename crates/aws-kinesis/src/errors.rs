//! The refusals Kinesis words the same way everywhere.

use aws_wire::ApiError;

/// The refusals Kinesis words the same way everywhere.
pub(crate) fn invalid(message: impl Into<String>) -> ApiError {
    ApiError::modeled("InvalidArgumentException", message)
}
