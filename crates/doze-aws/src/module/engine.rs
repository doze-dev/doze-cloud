//! The `containers` block of the aws block: which container engine container-image functions run on, under doze. Without it,
//! doze-aws looks for one itself (`DOCKER_HOST`, then doze-containers' socket, then the usual engines'), and only when an image
//! function is first invoked.
//!
//! ```hcl
//! aws "local" {
//!   containers {
//!     socket = "~/.colima/default/docker.sock"
//!   }
//! }
//! ```

use doze_module::Spec;
use doze_module::proto::msg::instance::Instance;

use super::check::{Found, idx, key};
use super::spec::AwsSpec;

/// The `containers` block.
#[derive(Debug, Default, Spec)]
pub(crate) struct Containers {
    #[spec(
        doc = "The engine's socket (unix:///path or /path; ~ is your home). When left out, DOCKER_HOST, then doze-containers' socket, then Docker Desktop's, OrbStack's, Colima's and Podman's."
    )]
    pub(crate) socket: Option<String>,
}

/// The instance's name for its containers' owner label (`aws/<this>`): its host name without `.doze` (`aws.shop`), which is
/// unique on the machine, else its name.
fn instance_name(instance: &Instance) -> String {
    let host = instance.host.trim_end_matches('.');
    match host.strip_suffix(".doze") {
        Some(h) if !h.is_empty() => h.to_owned(),
        _ => instance.name.clone(),
    }
}

/// `~/x` with the home directory.
fn expand(path: &str) -> String {
    match (path.strip_prefix("~/"), std::env::var("HOME")) {
        (Some(rest), Ok(home)) if !home.is_empty() => format!("{home}/{rest}"),
        _ => path.to_owned(),
    }
}

/// doze-aws's flags for the block.
pub(crate) fn args(spec: &AwsSpec, instance: &Instance) -> Vec<String> {
    let mut out = vec!["--containers-instance".to_owned(), instance_name(instance)];
    if let Some(socket) = spec
        .containers
        .first()
        .and_then(|c| c.socket.as_deref())
        .filter(|s| !s.trim().is_empty())
    {
        out.extend(["--containers-socket".to_owned(), expand(socket.trim())]);
    }
    out
}

/// Two `containers` blocks, or a socket that is not a Unix one.
pub(crate) fn check(spec: &AwsSpec, found: &mut Found) {
    if spec.containers.len() > 1 {
        found.at(
            vec![key("containers"), idx(1)],
            "only one containers block is read".into(),
            Some("merge the containers blocks into one"),
        );
    }
    let Some(socket) = spec.containers.first().and_then(|c| c.socket.as_deref()) else {
        return;
    };
    if socket.contains("://") && !socket.starts_with("unix://") {
        found.at(
            vec![key("containers"), idx(0), key("socket")],
            format!("{socket} is not a Unix socket"),
            Some("doze-cloud speaks to a container engine on a Unix socket: unix:///path/to/docker.sock"),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn instance(name: &str, host: &str) -> Instance {
        let mut i = crate::module::tests::instance_for_tests();
        (i.name, i.host) = (name.to_owned(), host.to_owned());
        i
    }

    #[test]
    fn the_flags_name_the_instance_and_the_socket() {
        let mut spec = AwsSpec::default();
        assert_eq!(
            args(&spec, &instance("aws", "aws.shop.doze")),
            ["--containers-instance", "aws.shop"]
        );
        assert_eq!(
            args(&spec, &instance("aws", ""))[1],
            "aws",
            "no names: the instance's name"
        );
        spec.containers.push(Containers {
            socket: Some("/x/docker.sock".into()),
        });
        assert_eq!(
            args(&spec, &instance("aws", "aws.shop.doze"))[2..],
            ["--containers-socket", "/x/docker.sock"]
        );
    }

    #[test]
    fn a_tcp_socket_and_two_blocks_are_refused_at_their_line() {
        let mut spec = AwsSpec::default();
        for s in ["tcp://1.2.3.4:2375", "unix:///ok.sock"] {
            spec.containers.push(Containers {
                socket: Some(s.into()),
            });
        }
        let mut f = Found::default();
        check(&spec, &mut f);
        let words: Vec<String> = f.0.iter().map(|d| d.message.clone()).collect();
        assert_eq!(words.len(), 2, "{words:?}");
        assert!(
            words
                .iter()
                .any(|w| w.contains("only one containers block"))
        );
        assert!(words.iter().any(|w| w.contains("is not a Unix socket")));
    }
}
