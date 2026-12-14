//! Which of the two APIs a call came through: they share one store and differ in names and errors.

/// Which of the two APIs a call came through: they share one store and differ in names and errors.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Api {
    /// `email` (2010-12-01), awsQuery.
    V1,
    /// `sesv2` (2019-09-27), REST JSON.
    V2,
}
