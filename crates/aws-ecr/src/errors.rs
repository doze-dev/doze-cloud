//! The refusals ECR words the same way everywhere.

use aws_wire::ApiError;

/// `InvalidParameterException`.
pub(crate) fn invalid(message: impl Into<String>) -> ApiError {
    ApiError::modeled("InvalidParameterException", message)
}

/// (memory) `RepositoryNotFoundException`.
pub(crate) fn no_repo(name: &str, account: &str) -> ApiError {
    ApiError::modeled(
        "RepositoryNotFoundException",
        format!(
            "The repository with name '{name}' does not exist in the registry with id '{account}'"
        ),
    )
}

/// The error an operation refused by name gives if it is reached anyway.
pub(crate) fn not_built() -> ApiError {
    ApiError::new(
        501,
        "NotImplemented",
        "This operation is not built in doze-cloud.",
    )
}
