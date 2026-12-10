//! What `docs/aws/compatibility-notes.toml` says about held operations, embedded at build time (`build.rs`): the operations that stay
//! refused by name, and the overrides for names the verb rule reads wrongly.

include!(concat!(env!("OUT_DIR"), "/held_notes.rs"));

/// Whether the notes keep `op` of `api` refused by name (its answer is data an app acts on: an empty 200 would mislead).
pub(crate) fn refused(api: &str, op: &str) -> bool {
    REFUSE.binary_search(&(api, op)).is_ok()
}

/// The kind the notes give `op` of `api`, for a name the verb rule reads wrongly.
pub(super) fn kind_of(api: &str, op: &str) -> Option<&'static str> {
    HELD_AS
        .iter()
        .find(|(a, o, _)| *a == api && *o == op)
        .map(|(_, _, k)| *k)
}

/// The member whose value keys what `op` of `api` stores, when the rule picks the wrong one.
pub(super) fn key_of(api: &str, op: &str) -> Option<&'static str> {
    HELD_KEY
        .iter()
        .find(|(a, o, _)| *a == api && *o == op)
        .map(|(_, _, k)| *k)
}

/// The status and code a read of a missing resource answers, where the model names no error for it.
pub(super) fn missing_of(api: &str, op: &str) -> Option<(u16, &'static str)> {
    let (_, _, error) = HELD_MISSING
        .iter()
        .find(|(a, o, _)| *a == api && *o == op)?;
    let (status, code) = error.split_once(' ')?;
    Some((status.parse().ok()?, code))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_notes_are_read() {
        assert!(refused("S3", "SelectObjectContent"));
        assert!(refused("CloudWatch", "GetMetricWidgetImage"));
        assert!(!refused("SSM", "CreateMaintenanceWindow"));
        assert_eq!(
            missing_of("S3", "GetBucketMetadataConfiguration"),
            Some((404, "MetadataConfigurationNotFound"))
        );
        assert_eq!(key_of("SSM", "CreateAssociation"), Some("AssociationId"));
        let mut sorted = REFUSE.to_vec();
        sorted.sort_unstable();
        assert_eq!(sorted, REFUSE, "the table is searched by halves");
    }
}
