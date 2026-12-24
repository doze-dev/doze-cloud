//! Repository tasks. Run as `cargo xtask <task>`.
//!
//! - `fuzz-check`: every parser marked `// fuzz:parser <target>` has that fuzz target.
//! - `lint-size`: no `.rs` file may grow past 1000 lines (files past 700 are listed).
//! - `weight`: release size, package count and idle memory against `xtask/weight-limits.txt`.
//! - `conformance`: the boto3 harness against a server, scored against the AWS recordings.
//! - `codegen`: regenerates the `aws-model-*` crates from the models (`--check` fails if they are stale).
//! - `gates`: the pre-push checks, in order; a full pass stamps the tree for `.githooks/pre-push`.
//! - `mac-check`: what only a Mac can check, which CI does not run: the parts the change needs, or `--all`. What passed is
//!   stamped beside the tree (`mac_check.rs`).

mod codegen;
mod conformance;
mod fuzz_check;
mod gates;
mod lint_size;
mod mac_check;
mod mac_parts;
mod one_owner;
mod stamp;
mod weight;
mod weight_use;

use std::process::ExitCode;

fn main() -> ExitCode {
    let mut args = std::env::args().skip(1);
    match args.next().as_deref() {
        Some("lint-size") => lint_size::run(args.collect()),
        Some("fuzz-check") => fuzz_check::run(),
        Some("weight") => weight::run(&args.collect::<Vec<_>>()),
        Some("codegen") => codegen::run(&args.collect::<Vec<_>>()),
        Some("conformance") => conformance::run(args.collect()),
        Some("gates") => gates::run(&args.collect::<Vec<_>>()),
        Some("mac-check") => mac_check::run(&args.collect::<Vec<_>>()),
        Some(other) => usage(&format!("unknown task `{other}`")),
        None => usage("no task given"),
    }
}

fn usage(problem: &str) -> ExitCode {
    eprintln!(
        "xtask: {problem}\n\ntasks:\n  \
         lint-size [--soft N] [--hard N]   file-size gate\n  \
         fuzz-check                        every marked parser has a fuzz target\n  \
         weight [package ...]              binary size, packages, idle memory against the limits file\n  \
         conformance [--cmd T | --endpoint U] [module ...]   score a server against the AWS recordings\n  \
         codegen [--check]                 regenerate the aws-model crates (or fail if they are stale)\n  \
         gates [--quick] [--keep-going]    fmt, clippy, codegen, lint-size, fuzz-check, tests\n  \
         mac-check [--all]                 what the change needs checked on a Mac (CI has no macOS job), or every part; stamps the tree"
    );
    ExitCode::from(2)
}
