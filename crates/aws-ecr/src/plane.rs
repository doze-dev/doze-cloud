//! The registry's data plane: the OCI Distribution API (`/v2/...`), as `docker`, `crane`, `skopeo` and containerd speak it, at
//! both of a repository's addresses (`uri`):
//!
//! - by host, `<account>.dkr.ecr.<region>.<anything>`: the path is the API's own (`/v2/<name>/manifests/<tag>`);
//! - by path, any host: `/v2/<account>/<region>/<name>/...`, where the first two parts name the registry. The rest is the API's.
//!
//! What is served here and not by the SDK's registry: the login check (`Authorization: Basic` with an `AWS:<token>` from
//! `GetAuthorizationToken`, else 401 with a `Basic` challenge), the base (`/v2/`) and the catalog (the account's repositories),
//! a push to a repository ECR does not hold (refused, 404 `NAME_UNKNOWN`), a push over an immutable tag (400 `TAG_INVALID`), and
//! the records ECR keeps of what was pushed, deleted and pulled. Everything else is `doze_oci_registry` over the region and
//! account's content store, with the path-form prefix taken off on the way in and put back on `Location` and `Link`.
//!
//! No other address under `/v2/` is taken: the path form needs twelve digits after it (API Gateway v2 and SES v2 are `/v2/apis`
//! and `/v2/email`, signed, and never begin with digits).

mod body;
mod reply;
mod serve;

use aws_wire::rest::Upload;
use aws_wire::service::{BoxFuture, Web, WebReply, WebRequest, WebStream};

use crate::Ecr;
use crate::uri::{is_account, is_region, registry_of_host};

/// Where a request is: the registry it names and the API path inside it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Target {
    /// Empty for a path-form request to the base or the catalog, which name no registry.
    pub(crate) account: String,
    pub(crate) region: String,
    /// What the path form puts after `/v2` (`/123456789012/us-east-1`); empty by host.
    pub(crate) prefix: String,
    /// The API path inside the registry, decoded (`/v2/team/app/manifests/v1`).
    pub(crate) path: String,
}

/// The registry and API path of a request, when it is one of the registry's.
pub(crate) fn locate(host: &str, raw_path: &str) -> Option<Target> {
    let rest = match raw_path.strip_prefix("/v2") {
        Some("") => "/",
        Some(rest) if rest.starts_with('/') => rest,
        _ => return None,
    };
    let path = percent_decode(rest)?;
    if let Some((account, region)) = registry_of_host(host) {
        return Some(Target {
            account,
            region,
            prefix: String::new(),
            path: format!("/v2{path}"),
        });
    }
    // An S3 virtual host (`bucket.s3.localhost`) names a bucket whose keys may begin with `v2/`: not the registry's.
    if crate::uri::strip_port(host)
        .split('.')
        .any(|l| l == "s3" || l.starts_with("s3-"))
    {
        return None;
    }
    if path == "/" || path == "/_catalog" {
        return Some(Target {
            account: String::new(),
            region: String::new(),
            prefix: String::new(),
            path: format!("/v2{path}"),
        });
    }
    let mut parts = path.splitn(4, '/');
    let (Some(""), Some(account), Some(region), Some(inner)) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return None;
    };
    (is_account(account) && is_region(region)).then(|| Target {
        account: account.to_owned(),
        region: region.to_owned(),
        prefix: format!("/{account}/{region}"),
        path: format!("/v2/{inner}"),
    })
}

/// Undoes percent-encoding; `None` for a bad escape or text that is not UTF-8.
fn percent_decode(text: &str) -> Option<String> {
    let mut out = Vec::with_capacity(text.len());
    let mut bytes = text.bytes();
    while let Some(b) = bytes.next() {
        if b == b'%' {
            let hi = char::from(bytes.next()?).to_digit(16)?;
            let lo = char::from(bytes.next()?).to_digit(16)?;
            out.push(u8::try_from(hi * 16 + lo).ok()?);
        } else {
            out.push(b);
        }
    }
    String::from_utf8(out).ok()
}

/// What an API path inside a registry names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Route {
    Base,
    Catalog,
    /// An endpoint of one repository.
    Repo {
        name: String,
        kind: Kind,
    },
    /// Nothing the API has; the registry says so.
    Other,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Kind {
    Blob,
    Upload,
    Manifest(String),
    Tags,
    Referrers,
}

const MARKERS: [&str; 4] = ["/blobs/", "/manifests/", "/tags/", "/referrers/"];

