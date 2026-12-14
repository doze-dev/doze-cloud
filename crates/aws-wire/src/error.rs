//! A failure as a service states it.

use std::borrow::Cow;

/// Who is at fault.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fault {
    /// The caller sent something wrong (a 4xx).
    Sender,
    /// The service failed (a 5xx).
    Receiver,
}

/// An error answer: the code a client branches on, and the words a person reads.
///
/// A service names an error by the *shape* the model gives it (`QueueDoesNotExist`); the protocol layer finds that shape in the
/// model's tables to learn the wire code, status and fault, so those are written down once, in the model, and not again in each
/// service. An error the model does not carry (an authentication failure, say) states its own.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ApiError {
    /// The error shape's name, for a modelled error.
    pub shape: Option<Cow<'static, str>>,
    /// The code on the wire.
    pub code: Cow<'static, str>,
    /// The HTTP status.
    pub status: u16,
    /// Who is at fault.
    pub fault: Fault,
    /// The message a person reads.
    pub message: String,
    /// Further fields some protocols carry (S3's error bodies).
    pub extra: Vec<(String, String)>,
    /// Further members of an awsJson error body, as raw JSON values (DynamoDB's `CancellationReasons`, a failed condition's `Item`).
    pub body: Option<Box<BodyFields>>,
    /// The service a call between services named when that service is not running: set only by the bus (`aws_peers`), read
    /// through it, and never written on the wire. Boxed, so an error stays one pointer larger than before, not two.
    pub absent: Option<Box<Absent>>,
}

/// The service a call named that was not running (see [`ApiError::absent`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Absent {
    pub service: String,
}

impl ApiError {
    /// A modelled error: `shape` names it in the model, which says its code, status and fault.
    #[must_use]
    pub fn modeled(shape: &'static str, message: impl Into<String>) -> Self {
        Self {
            shape: Some(Cow::Borrowed(shape)),
            code: Cow::Borrowed(shape),
            status: 400,
            fault: Fault::Sender,
            message: message.into(),
            extra: Vec::new(),
            body: None,
            absent: None,
        }
    }

    /// An error the model does not carry, stated in full.
    #[must_use]
    pub fn new(
        status: u16,
        code: impl Into<Cow<'static, str>>,
        message: impl Into<String>,
    ) -> Self {
        Self {
            shape: None,
            code: code.into(),
            status,
            fault: if status >= 500 {
                Fault::Receiver
            } else {
                Fault::Sender
            },
            message: message.into(),
            extra: Vec::new(),
            body: None,
            absent: None,
        }
    }

    /// The service itself failed.
    #[must_use]
    pub fn internal(message: impl Into<String>) -> Self {
        Self::new(500, "InternalFailure", message)
    }

    /// Adds a member to an awsJson error body: `value` is JSON text and is written as it stands.
    #[must_use]
    pub fn with_body(mut self, name: impl Into<String>, value: impl Into<String>) -> Self {
        self.body
            .get_or_insert_with(Box::default)
            .0
            .push((name.into(), value.into()));
        self
    }

    /// Adds a field.
    #[must_use]
    pub fn with(mut self, name: impl Into<String>, value: impl Into<String>) -> Self {
        self.extra.push((name.into(), value.into()));
        self
    }

    /// Says that what was not found in the Region the request was signed for (`asked`) is in other Regions of this stack: doze keeps
    /// each Region apart, and the usual cause is a client whose Region is not the one the resource was declared in. The code, the
    /// status and the shape are unchanged.
    /// Whether trying again later may succeed: a fault of the service, or throttling and limits, pass; anything the receiver
    /// refused as wrong will not. The rule delivery with retries (EventBridge targets, Scheduler) goes by.
    #[must_use]
    pub fn may_pass(&self) -> bool {
        self.status >= 500 || self.code.contains("Throttl") || self.code.contains("Limit")
    }

    pub fn note_other_regions(&mut self, what: &str, name: &str, found: &[String], asked: &str) {
        let regions = found.join(", ");
        let stop = if self.message.ends_with('.') { "" } else { "." };
        self.message = format!(
            "{}{stop} A {what} named \"{name}\" exists in {regions}; this client asked for {asked} (set `region` on the aws block or the client's region)",
            self.message
        );
    }
}

/// No randomness for an id or a key: the service failed, and nothing was made.
impl From<aws_seal::random::NoRandomness> for ApiError {
    fn from(e: aws_seal::random::NoRandomness) -> Self {
        Self::internal(e.to_string())
    }
}

/// The extra members of an awsJson error body, each a name and JSON text. Boxed in [`ApiError`] so the error stays small.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BodyFields(pub Vec<(String, String)>);

#[cfg(test)]
mod tests {
    use super::ApiError;

    #[test]
    fn a_fault_or_throttling_may_pass_and_a_refusal_will_not() {
        assert!(ApiError::internal("boom").may_pass());
        assert!(ApiError::new(400, "ThrottlingException", "slow down").may_pass());
        assert!(!ApiError::new(429, "TooManyRequestsException", "x").may_pass());
        assert!(ApiError::new(400, "LimitExceededException", "too many").may_pass());
        assert!(!ApiError::modeled("ResourceNotFoundException", "gone").may_pass());
        assert!(!ApiError::new(403, "AccessDeniedException", "no").may_pass());
    }
}
