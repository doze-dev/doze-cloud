//! How an operation on a stack stands, as its own events say it (`OperationStatus`): under way, done as asked, or not (it failed,
//! or rolled back when it was not itself a rollback).

aws_core::wire_names! {
    /// An operation's status.
    #[derive(Default)]
    pub(crate) enum OperationStatus {
        #[default]
        InProgress = "IN_PROGRESS",
        Succeeded = "SUCCEEDED",
        Failed = "FAILED",
    }
}
