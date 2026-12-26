//! The `ses` block of the aws block: how SES runs under doze, where doze-cloud's own settings (`--ses-*`, `doze-cloud-aws.toml`) are not
//! read. Today it holds the sandbox switch and the opt-in relay. The relay's password is never written in doze.hcl: only a file
//! that holds it is named (`password_file`, relative to doze.hcl), and doze-cloud reads its first line when it starts.
//!
//! ```hcl
//! module aws "local" {
//!   ses {
//!     relay {
//!       host          = "smtp.gmail.com"
//!       username      = "me@gmail.com"
//!       password_file = "secrets/smtp-password"
//!       allow         = ["me+*@gmail.com"]
//!     }
//!   }
//! }
//! ```

use std::path::Path;

use doze_module::Spec;

use super::check::{Found, idx, key};
use super::spec::AwsSpec;

/// The `ses` block.
#[derive(Clone, Debug, Default, Spec)]
pub(crate) struct Ses {
    #[spec(
        default = false,
        doc = "Act as an account in the SES sandbox: recipients must be verified (or the mailbox simulator), 200 messages a day."
    )]
    pub(crate) sandbox: bool,
    #[spec(
        block,
        doc = "Also send a real copy of each message through this SMTP server, to the allowlisted recipients only."
    )]
    pub(crate) relay: Vec<Relay>,
}

/// The `relay` block of `ses`.
#[derive(Clone, Debug, Default, Spec)]
pub(crate) struct Relay {
    #[spec(doc = "The SMTP server's host name.")]
    pub(crate) host: String,
    #[spec(default = 587, doc = "The SMTP server's port.")]
    pub(crate) port: u16,
    #[spec(
        default = "starttls",
        doc = "starttls (required), tls (from the first byte, port 465) or none (a local catcher)."
    )]
    pub(crate) tls: String,
    #[spec(doc = "The login, when the server asks for one.")]
    pub(crate) username: Option<String>,
    #[spec(
        doc = "A file whose first line is the password, relative to doze.hcl. The password itself is never written here."
    )]
    pub(crate) password_file: Option<String>,
    #[spec(
        doc = "The recipients a copy may go to, as globs (\"me+*@gmail.com\", \"*@my-team.example\"); no one when empty."
    )]
    pub(crate) allow: Vec<String>,
}

const TLS: &[&str] = &["starttls", "tls", "none"];

/// A path in the block, relative to doze.hcl's folder (`dir`) unless it is absolute.
fn beside(dir: &str, path: &str) -> String {
    let p = Path::new(path);
    if p.is_absolute() || dir.is_empty() {
        path.to_owned()
    } else {
        Path::new(dir).join(p).to_string_lossy().into_owned()
    }
}

/// doze-cloud's flags for the block, and the doze.hcl the console names as where they are set (`dir` is doze.hcl's folder).
pub(crate) fn args(spec: &AwsSpec, dir: &str) -> Vec<String> {
    let mut out = Vec::new();
    if !dir.is_empty() {
        out.extend(["--doze-hcl".into(), beside(dir, "doze.hcl")]);
    }
    let Some(ses) = spec.ses.first() else {
        return out;
    };
    if ses.sandbox {
        out.push("--ses-sandbox".into());
    }
    if let Some(r) = ses.relay.first() {
        out.extend(["--ses-relay-host".into(), r.host.clone()]);
        out.extend(["--ses-relay-port".into(), r.port.to_string()]);
        out.extend(["--ses-relay-tls".into(), r.tls.clone()]);
        if let Some(u) = &r.username {
            out.extend(["--ses-relay-username".into(), u.clone()]);
        }
        if let Some(f) = &r.password_file {
            out.extend(["--ses-relay-password-file".into(), beside(dir, f)]);
        }
        if !r.allow.is_empty() {
            out.extend(["--ses-relay-allow".into(), r.allow.join(",")]);
        }
    }
    out
}

/// What the block would get wrong, at its line: two `ses` or `relay` blocks, no host, an unknown TLS mode, a login with no
/// password file, a password file that is not there.
pub(crate) fn check(spec: &AwsSpec, dir: &str, found: &mut Found) {
    if spec.ses.len() > 1 {
        found.at(
            vec![key("ses"), idx(1)],
            "only one ses block is read".into(),
            Some("merge the ses blocks into one"),
        );
    }
    let Some(ses) = spec.ses.first() else { return };
    if ses.relay.len() > 1 {
        let at = vec![key("ses"), idx(0), key("relay"), idx(1)];
        found.at(
            at,
            "only one relay block is read".into(),
            Some("SES sends its copies through one server"),
        );
    }
    let Some(r) = ses.relay.first() else { return };
    let at = |k: &str| vec![key("ses"), idx(0), key("relay"), idx(0), key(k)];
    if r.host.trim().is_empty() {
        found.at(
            at("host"),
            "the relay needs a host".into(),
            Some("the SMTP server, such as smtp.gmail.com"),
        );
    }
    if !TLS.contains(&r.tls.as_str()) {
        found.at(
            at("tls"),
            format!("{:?} is not a TLS mode", r.tls),
            Some("starttls, tls or none"),
        );
    }
    match (&r.username, &r.password_file) {
        (Some(_), None) => found.at(
            at("password_file"),
            "the relay has a username and no password_file".into(),
            Some("name a file whose first line is the password; the password is never written in doze.hcl"),
        ),
        (_, Some(f)) if !dir.is_empty() && !Path::new(&beside(dir, f)).is_file() => found.at(
            at("password_file"),
            format!("{f} is not a file"),
            Some("a path relative to doze.hcl, to a file whose first line is the password"),
        ),
        _ => {}
    }
}

/// The diagnostics of [`check`], for the tests.
#[cfg(test)]
pub(crate) fn diagnostics(
    spec: &AwsSpec,
    dir: &str,
) -> Vec<doze_module::proto::msg::error::Diagnostic> {
    let mut found = Found::default();
    check(spec, dir, &mut found);
    found.0
}
