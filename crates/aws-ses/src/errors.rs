//! The errors both APIs word their own way.

use aws_wire::ApiError;

use crate::api::Api;

/// v2's `BadRequestException`; v1 answers the same mistakes as `InvalidParameterValue`.
pub(crate) fn invalid(api: Api, message: impl Into<String>) -> ApiError {
    match api {
        Api::V2 => ApiError::modeled("BadRequestException", message),
        Api::V1 => ApiError::new(400, "InvalidParameterValue", message),
    }
}

/// Something named that is not there: v2's `NotFoundException`, or the v1 shape given.
pub(crate) fn not_found(api: Api, v1: &'static str, message: impl Into<String>) -> ApiError {
    match api {
        Api::V2 => ApiError::modeled("NotFoundException", message),
        Api::V1 => v1_error(v1, message),
    }
}

/// A name already taken: v2's `AlreadyExistsException`, or the v1 shape given.
pub(crate) fn exists(api: Api, v1: &'static str, message: impl Into<String>) -> ApiError {
    match api {
        Api::V2 => ApiError::modeled("AlreadyExistsException", message),
        Api::V1 => v1_error(v1, message),
    }
}

/// `MessageRejected`, the same in both APIs.
pub(crate) fn rejected(message: impl Into<String>) -> ApiError {
    ApiError::modeled("MessageRejected", message)
}

/// The error an operation that is refused by name gives if it is reached anyway.
pub(crate) fn not_built() -> ApiError {
    ApiError::new(
        501,
        "NotImplemented",
        "This operation is not built in doze-cloud.",
    )
}

/// A v1 error: a shape of the model when the name is one (`...Exception`), else a code AWS sends with no shape of its own.
pub(crate) fn v1_error(code: &'static str, message: impl Into<String>) -> ApiError {
    if code.ends_with("Exception") || code == "MessageRejected" {
        ApiError::modeled(code, message)
    } else {
        ApiError::new(400, code, message)
    }
}
