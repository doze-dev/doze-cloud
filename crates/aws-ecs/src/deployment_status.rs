//! A service deployment's status: the newest is `PRIMARY`; an older one is `ACTIVE` until its tasks are replaced, then
//! `INACTIVE`.

aws_core::wire_names! {
    /// A deployment's status.
    #[derive(Default)]
    pub(crate) enum DeploymentStatus {
        #[default]
        Primary = "PRIMARY",
        Active = "ACTIVE",
        Inactive = "INACTIVE",
    }
}
