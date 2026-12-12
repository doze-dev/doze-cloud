//! Image references (`public.ecr.aws/lambda/python:3.12`, `app@sha256:...`): what a pull asks for, and whether one names ECR.

/// The parts a pull is asked with: the repository, and the tag or digest (`latest` when the reference gives neither, so a pull
/// never fetches every tag of a repository).
#[must_use]
pub fn pull_parts(reference: &str) -> (String, String) {
    if let Some((repo, digest)) = reference.split_once('@') {
        return (repo.to_owned(), digest.to_owned());
    }
    let last_slash = reference.rfind('/').map_or(0, |i| i + 1);
    let tail = reference.get(last_slash..).unwrap_or_default();
    match tail.rfind(':') {
        Some(i) => {
            let cut = last_slash + i;
            (
                reference.get(..cut).unwrap_or(reference).to_owned(),
                reference.get(cut + 1..).unwrap_or_default().to_owned(),
            )
        }
        None => (reference.to_owned(), "latest".to_owned()),
    }
}

/// The registry host a reference names (`public.ecr.aws`), or `None` for Docker Hub's short form (`python:3.12`, `me/app`).
#[must_use]
pub fn registry(reference: &str) -> Option<&str> {
    let (first, rest) = reference.split_once('/')?;
    let host_like = first.contains('.') || first.contains(':') || first == "localhost";
    (host_like && !rest.is_empty()).then_some(first)
}

/// Whether the reference names a private ECR registry (`<account>.dkr.ecr.<region>.amazonaws.com/...`, or any host with
/// `.dkr.ecr.` in it). Public ECR (`public.ecr.aws`) is an ordinary public registry and is not.
#[must_use]
pub fn is_private_ecr(reference: &str) -> bool {
    registry(reference).is_some_and(|host| host.contains(".dkr.ecr."))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pull_names_a_tag_or_a_digest_and_never_every_tag() {
        let p = |r: &str| pull_parts(r);
        assert_eq!(
            p("public.ecr.aws/lambda/python:3.12"),
            ("public.ecr.aws/lambda/python".into(), "3.12".into())
        );
        assert_eq!(p("alpine"), ("alpine".into(), "latest".into()));
        assert_eq!(
            p("localhost:5000/app"),
            ("localhost:5000/app".into(), "latest".into())
        );
        assert_eq!(
            p("localhost:5000/app:v1"),
            ("localhost:5000/app".into(), "v1".into())
        );
        assert_eq!(p("app@sha256:abc"), ("app".into(), "sha256:abc".into()));
    }

    #[test]
    fn private_ecr_is_told_from_public_ecr_and_docker_hub() {
        assert!(is_private_ecr(
            "123456789012.dkr.ecr.us-east-1.amazonaws.com/app:latest"
        ));
        assert!(!is_private_ecr("public.ecr.aws/lambda/python:3.12"));
        assert!(!is_private_ecr("python:3.12"));
        assert_eq!(registry("me/app"), None);
        assert_eq!(
            registry("public.ecr.aws/lambda/python"),
            Some("public.ecr.aws")
        );
    }
}
