//! A deployment's `rolloutState`: `IN_PROGRESS` until its tasks run, then `COMPLETED` (`FAILED` is AWS's word for a
//! deployment the circuit breaker stopped).

aws_core::wire_names! {
    /// A deployment's rollout state.
    #[derive(Default)]
    pub(crate) enum RolloutState {
        #[default]
        InProgress = "IN_PROGRESS",
        Completed = "COMPLETED",
        Failed = "FAILED",
    }
}
