//! A repository's addresses. One repository has two, and both are served:
//!
//! - **By host**: `<account>.dkr.ecr.<region>.<endpoint host>/<repository>`, with the endpoint's port when it has one. Inside doze
//!   the endpoint is the instance's own name at its port (`http://aws.shop.doze:4566`), so the address is plain HTTP with that
//!   port, and an engine must be told to take the registry without https. Nothing serves the registry over https yet: on 443
//!   doze's front door sends the name to the console.
//! - **By path**: `localhost:<port>/<account>/<region>/<repository>`, over plain HTTP. Docker and doze-containers allow plain
//!   HTTP to localhost; a `*.localhost` name is HTTPS-only to Docker 29's containerd image store.
//!
//! `repositoryUri` is the form that works where the caller reached doze-cloud: the path form for a loopback endpoint, the host
//! form for a name. [`parse`] reads either back, and AWS's own form (`<account>.dkr.ecr.<region>.amazonaws.com/<repository>`)
//! too, so a template that names a real ECR image finds the repository of that name here.

/// An image reference read by [`parse`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ImageRef {
    /// The registry's account (twelve digits).
    pub account: String,
    /// The registry's region.
    pub region: String,
    /// The repository's name (`team/app`).
    pub repository: String,
    /// The tag or digest after the name, when there is one.
    pub reference: Option<Reference>,
}

/// What follows a repository's name in an image reference.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Reference {
    /// `:v1`.
    Tag(String),
    /// `@sha256:...` (a tag before it, `:v1@sha256:...`, is dropped: the digest names the image).
    Digest(String),
}

/// Reads an image reference in any of the forms a repository has: AWS's (`123456789012.dkr.ecr.us-east-1.amazonaws.com/app:v1`),
/// doze's by host (`...dkr.ecr.us-east-1.aws.shop.doze/app`) and by path (`localhost:4566/123456789012/us-east-1/app@sha256:...`).
/// A scheme in front (`https://`) is ignored. `None` for a reference that names no ECR repository.
///
/// This is the mapping Lambda's and ECS's image lookups use: a real ECR URI in a template maps to the repository of that name.
#[must_use]
pub fn parse(uri: &str) -> Option<ImageRef> {
    let rest = uri
        .trim()
        .trim_start_matches("https://")
        .trim_start_matches("http://");
    let (host, path) = rest.split_once('/')?;
    let (account, region, name) = match registry_of_host(host) {
        Some((account, region)) => (account, region, path),
        None if is_loopback(host) => {
            let (account, tail) = path.split_once('/')?;
            let (region, name) = tail.split_once('/')?;
            if !is_account(account) || !is_region(region) {
                return None;
            }
            (account.to_owned(), region.to_owned(), name)
        }
        None => return None,
    };
    let (name, reference) = split_reference(name);
    is_repository_name(name).then(|| ImageRef {
        account,
        region,
        repository: name.to_owned(),
        reference,
    })
}

/// The name and the tag or digest of `text` (`app:v1`, `app@sha256:..`).
fn split_reference(text: &str) -> (&str, Option<Reference>) {
    if let Some((name, digest)) = text.split_once('@') {
        let name = name.rsplit_once(':').map_or(name, |(n, _)| n);
        return (name, Some(Reference::Digest(digest.to_owned())));
    }
    let last = text.rfind('/').map_or(0, |i| i + 1);
    match text.get(last..).and_then(|tail| tail.rsplit_once(':')) {
        Some((_, tag)) => {
            let name = text.get(..text.len() - tag.len() - 1).unwrap_or(text);
            (name, Some(Reference::Tag(tag.to_owned())))
        }
        None => (text, None),
    }
}

/// The account and region a registry host names (`123456789012.dkr.ecr.us-east-1.<anything>`, port or none).
#[must_use]
pub(crate) fn registry_of_host(host: &str) -> Option<(String, String)> {
    let host = strip_port(host);
    let mut labels = host.split('.');
    let account = labels.next()?;
    if !is_account(account) || labels.next()? != "dkr" || labels.next()? != "ecr" {
        return None;
    }
    let region = labels.next()?;
    is_region(region).then(|| (account.to_owned(), region.to_owned()))
}

