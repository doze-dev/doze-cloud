//! Why a task stopped, as `stopCode` says it: it failed to start, an essential container exited, a person or the service
//! scheduler stopped it, or doze-cloud's engine went away under it (`TerminationNotice`).

aws_core::wire_names! {
    /// A task's stop code.
    pub(crate) enum StopCode {
        TaskFailedToStart = "TaskFailedToStart",
        EssentialContainerExited = "EssentialContainerExited",
        UserInitiated = "UserInitiated",
        ServiceSchedulerInitiated = "ServiceSchedulerInitiated",
        TerminationNotice = "TerminationNotice",
    }
}
