//! A stack's `StackDriftStatus` as a finished detection found it: `DRIFTED`, `IN_SYNC`, or `UNKNOWN` when a resource could not
//! be read; `NOT_CHECKED` before any detection finished.

aws_core::wire_names! {
    /// A stack's drift status.
    pub(crate) enum StackDriftStatus {
        Drifted = "DRIFTED",
        InSync = "IN_SYNC",
        Unknown = "UNKNOWN",
        /// No detection has finished: shown, never kept.
        NotChecked = "NOT_CHECKED",
    }
}
