//! A resource's `StackResourceDriftStatus`: `IN_SYNC`, `MODIFIED`, `DELETED`, or `UNKNOWN` when it could not be read.

aws_core::wire_names! {
    /// A resource's drift status.
    #[derive(Default)]
    pub(crate) enum ResourceDriftStatus {
        #[default]
        Unknown = "UNKNOWN",
        InSync = "IN_SYNC",
        Modified = "MODIFIED",
        Deleted = "DELETED",
    }
}
