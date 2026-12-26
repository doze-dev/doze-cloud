//! The filter reads `RUST_LOG`'s level and `target=level` forms as `EnvFilter` did, and refuses the span and field forms.

use tracing::Level;

use super::*;

fn on(f: &Targets, target: &str, level: Level) -> bool {
    f.would_enable(target, &level)
}

#[test]
fn a_bare_level_is_the_level_of_every_target() {
    let f = filter("info").unwrap();
    assert!(on(&f, "aws_sqs", Level::INFO) && on(&f, "doze_cloud", Level::WARN));
    assert!(!on(&f, "aws_sqs", Level::DEBUG));
    let off = filter("off").unwrap();
    assert!(!on(&off, "aws_sqs", Level::ERROR));
}

#[test]
fn a_target_level_wins_over_the_default_for_that_target_and_its_modules() {
    let f = filter("warn,aws_sqs=debug").unwrap();
    assert!(on(&f, "aws_sqs", Level::DEBUG));
    assert!(on(&f, "aws_sqs::core", Level::DEBUG));
    assert!(!on(&f, "aws_sqs", Level::TRACE));
    assert!(on(&f, "aws_s3", Level::WARN) && !on(&f, "aws_s3", Level::INFO));
}

#[test]
fn targets_alone_leave_every_other_target_silent_and_a_bare_target_is_every_level() {
    let f = filter("aws_s3=info").unwrap();
    assert!(on(&f, "aws_s3", Level::INFO));
    assert!(!on(&f, "aws_sqs", Level::ERROR));
    let bare = filter("aws_gateway").unwrap();
    assert!(on(&bare, "aws_gateway", Level::TRACE));
    assert!(!on(&bare, "aws_sqs", Level::ERROR));
}

#[test]
fn spaces_empty_directives_and_case_are_ignored() {
    let f = filter(" WARN , , aws_s3 = Trace ,").unwrap();
    assert!(on(&f, "aws_s3", Level::TRACE));
    assert!(on(&f, "doze_cloud", Level::WARN) && !on(&f, "doze_cloud", Level::INFO));
}

#[test]
fn span_and_field_filters_and_bad_levels_are_refused_in_one_line() {
    for spec in [
        "aws_sqs[send]=debug",
        "[call{op=Get}]=trace",
        "info,aws_s3[{bucket}]",
    ] {
        let why = parse(spec).unwrap_err();
        assert!(why.contains("span and field filters"), "{spec}: {why}");
        assert_eq!(why.lines().count(), 1, "{why}");
        assert!(
            why.starts_with("RUST_LOG ") && why.contains("target=level"),
            "{why}"
        );
    }
    assert!(
        filter("aws_sqs=loud")
            .unwrap_err()
            .contains("loud is not a level")
    );
    assert!(filter("=debug").unwrap_err().contains("names no target"));
}
