//! Small things several handlers share.

/// A version 4 UUID.
pub(crate) fn uuid() -> Result<String, aws_seal::random::NoRandomness> {
    aws_seal::random::uuid_v4()
}
