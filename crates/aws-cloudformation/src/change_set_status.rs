//! A change set's `Status`: `CREATE_COMPLETE` once its changes are worked out, or `FAILED` (with a reason) when there are none.

aws_core::wire_names! {
    /// A change set's status.
    #[derive(Default)]
    pub(crate) enum ChangeSetStatus {
        #[default]
        CreateComplete = "CREATE_COMPLETE",
        Failed = "FAILED",
    }
}