/// The host without its port (`[::1]:4566` is `[::1]`).
pub(crate) fn strip_port(host: &str) -> &str {
    if host.starts_with('[') {
        return host
            .split_once(']')
            .map_or(host, |(h, _)| h.get(1..).unwrap_or(h));
    }
    host.rsplit_once(':').map_or(host, |(h, _)| h)
}

/// Whether `host` (with or without a port) is this machine's loopback.
pub(crate) fn is_loopback(host: &str) -> bool {
    let bare = strip_port(host);
    bare == "localhost"
        || bare
            .parse::<std::net::IpAddr>()
            .is_ok_and(|ip| ip.is_loopback())
}

/// Twelve digits.
pub(crate) fn is_account(text: &str) -> bool {
    text.len() == 12 && text.bytes().all(|b| b.is_ascii_digit())
}

/// A region's shape: lower-case letters, digits and dashes, beginning with a letter and holding a dash (`us-east-1`).
pub(crate) fn is_region(text: &str) -> bool {
    (2..=32).contains(&text.len())
        && text.starts_with(|c: char| c.is_ascii_lowercase())
        && text.contains('-')
        && text
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

/// A repository name as ECR's model allows it: `[a-z0-9]+((\.|_|__|-+)[a-z0-9]+)*` parts joined by `/`, 2 to 256 characters.
#[must_use]
pub fn is_repository_name(name: &str) -> bool {
    (2..=256).contains(&name.len()) && name.split('/').all(component)
}

fn component(part: &str) -> bool {
    let bytes = part.as_bytes();
    let alnum = |b: u8| b.is_ascii_lowercase() || b.is_ascii_digit();
    let (Some(&first), Some(&last)) = (bytes.first(), bytes.last()) else {
        return false;
    };
    if !alnum(first) || !alnum(last) {
        return false;
    }
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes.get(i).copied().unwrap_or(0);
        if alnum(b) {
            i += 1;
            continue;
        }
        let run = bytes.get(i..).unwrap_or_default();
        let sep = match b {
            b'.' => 1,
            b'_' if run.get(1) == Some(&b'_') => 2,
            b'_' => 1,
            b'-' => run.iter().take_while(|c| **c == b'-').count(),
            _ => return false,
        };
        i += sep;
        if !bytes.get(i).is_some_and(|c| alnum(*c)) {
            return false;
        }
    }
    true
}

/// The registry's address where the caller reached doze-cloud (`endpoint`, `http://host:port`): `localhost:<port>/<account>/<region>`
/// for a loopback endpoint, `<account>.dkr.ecr.<region>.<host>[:<port>]` for a name. No scheme.
#[must_use]
pub fn registry(endpoint: &str, account: &str, region: &str) -> String {
    let host = endpoint
        .trim_start_matches("http://")
        .trim_start_matches("https://")
        .trim_end_matches('/');
    let host = host.split_once('/').map_or(host, |(h, _)| h);
    if is_loopback(host) {
        let port = port_of(host).map_or(String::new(), |p| format!(":{p}"));
        return format!("localhost{port}/{account}/{region}");
    }
    format!("{account}.dkr.ecr.{region}.{host}")
}

fn port_of(host: &str) -> Option<&str> {
    let tail = if host.starts_with('[') {
        host.split_once("]:").map(|(_, p)| p)
    } else {
        host.rsplit_once(':').map(|(_, p)| p)
    };
    tail.filter(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))
}

/// A repository's URI where the caller reached doze-cloud ([`registry`] and the name).
#[must_use]
pub fn repository(endpoint: &str, account: &str, region: &str, name: &str) -> String {
    format!("{}/{name}", registry(endpoint, account, region))
}

/// What `docker login` is pointed at: the registry's host with the scheme the caller reached doze-cloud by. AWS always answers
/// `https://`; here a name's port (`:4566`) speaks plain HTTP, and an address that said otherwise would fail for every client
/// that believes it.
#[must_use]
pub fn proxy_endpoint(endpoint: &str, account: &str, region: &str) -> String {
    let registry = registry(endpoint, account, region);
    let host = registry.split_once('/').map_or(&*registry, |(h, _)| h);
    format!("{}://{host}", scheme(endpoint))
}

