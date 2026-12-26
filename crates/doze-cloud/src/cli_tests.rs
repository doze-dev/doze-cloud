//! Dispatch: the cloud comes first, a bare flag after it serves, a command runs, a typo is an error (never a server), and settings come from both levels.

use super::*;

fn top(args: &[&str]) -> Result<(Cli, ArgMatches), clap::Error> {
    let m = command()
        .try_get_matches_from(std::iter::once("doze-cloud").chain(args.iter().copied()))?;
    let cli = <Cli as clap::FromArgMatches>::from_arg_matches(&m)?;
    Ok((cli, m))
}

/// `doze-cloud aws` and `args`.
fn parse(args: &[&str]) -> Result<(Aws, ArgMatches), clap::Error> {
    let words: Vec<&str> = std::iter::once("aws").chain(args.iter().copied()).collect();
    let (cli, mut m) = top(&words)?;
    let Some(Cloud::Aws(aws)) = cli.cloud else {
        panic!("not aws")
    };
    Ok((aws, m.remove_subcommand().unwrap().1))
}

/// The help of `doze-cloud aws`.
fn aws_help() -> String {
    let mut all = command();
    all.build();
    let aws = all.find_subcommand_mut("aws").unwrap();
    aws.render_help().to_string()
}

#[test]
fn alone_it_names_the_clouds_and_no_other_is_offered() {
    let (cli, _) = top(&[]).unwrap();
    assert!(cli.cloud.is_none() && !cli.version);
    let help = command().render_help().to_string();
    assert!(help.starts_with(CLOUDS), "{help}");
    for later in ["gcp", "azure", "GCP", "Azure"] {
        assert!(!help.contains(later), "{later} is offered:\n{help}");
        assert!(top(&[later]).is_err(), "{later}");
    }
    assert!(top(&["-V"]).unwrap().0.version);
}

#[test]
fn a_command_without_its_cloud_is_told_with_it() {
    let said = |words: &[&str]| {
        let words: Vec<String> = words.iter().map(|w| (*w).to_owned()).collect();
        without_cloud(&words)
    };
    assert_eq!(said(&["env"]).as_deref(), Some("doze-cloud aws env"));
    assert_eq!(
        said(&["--listen", "127.0.0.1:0"]).as_deref(),
        Some("doze-cloud aws --listen 127.0.0.1:0")
    );
    assert_eq!(
        said(&["data", "s3"]).as_deref(),
        Some("doze-cloud aws data s3")
    );
    for nothing in ["evn", "--lisen", "compat", "gcp"] {
        assert_eq!(said(&[nothing]), None, "{nothing}");
    }
    assert_eq!(said(&[]), None);
}

#[test]
fn no_command_or_a_bare_flag_serves() {
    let (cli, m) = parse(&[]).unwrap();
    assert!(cli.command.is_none());
    let (cli, m2) = parse(&["--listen", "127.0.0.1:0", "--services", "sqs,s3"]).unwrap();
    assert!(cli.command.is_none());
    let (g, _) = given(&m2, None);
    assert_eq!(g["listen"], (vec!["127.0.0.1:0".to_owned()], Source::Flag));
    assert_eq!(g["services"].0, ["sqs", "s3"]);
    assert!(given(&m, None).0.is_empty());
}

#[test]
fn a_typo_is_an_error_that_suggests_the_command() {
    let e = parse(&["aply"]).unwrap_err();
    assert_eq!(e.kind(), clap::error::ErrorKind::InvalidSubcommand);
    assert!(e.to_string().contains("apply"), "{e}");
    let e = parse(&["--lisen", "x"]).unwrap_err();
    assert!(e.to_string().contains("--listen"), "{e}");
}

#[test]
fn version_has_its_flags_and_its_command() {
    assert!(parse(&["--version"]).unwrap().0.version);
    assert!(parse(&["-V"]).unwrap().0.version);
    assert!(matches!(
        parse(&["version"]).unwrap().0.command,
        Some(Command::Version)
    ));
}

