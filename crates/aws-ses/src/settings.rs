//! How doze-aws is told to run SES: the sandbox switch, the bound on sent mail, and the relay. All of it from doze-aws's settings
//! (`--ses-*`, `DOZE_AWS_SES_*`, `doze-aws.toml`); none of it is an AWS setting.

use std::path::PathBuf;

/// SES's settings.
#[derive(Clone, Debug)]
pub struct Settings {
    /// Act as an account still in the SES sandbox: recipients must be verified (or the mailbox simulator), and at most 200
    /// messages in 24 hours. Off by default: locally every account is out of the sandbox.
    pub sandbox: bool,
    /// The most sent messages kept (the oldest go first).
    pub max_messages: usize,
    /// The most bytes of sent messages kept.
    pub max_bytes: u64,
    /// Where real copies go, when the person names a server.
    pub relay: Option<Relay>,
    /// The console's address (`http://127.0.0.1:4567`), for the link in each send's log line.
    pub console: Option<String>,
    /// Where these settings are written when doze runs doze-aws as its aws module: the stack's doze.hcl (the console says to
    /// change them there). `None` when doze-aws runs on its own (its settings are its flags, variables and `doze-aws.toml`).
    pub set_in: Option<String>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            sandbox: false,
            max_messages: 1_000,
            max_bytes: 50 * 1024 * 1024,
            relay: None,
            console: None,
            set_in: None,
        }
    }
}

/// How the connection to the relay is protected.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Security {
    /// Plain TCP, then `STARTTLS`, which must succeed (port 587).
    StartTls,
    /// TLS from the first byte (port 465).
    Tls,
    /// No TLS at all (a local catcher such as a test SMTP server).
    None,
}

/// An SMTP server to send real copies through, and who may receive them.
#[derive(Clone)]
pub struct Relay {
    pub host: String,
    pub port: u16,
    pub security: Security,
    pub username: Option<String>,
    /// Read from the environment or a file at start; never logged, never shown.
    pub password: Option<String>,
    /// Glob patterns (`*@example.com`, `me+*@gmail.com`): only these recipients are sent a copy.
    pub allow: Vec<String>,
    /// Where the password came from, to say so without saying it (`DOZE_AWS_SES_RELAY_PASSWORD`, a file's path).
    pub password_from: Option<PathBuf>,
}

impl std::fmt::Debug for Relay {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Relay")
            .field("host", &self.host)
            .field("port", &self.port)
            .field("security", &self.security)
            .field("username", &self.username)
            .field("password", &self.password.as_ref().map(|_| "(set)"))
            .field("allow", &self.allow)
            .finish_non_exhaustive()
    }
}
