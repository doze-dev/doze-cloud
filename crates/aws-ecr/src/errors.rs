//! The refusals ECR words the same way everywhere.

use aws_wire::ApiError;

use crate::core::Pushed;

/// `LayersNotFoundException` for a manifest that names blobs its repository does not have.
pub(crate) fn no_layers(p: &Pushed, missing: &[String]) -> ApiError {
    ApiError::modeled(
        "LayersNotFoundException",
        format!(
            "Layers with digests '[{}]' required for pushing image into repository with name '{}' in the registry with id '{}' do not exist",
            missing.join(", "),
            p.repo,
            p.account
        ),
    )
}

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

/// `InvalidParameterException` in the words ECR gives nearly all of them: the parameter, and what it failed.
pub(crate) fn constraint(at: &str, must: &str) -> ApiError {
    invalid(format!(
        "Invalid parameter at '{at}' failed to satisfy constraint: '{must}'"
    ))
}
