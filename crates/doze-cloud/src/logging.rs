//! Logging to stderr, filtered by `RUST_LOG` (`info` when it is unset).
//!
//! The filter is tracing-subscriber's `Targets`: a default level and a level per target (a module path prefix), and no
//! regex engine. `EnvFilter`'s span and field directives (`target[span{field=value}]=level`) need one (`regex-automata`,
//! `regex-syntax`, `matchers`: about 200 KB of the Linux binary, docs/port/weight.md, "Trim pass 2"); doze-kafka made the
//! same change. A filter this build cannot read is said in one line on stderr and `info` is used, as `EnvFilter` fell back
//! to `info` on a filter it could not parse.

use std::str::FromStr;

use tracing_subscriber::Layer;
use tracing_subscriber::filter::{LevelFilter, Targets};
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::util::SubscriberInitExt;

/// What a filter may say, for the line that refuses one.
const SUPPORTED: &str = concat!(
    "give a level (error, warn, info, debug, trace or off) or a comma-separated list of levels ",
    "and target=level pairs (warn,aws_sqs=debug)"
);

/// Sets up logging to stderr, in colour when `colour`.
pub(crate) fn init(colour: bool) {
    let filter = match std::env::var("RUST_LOG") {
        Ok(spec) if !spec.trim().is_empty() => parse(&spec).unwrap_or_else(|why| {
            eprintln!("doze-cloud: {why}; logging at info");
            Targets::new().with_default(LevelFilter::INFO)
        }),
        Err(std::env::VarError::NotUnicode(_)) => {
            eprintln!("doze-cloud: RUST_LOG is not valid UTF-8; {SUPPORTED}; logging at info");
            Targets::new().with_default(LevelFilter::INFO)
        }
        _ => Targets::new().with_default(LevelFilter::INFO),
    };
    let layer = tracing_subscriber::fmt::layer()
        .with_writer(std::io::stderr)
        .with_ansi(colour);
    tracing_subscriber::registry()
        .with(layer.with_filter(filter))
        .init();
}

/// [`filter`], refused in one line that names `RUST_LOG`, the filter and what is supported.
fn parse(spec: &str) -> Result<Targets, String> {
    filter(spec).map_err(|why| format!("RUST_LOG {spec:?}: {why}; {SUPPORTED}"))
}

/// The filter `spec` says: comma-separated directives, each a level (the default for every target), `target=level`, or a
/// bare target (every level of it), as `RUST_LOG` has always read them. Empty directives are skipped.
fn filter(spec: &str) -> Result<Targets, String> {
    let mut targets = Targets::new();
    for directive in spec.split(',').map(str::trim).filter(|d| !d.is_empty()) {
        if directive.contains(['[', ']', '{', '}']) {
            return Err(format!(
                "span and field filters ({directive}) are not supported"
            ));
        }
        targets = match directive.split_once('=') {
            Some((target, level)) => {
                let (target, level) = (target.trim(), level.trim());
                if target.is_empty() {
                    return Err(format!("{directive} names no target"));
                }
                targets.with_target(target, self::level(level)?)
            }
            None => match LevelFilter::from_str(directive) {
                Ok(level) => targets.with_default(level),
                Err(_) => targets.with_target(directive, LevelFilter::TRACE),
            },
        };
    }
    Ok(targets)
}

fn level(level: &str) -> Result<LevelFilter, String> {
    LevelFilter::from_str(level).map_err(|_| format!("{level} is not a level"))
}

#[cfg(test)]
mod tests;
