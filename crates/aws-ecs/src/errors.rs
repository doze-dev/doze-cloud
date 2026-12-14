//! The refusals ECS words the same way everywhere.

use aws_wire::ApiError;

/// `InvalidParameterException`.
pub(crate) fn invalid(message: impl Into<String>) -> ApiError {
    ApiError::modeled("InvalidParameterException", message)
}

/// `ClientException`: ECS's answer to most requests it cannot act on.
pub(crate) fn client(message: impl Into<String>) -> ApiError {
    ApiError::modeled("ClientException", message)
}

/// (memory) `ClusterNotFoundException`.
pub(crate) fn no_cluster() -> ApiError {
    ApiError::modeled("ClusterNotFoundException", "Cluster not found.")
}

/// The error an operation refused by name gives if it is reached anyway.
pub(crate) fn not_built() -> ApiError {
    ApiError::new(
        501,
        "NotImplemented",
        "This operation is not built in doze-cloud.",
    )
}
