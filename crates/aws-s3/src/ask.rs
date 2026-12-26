//! What the actor is asked, and a body staged on disk for it.

use aws_wire::service::Call;

use crate::checksum::Done;

/// A body that has been written to disk, summed, flushed and named, waiting for its metadata: the blob's id, its length and its sums.
/// A blob the actor does not keep is removed by whoever handed it over.
pub(crate) struct Staged {
    pub(crate) blob: String,
    pub(crate) len: u64,
    pub(crate) done: Done,
    /// For a copy: the sequence number of the source version it was copied from.
    pub(crate) source: Option<u64>,
}

/// What the actor is asked.
pub(crate) enum Ask {
    /// Is the caller allowed, and is the target there? Asked before a body is read.
    Gate(Call),
    /// Do the operation.
    Call(Call, Option<Staged>),
    /// Check a copy (`CopyObject`, `UploadPartCopy`) and answer what it is to read; the bytes are copied outside the actor and the
    /// copy is then asked as a `Call` with them.
    Plan(Call),
    /// Apply the lifecycle rules of every bucket as of now (the janitor asks; so does a test).
    Sweep,
    /// The bucket's CORS and website configurations (a browser's preflight, an actual request with `Origin`, a page request).
    Configs(String),
    /// The page a website request for a key of a bucket gets.
    Website(String, String),
    /// Read or change a bucket's tags for S3 Control.
    Tags(Box<crate::control::TagsOf>),
    /// From `doze-cloud aws data`: what the buckets hold, or remove some of it.
    Data(Box<aws_actor::DataCall>),
}
