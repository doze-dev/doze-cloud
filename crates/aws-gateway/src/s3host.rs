//! S3 addressing: which bucket a request is for when it is named in the host (`bucket.s3.amazonaws.com`) and not in the path.
//!
//! An SDK given an endpoint that is a name puts the bucket straight in front of it (`photos.localhost:4566`), so what comes before
//! one of the server's own names is a bucket too. Under a name the server does not know, the bucket cannot be told from the host:
//! such a request would be read as another operation (a listing as `ListBuckets`), and is refused instead of answered wrongly.

use aws_wire::ApiError;
use http::header;
use http::request::Parts;

/// The path to route (the bucket put back in front of a virtual-host path) and the host without its bucket label.
/// `names` are the names the server is reached by.
pub(crate) fn target(names: &[String], parts: &Parts) -> (String, String) {
    let host = parts
        .headers
        .get(header::HOST)
        .and_then(|h| h.to_str().ok())
        .unwrap_or("localhost");
    let path = parts.uri.path();
    match bucket_of_host(names, host) {
        Some((bucket, rest)) => {
            let trimmed = path.trim_start_matches('/');
            (format!("/{bucket}/{trimmed}"), rest)
        }
        None => (path.to_owned(), host.to_owned()),
    }
}

/// `bucket.s3.amazonaws.com` or `bucket.s3.us-west-2.amazonaws.com:4566`: the bucket, and the host that remains. A host with no
/// `s3` label after at least one other label, that is not in front of one of `names` (and any IP address), is a path-style host.
fn bucket_of_host(names: &[String], host: &str) -> Option<(String, String)> {
    let name = host.rsplit_once(':').map_or(host, |(n, p)| {
        if p.bytes().all(|b| b.is_ascii_digit()) {
            n
        } else {
            host
        }
    });
    if name.parse::<std::net::IpAddr>().is_ok() || name.starts_with('[') {
        return None;
    }
    let labels: Vec<&str> = name.split('.').collect();
    let at = labels
        .iter()
        .position(|l| *l == "s3" || l.starts_with("s3-"))
        .filter(|at| *at > 0);
    let bucket = match at {
        Some(at) => labels.get(..at)?.join("."),
        None => before_own_name(names, name)?.to_owned(),
    };
    let rest = host.get(bucket.len() + 1..)?.to_owned();
    Some((bucket, rest))
}

/// What is in front of one of the server's own names, unless that is S3's own label (`s3.localhost`).
fn before_own_name<'a>(names: &[String], host: &'a str) -> Option<&'a str> {
    names
        .iter()
        .find_map(|n| host.strip_suffix(n.as_str())?.strip_suffix('.'))
        .filter(|b| !b.is_empty() && *b != "s3" && !b.starts_with("s3.") && !b.starts_with("s3-"))
}

/// Why a request read as `operation` is not that: it lists a bucket and names none, or its `x-id` (which the SDKs send with the
/// operation they mean) says another one. The client put the bucket in a host the server does not know as its own.
pub(crate) fn misread(
    names: &[String],
    operation: &str,
    query: &[(String, String)],
) -> Option<ApiError> {
    const OF_A_BUCKET: [&str; 6] = [
        "list-type",
        "delimiter",
        "marker",
        "max-keys",
        "versions",
        "uploads",
    ];
    let lists =
        operation == "ListBuckets" && query.iter().any(|(k, _)| OF_A_BUCKET.contains(&k.as_str()));
    let meant_another = query.iter().any(|(k, v)| k == "x-id" && v != operation);
    (lists || meant_another).then(|| {
        ApiError::new(
            400,
            "InvalidRequest",
            format!(
                "This S3 request does not name its bucket in the path. Use path style: forcePathStyle in JavaScript, UsePathStyle in Go, \
                 pathStyleAccessEnabled in Java, addressing_style = path in boto3 and the AWS CLI. doze-cloud reads a bucket from the \
                 host only in front of its own names ({}).",
                names.join(", ")
            ),
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_virtual_host_names_the_bucket() {
        let cases = [
            ("b.s3.amazonaws.com", Some(("b", "s3.amazonaws.com"))),
            (
                "my.bucket.s3.us-west-2.amazonaws.com",
                Some(("my.bucket", "s3.us-west-2.amazonaws.com")),
            ),
            ("b.s3.localhost:4566", Some(("b", "s3.localhost:4566"))),
            (
                "b.s3-us-west-2.amazonaws.com",
                Some(("b", "s3-us-west-2.amazonaws.com")),
            ),
            ("s3.amazonaws.com", None),
            ("127.0.0.1:4566", None),
            ("localhost:4566", None),
            ("[::1]:4566", None),
            ("photos.localhost:4566", Some(("photos", "localhost:4566"))),
            ("my.bucket.localhost", Some(("my.bucket", "localhost"))),
            ("photos.aws.shop.doze", Some(("photos", "aws.shop.doze"))),
            ("aws.shop.doze", None),
            ("s3.localhost:4566", None),
            ("s3.us-west-2.localhost:4566", None),
            ("photos.elsewhere.lan:4566", None),
            ("notlocalhost:4566", None),
        ];
        let names = ["localhost".to_owned(), "aws.shop.doze".to_owned()];
        for (host, want) in cases {
            assert_eq!(
                bucket_of_host(&names, host),
                want.map(|(b, r)| (b.to_owned(), r.to_owned())),
                "{host}"
            );
        }
    }
}
