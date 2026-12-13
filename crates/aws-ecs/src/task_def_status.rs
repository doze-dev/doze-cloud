//! A task definition revision's status: `ACTIVE`, `INACTIVE` (deregistered) or `DELETE_IN_PROGRESS` (deleted; AWS removes
//! it later).

aws_core::wire_names! {
    /// A task definition revision's status.
    #[derive(Default)]
    pub(crate) enum TaskDefStatus {
        #[default]
        Active = "ACTIVE",
        Inactive = "INACTIVE",
        DeleteInProgress = "DELETE_IN_PROGRESS",
    }
}
