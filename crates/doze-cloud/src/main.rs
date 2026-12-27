//! doze-cloud: the AWS APIs on this computer, for development.
//!
//! `doze-cloud aws [flags]` serves; `doze-cloud aws <command>` runs one of the commands (`env`, `apply`, `export`, `data`, `doctor`,
//! `config print`, `version`). `doze-cloud` alone says which clouds there are. A word that is not a command is an error with usage, never a server started by accident.

mod apply;
mod called;
mod cfn;
mod cli;
mod client;
mod clock;
mod compat;
mod config;
mod console;
mod data;
mod data_cmd;
mod data_place;
mod data_show;
mod data_via;
mod data_web;
mod doctor;
mod env;
mod events;
mod export;
mod former;
#[cfg(feature = "module")]
mod health;
#[cfg(test)]
mod held_tests;
mod instance;
mod keys;
mod lab;
mod localhost;
mod locate;
mod logging;
#[cfg(feature = "module")]
mod module;
mod other_data;
mod probe;
mod ready;
mod resume;
mod run;
mod services;
mod ses;
mod show;
mod startfail;
mod style;
mod takeover;
mod toml;
mod wire;

use std::process::ExitCode;
use std::time::Instant;

use clap::FromArgMatches;

use crate::cli::{Aws, Cli, Cloud, Command, ConfigCommand};

/// This build's version (`DOZE_CLOUD_VERSION` at build time, else the crate's).
pub(crate) const VERSION: &str = match option_env!("DOZE_CLOUD_VERSION") {
    Some(v) => v,
    None => env!("CARGO_PKG_VERSION"),
};

fn main() -> ExitCode {
    let started = Instant::now();
    // Started by doze as its aws module (`aws-plugin`), or as `doze-cloud aws module`: src/module/mod.rs.
    #[cfg(feature = "module")]
    if module::invoked() {
        return module::run();
    }
    let matches = match cli::command().try_get_matches() {
        Ok(m) => m,
        Err(e) => return refused(&e),
    };
    let parsed = match Cli::from_arg_matches(&matches) {
        Ok(p) => p,
        Err(e) => e.exit(),
    };
    if parsed.version {
        print!("{}", show::version());
        return ExitCode::SUCCESS;
    }
    match (parsed.cloud, matches.subcommand()) {
        (Some(Cloud::Aws(aws)), Some((_, matches))) => run_aws(aws, matches, started),
        _ => {
            println!("{}", cli::CLOUDS);
            ExitCode::SUCCESS
        }
    }
}

/// What a command line that cannot be read is answered (clap's own words, or its help): a command of a cloud typed without the
/// cloud is told with it.
fn refused(e: &clap::Error) -> ExitCode {
    let words: Vec<String> = std::env::args().skip(1).collect();
    if e.use_stderr()
        && let Some(whole) = cli::without_cloud(&words)
    {
        eprintln!("doze-cloud: name the cloud first: {whole}");
        return ExitCode::from(2);
    }
    e.exit()
}

/// `doze-cloud aws ...`.
fn run_aws(aws: Aws, matches: &clap::ArgMatches, started: Instant) -> ExitCode {
    if aws.version || matches!(aws.command, Some(Command::Version)) {
        print!("{}", show::version());
        return ExitCode::SUCCESS;
    }
    let sub = match matches.subcommand() {
        Some(("config", m)) => m.subcommand().map(|(_, p)| p),
        Some((_, m)) => Some(m),
        None => None,
    };
    let (given, file) = cli::given(matches, sub);
    let cwd = std::env::current_dir().unwrap_or_default();
    let cfg = match config::Config::load(&given, file.as_deref(), &cwd) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("doze-cloud aws: {e}");
            return ExitCode::from(2);
        }
    };
    let is_set = |name: &str| std::env::var_os(name).is_some();
    let variables = former::variables_said(&cli::variables(), &is_set);
    for line in variables.iter().chain(&cfg.former) {
        eprintln!("doze-cloud aws: {line}");
    }
    let code = match aws.command {
        None => run::main(&cfg, started),
        Some(Command::Env(args)) => env::run(&args, &cfg),
        Some(Command::Config(ConfigCommand::Print)) => {
            print!("{}", show::config(&cfg));
            0
        }
        Some(Command::Apply(args)) => apply::run(args, &cfg),
        Some(Command::Export(args)) => export::run(&args, &cfg),
        Some(Command::Doctor) => doctor::run(&cfg),
        Some(Command::Data(args)) => data_cmd::run(args, &cfg),
        Some(Command::Compat) => compat::run(&cfg),
        Some(Command::Version) => 0,
    };
    ExitCode::from(u8::try_from(code).unwrap_or(1))
}
