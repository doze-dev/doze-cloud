//! A cluster's status: `ACTIVE`, or `INACTIVE` once deleted (still described, as AWS keeps it a while).

aws_core::wire_names! {
    /// A cluster's status.
    #[derive(Default)]
    pub(crate) enum ClusterStatus {
        #[default]
        Active = "ACTIVE",
        Inactive = "INACTIVE",
    }
}
