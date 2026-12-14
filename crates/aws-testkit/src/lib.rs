//! Test support for the AWS services: a request as JSON is decoded against the model like the gateway would, and an answer is
//! read back as JSON. Only tests depend on it.
#![allow(clippy::unwrap_used, clippy::panic)]

use aws_schema::arena::{Arena, NIL};
use aws_schema::enc::encode;
use aws_schema::json::decode;
use aws_schema::patterns::Patterns;
use aws_schema::tables::Tables;
use aws_wire::service::{Call, Caller, Output, Service};
use aws_wire::{ApiError, RequestId};
use serde_json::{Value, json};

/// A model, and the service that words its failed checks.
#[derive(Debug)]
pub struct Harness<S: Service> {
    service: S,
    patterns: Patterns,
    account: String,
    region: String,
    /// The session token the calls carry, when a test sets one.
    pub session_token: Option<String>,
    /// The access key id the calls carry.
    pub access_key_id: String,
}

impl<S: Service> Harness<S> {
    /// A harness for `service`, calling as account `000000000000` in `us-east-1`.
    pub fn new(service: S) -> Self {
        let patterns = Patterns::new(service.tables());
        Self {
            service,
            patterns,
            account: "000000000000".into(),
            region: "us-east-1".into(),
            session_token: None,
            access_key_id: "test".into(),
        }
    }

    fn tables(&self) -> &'static Tables {
        self.service.tables()
    }

    /// The operation called `name`.
    pub fn op(&self, name: &str) -> u32 {
        self.tables()
            .find_op(name)
            .unwrap_or_else(|| panic!("no operation {name}"))
    }

    /// Whether the service runs `name` (and does not refuse it by name).
    pub fn serves(&self, name: &str) -> bool {
        self.service.serves(self.op(name))
    }

    /// `request` decoded against operation `op`, as the gateway would hand it over.
    ///
    /// # Errors
    /// The service's wording of a failed check.
    pub fn call(&self, op: u32, request: &Value) -> Result<Call, ApiError> {
        let body = request.to_string();
        let mut arena = Arena::new();
        // An operation with no input takes no body.
        let root = match self.tables().op(op).unwrap().input {
            Some(shape) => decode(self.tables(), &self.patterns, shape, &body, &mut arena)
                .map_err(|v| self.service.invalid_in(&v, &body))?,
            None => NIL,
        };
        Ok(Call {
            op,
            id: RequestId::new(),
            caller: Caller {
                access_key_id: self.access_key_id.clone(),
                account_id: self.account.clone(),
                region: self.region.clone(),
                endpoint: "http://localhost:4566".into(),
                service: None,
                session_token: self.session_token.clone(),
            },
            body,
            arena,
            root,
        })
    }

    /// An answer as JSON.
    pub fn json(&self, op: u32, out: &Output) -> Value {
        let Some(shape) = self.tables().op(op).unwrap().output else {
            return json!({});
        };
        if out.root == NIL {
            return json!({});
        }
        let mut bytes = Vec::new();
        encode(self.tables(), shape, &out.arena, "", out.root, &mut bytes).unwrap();
        serde_json::from_slice(&bytes).unwrap()
    }
}

/// A directory of its own that goes away with it.
#[derive(Debug)]
pub struct TempDir(std::path::PathBuf);

impl TempDir {
    /// A new empty directory.
    pub fn new(tag: &str) -> Self {
        static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!("doze-aws-{tag}-{}-{n}", std::process::id()));
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }

    /// Where it is.
    pub fn path(&self) -> &std::path::Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        drop(std::fs::remove_dir_all(&self.0));
    }
}

/// Whether `program` is on `PATH`. A test that needs a program this machine lacks says so and passes, unless
/// `DOZE_REQUIRE_TOOLS=1` is set (CI sets it where the tools are installed): then the missing program fails the test, so a
/// skip cannot hide there.
///
/// # Panics
/// When `DOZE_REQUIRE_TOOLS=1` and `program` is not on `PATH`.
pub fn have(program: &str) -> bool {
    let found = std::env::var_os("PATH").is_some_and(|paths| {
        std::env::split_paths(&paths).any(|dir| {
            let path = dir.join(program);
            path.is_file() || (cfg!(windows) && path.with_extension("exe").is_file())
        })
    });
    if !found {
        missing(&format!("{program} is not on PATH"));
    }
    found
}

/// Whether `program --version` runs and succeeds: for a program found through a shim or a setting, which can be on `PATH` and
/// still not run (a version manager with no version chosen). A test without it passes, under the rule of [`have`].
///
/// # Panics
/// When `DOZE_REQUIRE_TOOLS=1` and `program` does not run.
pub fn runs(program: &str) -> bool {
    let ran = std::process::Command::new(program)
        .arg("--version")
        .output()
        .is_ok_and(|o| o.status.success());
    if !ran {
        missing(&format!("{program} does not run"));
    }
    ran
}

/// A tool a test needs is missing: fails under `DOZE_REQUIRE_TOOLS=1`, else says the test is skipped.
fn missing(why: &str) {
    assert!(
        std::env::var_os("DOZE_REQUIRE_TOOLS").is_none_or(|v| v != "1"),
        "DOZE_REQUIRE_TOOLS=1 and {why}"
    );
    eprintln!("skipped: {why}");
}

/// `request` read as the input of operation `op` of the model `tables`, as the gateway leaves it, for a test of code that reads a
/// call through `aws_wire::input::In`. The shape must fit the model; its constraints (lengths, required members) are not held to,
/// so a test can hand a handler what only a peer could send.
pub fn decoded(tables: &'static Tables, op: &str, request: &Value) -> Call {
    let op = tables
        .find_op(op)
        .unwrap_or_else(|| panic!("no operation {op}"));
    let body = request.to_string();
    let mut arena = Arena::new();
    let root = match tables.op(op).unwrap().input {
        Some(shape) => aws_schema::json::decode_lenient(
            tables,
            &Patterns::new(tables),
            shape,
            &body,
            &mut arena,
        )
        .unwrap_or_else(|v| panic!("{request} does not fit {op}: {v:?}")),
        None => NIL,
    };
    Call {
        op,
        id: RequestId::new(),
        caller: Caller {
            access_key_id: "test".into(),
            account_id: "000000000000".into(),
            region: "us-east-1".into(),
            endpoint: "http://localhost:4566".into(),
            service: None,
            session_token: None,
        },
        body,
        arena,
        root,
    }
}
