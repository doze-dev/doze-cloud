//! `cargo xtask mac-check` (`just mac-check`): what CI's macOS jobs ran, on this Mac; a pass stamps the tree in
//! `<git-dir>/doze-mac-ok` (`stamp.rs`).
//!
//! CI has no macOS job for any event since 2026-12-24 (the owner's call: GitHub rarely has a Mac runner free), so this
//! is the only thing that checks a change on macOS before a release builds it. `.githooks/pre-push` asks for the stamp
//! when the planner says the change could reach macOS (`MAC_CHECKS` in `tools/ci-plan/decide.ts`; the parts below are
//! held to that list). Elsewhere this refuses to run: the stamp says a Mac checked the tree.
//!
//! It checks every crate, with CI's build settings, so it builds apart from what the gates built. It takes four jobs
//! unless `CARGO_BUILD_JOBS` and `RUST_TEST_THREADS` say otherwise; run it under `nice -n 10` on a Mac in use.

use std::path::Path;
use std::process::{Command, ExitCode};
use std::time::Instant;

use crate::stamp;

/// One part: the CI job it stands in for, and its script with its argument and settings.
struct Part {
    job: &'static str,
    script: &'static str,
    arg: Option<&'static str>,
    env: &'static [(&'static str, &'static str)],
}

const PARTS: &[Part] = &[
    // Lint and tests, with every tool they drive required.
    Part {
        job: "macos-check",
        script: ".github/ci/check.sh",
        arg: None,
        env: &[("CI_PLATFORM_ONLY", "true"), ("DOZE_REQUIRE_TOOLS", "1")],
    },
    // The aws module booted as doze boots it, answering the real aws CLI.
    Part {
        job: "macos-modules",
        script: ".github/ci/modules.sh",
        arg: Some("aarch64-apple-darwin"),
        env: &[],
    },
];

/// ci.yml's `env:`, so that a warning fails a build here as it does there.
const CI_ENV: &[(&str, &str)] = &[
    ("RUSTFLAGS", "-D warnings"),
    ("CARGO_PROFILE_DEV_DEBUG", "0"),
    ("CARGO_PROFILE_TEST_DEBUG", "0"),
];

/// What CI's plan narrows `check.sh` with: left in the caller's environment, it would stamp a tree half checked.
const NARROWING: &[&str] = &["CI_SCOPE", "CI_CRATES"];

/// Programs the tests drive, the flag that has each say its version, and how to get it. Each is run first: no script
/// then installs one unasked, and no test fails for one half an hour in. Run, not looked up: a version manager's shim is
/// on `PATH` and does not run until a version is chosen.
const NEEDS: &[(&str, &str, &str)] = &[
    ("aws", "--version", "brew install awscli"),
    (
        "node",
        "--version",
        "brew install node, or choose a version in your version manager",
    ),
    ("python3", "--version", "xcode-select --install"),
    ("zip", "-v", "macOS ships it in /usr/bin"),
    ("curl", "--version", "macOS ships it in /usr/bin"),
];

pub(crate) fn run(args: &[String]) -> ExitCode {
    if let Some(other) = args.first() {
        eprintln!("mac-check: unknown argument `{other}` (it takes none)");
        return ExitCode::from(2);
    }
    if !cfg!(target_os = "macos") {
        eprintln!("mac-check: this is not a Mac, and only a Mac can run these checks");
        return ExitCode::FAILURE;
    }
    if let Some((tool, _, how)) = NEEDS.iter().find(|(tool, flag, _)| !runs(tool, flag)) {
        eprintln!("mac-check: `{tool}` does not run, and the tests need it ({how})");
        return ExitCode::FAILURE;
    }
    let before = stamp::tree(Path::new("."));
    if !PARTS.iter().all(run_part) {
        println!("mac-check: failed; nothing is stamped");
        return ExitCode::FAILURE;
    }
    stamp::passed(Path::new("."), &stamp::MAC, before)
}

fn runs(tool: &str, flag: &str) -> bool {
    Command::new(tool)
        .arg(flag)
        .output()
        .is_ok_and(|o| o.status.success())
}

fn run_part(part: &Part) -> bool {
    let started = Instant::now();
    let mut command = Command::new(part.script);
    command
        .args(part.arg)
        .envs(CI_ENV.iter().copied())
        .envs(part.env.iter().copied());
    for name in NARROWING {
        command.env_remove(name);
    }
    for name in ["CARGO_BUILD_JOBS", "RUST_TEST_THREADS"] {
        if std::env::var_os(name).is_none() {
            command.env(name, "4");
        }
    }
    let ok = command.status().is_ok_and(|s| s.success());
    println!(
        "mac-check {:<13} {:<5} {:>6.1}s",
        part.job,
        if ok { "ok" } else { "FAIL" },
        started.elapsed().as_secs_f32()
    );
    ok
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(path: &str) -> String {
        std::fs::read_to_string(format!("{}/../{path}", env!("CARGO_MANIFEST_DIR"))).unwrap()
    }

    /// The hook asks for the stamp by the planner's list, so a part the planner names must be one that runs here.
    #[test]
    fn the_parts_are_the_ones_the_planner_asks_for() {
        let planner = read("tools/ci-plan/decide.ts");
        let list = planner
            .split_once("export const MAC_CHECKS = [")
            .and_then(|(_, rest)| rest.split_once(']'))
            .unwrap()
            .0;
        let asked: Vec<&str> = list
            .split(',')
            .map(|n| n.trim().trim_matches('"'))
            .collect();
        let run: Vec<&str> = PARTS.iter().map(|p| p.job).collect();
        assert_eq!(asked, run);
    }

    #[test]
    fn every_script_is_there_and_builds_with_cis_settings() {
        for part in PARTS {
            assert!(read(part.script).starts_with("#!"), "{}", part.script);
        }
        let ci = read(".github/workflows/ci.yml");
        for (name, value) in CI_ENV {
            assert!(ci.contains(&format!("\n  {name}: {value}\n")), "{name}");
        }
    }

    /// Every `CI_` setting a script reads is one a part sets or `run_part` clears.
    #[test]
    fn nothing_in_the_callers_environment_narrows_a_part() {
        for part in PARTS {
            for word in read(part.script).split(|c: char| !(c.is_ascii_uppercase() || c == '_')) {
                if word.starts_with("CI_") && word.len() > 3 {
                    assert!(
                        NARROWING.contains(&word) || part.env.iter().any(|(name, _)| *name == word),
                        "{} reads {word}",
                        part.script
                    );
                }
            }
        }
    }
}
