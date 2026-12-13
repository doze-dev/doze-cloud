//! A drift detection's `DetectionStatus`: `DETECTION_IN_PROGRESS`, then `DETECTION_COMPLETE`, or `DETECTION_FAILED` when a
//! resource could not be read.

aws_core::wire_names! {
    /// A drift detection's status.
    #[derive(Default)]
    pub(crate) enum DetectionStatus {
        #[default]
        InProgress = "DETECTION_IN_PROGRESS",
        Complete = "DETECTION_COMPLETE",
        Failed = "DETECTION_FAILED",
    }
}
