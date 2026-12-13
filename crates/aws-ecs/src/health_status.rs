//! A task's or a container's `healthStatus`: `UNKNOWN` until a check has answered (or when there is none), then `HEALTHY` or
//! `UNHEALTHY`.

aws_core::wire_names! {
    /// A task's or a container's health.
    #[derive(Default)]
    pub(crate) enum HealthStatus {
        #[default]
        Unknown = "UNKNOWN",
        Healthy = "HEALTHY",
        Unhealthy = "UNHEALTHY",
    }
}
