//! A change set's `ExecutionStatus`: `AVAILABLE` to execute, `UNAVAILABLE` (it changes nothing), `OBSOLETE` (another of the
//! stack's was executed), then `EXECUTE_IN_PROGRESS` and `EXECUTE_COMPLETE` or `EXECUTE_FAILED`.

aws_core::wire_names! {
    /// A change set's execution status.
    #[derive(Default)]
    pub(crate) enum ExecutionStatus {
        #[default]
        Available = "AVAILABLE",
        Unavailable = "UNAVAILABLE",
        Obsolete = "OBSOLETE",
        ExecuteInProgress = "EXECUTE_IN_PROGRESS",
        ExecuteComplete = "EXECUTE_COMPLETE",
        ExecuteFailed = "EXECUTE_FAILED",
    }
}
