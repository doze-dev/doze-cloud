//! A service's status: `ACTIVE`, `DRAINING` (being deleted: its tasks stop) or `INACTIVE` (deleted).

aws_core::wire_names! {
    /// A service's status.
    #[derive(Default)]
    pub(crate) enum ServiceStatus {
        #[default]
        Active = "ACTIVE",
        Draining = "DRAINING",
        Inactive = "INACTIVE",
    }
}