/// The scheme of `endpoint`: `https` when it says so, otherwise `http`, which is all doze-cloud itself speaks.
pub(crate) fn scheme(endpoint: &str) -> &'static str {
    if endpoint.starts_with("https://") {
        "https"
    } else {
        "http"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ACCT: &str = "123456789012";

    fn image(repository: &str, reference: Option<Reference>) -> Option<ImageRef> {
        Some(ImageRef {
            account: ACCT.into(),
            region: "us-east-1".into(),
            repository: repository.into(),
            reference,
        })
    }

    #[test]
    fn every_form_reads_back_to_the_same_repository() {
        let tag = || Some(Reference::Tag("v1".into()));
        for uri in [
            "123456789012.dkr.ecr.us-east-1.amazonaws.com/team/app:v1",
            "https://123456789012.dkr.ecr.us-east-1.aws.shop.doze/team/app:v1",
            "localhost:4566/123456789012/us-east-1/team/app:v1",
            "127.0.0.1:4566/123456789012/us-east-1/team/app:v1",
        ] {
            assert_eq!(parse(uri), image("team/app", tag()), "{uri}");
        }
        let digest = "sha256:".to_owned() + &"a".repeat(64);
        assert_eq!(
            parse(&format!(
                "123456789012.dkr.ecr.us-east-1.amazonaws.com/app:v1@{digest}"
            )),
            image("app", Some(Reference::Digest(digest)))
        );
        assert_eq!(
            parse("localhost:4566/123456789012/us-east-1/app"),
            image("app", None)
        );
    }

    #[test]
    fn what_names_no_repository_is_refused() {
        for uri in [
            "docker.io/library/alpine:3",
            "localhost:4566/app:v1",
            "localhost:4566/12345/us-east-1/app",
            "123456789012.dkr.ecr.us-east-1.amazonaws.com/App",
            "123456789012.dkr.ecr.us-east-1.amazonaws.com/a",
            "123456789012.dkr.ecr.us-east-1.amazonaws.com",
        ] {
            assert_eq!(parse(uri), None, "{uri}");
        }
    }

    #[test]
    fn the_uri_is_the_form_that_works_where_the_caller_is() {
        assert_eq!(
            repository("http://localhost:4566", ACCT, "eu-west-1", "app"),
            "localhost:4566/123456789012/eu-west-1/app"
        );
        assert_eq!(
            repository("http://127.0.0.1:4566", ACCT, "eu-west-1", "app"),
            "localhost:4566/123456789012/eu-west-1/app"
        );
        assert_eq!(
            repository("http://aws.shop.doze", ACCT, "eu-west-1", "team/app"),
            "123456789012.dkr.ecr.eu-west-1.aws.shop.doze/team/app"
        );
        assert_eq!(
            repository("http://aws.shop.doze:4566", ACCT, "eu-west-1", "team/app"),
            "123456789012.dkr.ecr.eu-west-1.aws.shop.doze:4566/team/app"
        );
        assert_eq!(
            proxy_endpoint("http://aws.shop.doze:4566", ACCT, "eu-west-1"),
            "http://123456789012.dkr.ecr.eu-west-1.aws.shop.doze:4566"
        );
        assert_eq!(
            proxy_endpoint("https://aws.shop.doze", ACCT, "eu-west-1"),
            "https://123456789012.dkr.ecr.eu-west-1.aws.shop.doze"
        );
        assert_eq!(
            proxy_endpoint("http://localhost:4566", ACCT, "eu-west-1"),
            "http://localhost:4566"
        );
    }

    #[test]
    fn names_follow_the_model() {
        for ok in ["ab", "team/app", "a.b_c__d---e", "x1/y2/z3"] {
            assert!(is_repository_name(ok), "{ok}");
        }
        for bad in ["a", "App", "a//b", "-ab", "ab-", "a___b", "a..b", "/ab"] {
            assert!(!is_repository_name(bad), "{bad}");
        }
        assert_eq!(
            registry_of_host("123456789012.dkr.ecr.us-west-2.localhost:4566"),
            Some((ACCT.into(), "us-west-2".into()))
        );
    }
}
