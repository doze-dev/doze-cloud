//! Where a task or one of its containers is in its life, as `lastStatus` and `desiredStatus` say it: a task goes
//! `PROVISIONING`, `PENDING`, `RUNNING`, `DEPROVISIONING`, `STOPPED`; a container `PENDING`, `RUNNING`, `STOPPED`; a task is
//! desired `RUNNING` or `STOPPED`.

aws_core::wire_names! {
    /// A task's or a container's status.
    #[derive(Default)]
    pub(crate) enum TaskStatus {
        #[default]
        Provisioning = "PROVISIONING",
        Pending = "PENDING",
        Running = "RUNNING",
        Deprovisioning = "DEPROVISIONING",
        Stopped = "STOPPED",
    }
}