/// What somebody who has never heard of doze needs from the first thing they type.
#[test]
fn help_says_how_to_start_use_and_stop_it() {
    let help = aws_help();
    for said in [
        "http://localhost:4566",
        "http://127.0.0.1:4567",
        "eval \"$(doze-cloud aws env)\"",
        "AWS_ACCESS_KEY_ID=test",
        "./doze-cloud-aws-data",
        "Ctrl-C",
        "--data-dir",
        "not affiliated with",
        "Usage: doze-cloud aws [OPTIONS] [COMMAND]",
    ] {
        assert!(help.contains(said), "{said} is not in\n{help}");
    }
    let start = help.find("  Start").unwrap();
    assert!(start < help.find("Usage:").unwrap(), "{help}");
    assert!(!help.contains("doze.hcl"), "{help}");
}

#[test]
fn every_setting_but_dozes_own_is_in_the_help_of_config_print() {
    let mut all = command();
    let aws = all.find_subcommand_mut("aws").unwrap();
    let config = aws.find_subcommand_mut("config").unwrap();
    let help = config
        .find_subcommand_mut("print")
        .unwrap()
        .render_help()
        .to_string();
    for key in KEYS {
        let listed = help.contains(&format!("--{}", key.name));
        assert_eq!(listed, !key.by_doze, "{}", key.name);
    }
}

#[test]
fn commands_take_their_own_arguments_and_the_settings() {
    let (cli, m) = parse(&[
        "--region",
        "eu-west-1",
        "apply",
        "t.yaml",
        "--param",
        "A=1",
        "--stack",
        "s",
        "--data-dir",
        "d",
    ])
    .unwrap();
    let Some(Command::Apply(a)) = cli.command else {
        panic!("not apply")
    };
    assert_eq!(
        (a.template.unwrap(), a.stack.unwrap(), a.params),
        (
            PathBuf::from("t.yaml"),
            "s".to_owned(),
            vec!["A=1".to_owned()]
        )
    );
    let (g, _) = given(&m, m.subcommand().map(|(_, s)| s));
    assert_eq!(g["region"].0, ["eu-west-1"]);
    assert_eq!(g["data-dir"].0, ["d"]);
    let (cli, _) = parse(&["config", "print", "--lambda-quiet"]).unwrap();
    assert!(matches!(
        cli.command,
        Some(Command::Config(ConfigCommand::Print))
    ));
    assert!(parse(&["config"]).is_err(), "config needs print");
    let (cli, _) = parse(&["env", "--shell", "fish"]).unwrap();
    let Some(Command::Env(e)) = cli.command else {
        panic!("not env")
    };
    assert_eq!(e.shell.as_deref(), Some("fish"));
}

#[test]
fn a_switch_given_is_true_and_the_account_has_its_go_spelling() {
    let (_, m) = parse(&["--lambda-quiet", "--account-id", "111122223333"]).unwrap();
    let (g, _) = given(&m, None);
    assert_eq!(g["lambda-quiet"].0, ["true"]);
    assert_eq!(g["account"].0, ["111122223333"]);
    command().debug_assert();
}

#[test]
fn full_fsync_is_a_switch_and_off_unless_asked() {
    let (_, m) = parse(&["--full-fsync"]).unwrap();
    let (g, _) = given(&m, None);
    assert_eq!(g["full-fsync"].0, ["true"]);
    let (_, m) = parse(&[]).unwrap();
    let (g, _) = given(&m, None);
    assert!(
        !g.contains_key("full-fsync"),
        "off unless asked: macOS flushes with fsync(2)"
    );
}

#[test]
fn the_lab_flag_is_on_alone_and_takes_its_word_with_an_equals_sign() {
    let say = |args: &[&str]| {
        let (_, m) = parse(args).unwrap();
        given(&m, None).0.get("lab").cloned()
    };
    assert_eq!(say(&[]), None, "left out, it is the default");
    assert_eq!(say(&["--lab"]), Some((vec!["on".to_owned()], Source::Flag)));
    assert_eq!(
        say(&["--lab=false"]),
        Some((vec!["false".to_owned()], Source::Flag))
    );
    assert_eq!(
        say(&["--lab=true", "--no-console"]).map(|g| g.0),
        Some(vec!["true".to_owned()])
    );
    // It does not take the next word: that one is a command here, and a typo of one.
    assert!(parse(&["--lab", "false"]).is_err());
    // `--lab` before a command does not swallow it.
    let (cli, _) = parse(&["--lab", "doctor"]).unwrap();
    assert!(matches!(cli.command, Some(Command::Doctor)));
}