/// The endpoint of an API path: the last marker ends the repository's name, as the registry reads it.
pub(crate) fn route(path: &str) -> Route {
    let rest = match path.strip_prefix("/v2") {
        Some("" | "/") => return Route::Base,
        Some("/_catalog") => return Route::Catalog,
        Some(rest) => rest.strip_prefix('/').unwrap_or(rest),
        None => return Route::Other,
    };
    let found = MARKERS
        .iter()
        .filter_map(|m| rest.rfind(m).map(|at| (at, *m)))
        .max_by_key(|(at, _)| *at);
    let Some((at, marker)) = found else {
        return Route::Other;
    };
    let name = rest.get(..at).unwrap_or_default().to_owned();
    let tail = rest.get(at + marker.len()..).unwrap_or_default();
    let kind = match marker {
        "/blobs/" if tail.starts_with("uploads") => Kind::Upload,
        "/blobs/" => Kind::Blob,
        "/manifests/" => Kind::Manifest(tail.to_owned()),
        "/tags/" => Kind::Tags,
        _ => Kind::Referrers,
    };
    Route::Repo { name, kind }
}

impl Web for Ecr {
    fn owns(&self, host: &str, path: &str) -> bool {
        locate(host, path).is_some()
    }

    fn streams_body(&self, _host: &str, _path: &str) -> bool {
        true
    }

    fn serve_stream(&self, request: WebRequest, body: Box<dyn Upload>) -> BoxFuture<'_, WebStream> {
        Box::pin(serve::serve(self, request, body))
    }

    /// A request whose body is already whole (the console's own reads): served as a stream of one piece, answered whole.
    fn serve(&self, request: WebRequest) -> BoxFuture<'_, WebReply> {
        Box::pin(async move {
            let body = request.body.clone();
            let answer = serve::serve(self, request, Box::new(reply::Whole(Some(body)))).await;
            reply::whole(answer).await
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ACCT: &str = "123456789012";

    #[test]
    fn both_forms_are_found_and_nothing_else() {
        let by_host = locate(
            "123456789012.dkr.ecr.eu-west-1.aws.shop.doze",
            "/v2/team/app/manifests/v1",
        )
        .unwrap();
        assert_eq!(
            (
                by_host.account.as_str(),
                by_host.region.as_str(),
                by_host.prefix.as_str()
            ),
            (ACCT, "eu-west-1", "")
        );
        assert_eq!(by_host.path, "/v2/team/app/manifests/v1");
        let by_path = locate(
            "localhost:4566",
            "/v2/123456789012/eu-west-1/team/app/blobs/uploads/",
        )
        .unwrap();
        assert_eq!(by_path.prefix, "/123456789012/eu-west-1");
        assert_eq!(by_path.path, "/v2/team/app/blobs/uploads/");
        assert_eq!(locate("localhost:4566", "/v2/").unwrap().account, "");
        assert!(locate("localhost:4566", "/v2").is_some());
        for (host, path) in [
            ("localhost:4566", "/v2/apis"),
            ("localhost:4566", "/v2/email/outbound-emails"),
            ("localhost:4566", "/v2x"),
            ("localhost:4566", "/2015-03-31/functions"),
            (
                "localhost:4566",
                "/v2/123456789012/Bad_Region/app/tags/list",
            ),
            (
                "photos.s3.localhost:4566",
                "/v2/123456789012/us-east-1/app/tags/list",
            ),
            ("photos.s3.localhost:4566", "/v2/"),
        ] {
            assert_eq!(locate(host, path), None, "{path}");
        }
    }

    #[test]
    fn routes_end_the_name_at_the_last_marker() {
        assert_eq!(route("/v2/"), Route::Base);
        assert_eq!(route("/v2/_catalog"), Route::Catalog);
        assert_eq!(
            route("/v2/a/b/manifests/v1"),
            Route::Repo {
                name: "a/b".into(),
                kind: Kind::Manifest("v1".into())
            }
        );
        assert_eq!(
            route("/v2/a/blobs/uploads/x"),
            Route::Repo {
                name: "a".into(),
                kind: Kind::Upload
            }
        );
        assert_eq!(
            route("/v2/a/blobs/sha256:00"),
            Route::Repo {
                name: "a".into(),
                kind: Kind::Blob
            }
        );
        assert_eq!(
            route("/v2/a/tags/list"),
            Route::Repo {
                name: "a".into(),
                kind: Kind::Tags
            }
        );
        assert_eq!(route("/v2/nothing"), Route::Other);
    }
}
