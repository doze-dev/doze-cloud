//! An event's `DetailedStatus`: `CONFIGURATION_COMPLETE` while a resource (or the stack) waits for eventual consistency.

aws_core::wire_names! {
    /// An event's detailed status.
    pub(crate) enum DetailedStatus {
        ConfigurationComplete = "CONFIGURATION_COMPLETE",
    }
}
