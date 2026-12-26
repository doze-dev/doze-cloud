//! The command line: the cloud comes first. `doze-cloud aws [flags]` serves the AWS APIs, `doze-cloud aws <command>` runs a command of
//! theirs, and `doze-cloud` alone says which clouds there are and starts nothing. An unknown word is an error with usage (clap
//! suggests the nearest command), never a server started by accident.

use std::path::PathBuf;

use clap::parser::ValueSource;
use clap::{Arg, ArgAction, ArgMatches, Args, CommandFactory, Parser, Subcommand};

use crate::called::CLOUD;
use crate::config::{Given, Source};
use crate::keys::{KEYS, Kind, env_var};

/// What `doze-cloud` alone says, and the top of its help: the clouds there are, and how to start one.
pub(crate) const CLOUDS: &str = "\
doze-cloud answers a cloud's APIs on this computer, for development. It needs no account there. It is not for production.

The clouds it has:

  aws     S3, SQS, SNS, DynamoDB, Lambda, IAM and more, as AWS answers them

          doze-cloud aws                  start the AWS APIs
          doze-cloud aws env              the lines that point your tools at it
          doze-cloud aws apply stack.yml  create a CloudFormation stack
          doze-cloud aws data             see or clear what it keeps
          doze-cloud aws --help           the rest";

/// The help of `doze-cloud` names each cloud in [`CLOUDS`], so clap's own list of them is left out.
const TOP_HELP: &str = "{about-with-newline}\n{usage-heading} {usage}\n\nOptions:\n{options}";

/// The top of `doze-cloud aws --help`, for somebody who has just downloaded the program and knows nothing else of doze.
const ABOUT: &str = "\
doze-cloud answers the AWS APIs on this computer, for development: S3, SQS, SNS, DynamoDB, Lambda, IAM and more
(`doze-cloud aws version` lists them). It needs no AWS account. It is not for production.

  Start   doze-cloud aws
          The APIs are then at http://localhost:4566, and a console for your browser at http://127.0.0.1:4567.
          Both are for this computer only.

  Use     In another terminal:
            eval \"$(doze-cloud aws env)\"
            aws s3 mb s3://photos
          The first line points that terminal's AWS tools at doze-cloud. By hand, it is
          AWS_ENDPOINT_URL=http://localhost:4566, a region (AWS_REGION=us-east-1) and the test keys
          AWS_ACCESS_KEY_ID=test and AWS_SECRET_ACCESS_KEY=test. Any other keys do as well.

  Data    Kept in ./doze-cloud-aws-data, in the folder you start it from, and there again at the next start.
          --data-dir names another folder. `doze-cloud aws data` shows what is kept, and removes it.

  Stop    Ctrl-C";

const EXAMPLES: &str = "\
Examples:
  doze-cloud aws --services sqs,s3,lambda        serve just those three
  doze-cloud aws --listen 127.0.0.1:0            serve on any free port
  doze-cloud aws apply stack.yml                 create or update a CloudFormation stack
  doze-cloud aws doctor                          check what could be in the way

ECS tasks, and functions made from container images, need a container engine such as Docker or doze-containers.

These are the settings most people want. `doze-cloud aws config print --help` lists every one, and `doze-cloud aws config print` shows
their values. Each is a flag, or DOZE_CLOUD_AWS_<NAME> in the environment, or a line in ./doze-cloud-aws.toml, in that order.

Amazon Web Services and AWS are trademarks of Amazon.com, Inc. or its affiliates. doze-cloud is not affiliated with, endorsed
by or sponsored by them.";

/// The command line.
#[derive(Debug, Parser)]
#[command(name = "doze-cloud", disable_version_flag = true, about = CLOUDS, help_template = TOP_HELP)]
pub(crate) struct Cli {
    #[command(subcommand)]
    pub(crate) cloud: Option<Cloud>,
    /// Print the version and the services this build serves.
    #[arg(short = 'V', long)]
    pub(crate) version: bool,
}

/// The clouds.
#[derive(Debug, Subcommand)]
pub(crate) enum Cloud {
    #[command(disable_version_flag = true, about = ABOUT, after_help = EXAMPLES)]
    Aws(Aws),
}

/// `doze-cloud aws ...` (`ABOUT` is what its help says first).
#[derive(Debug, Args)]
pub(crate) struct Aws {
    #[command(subcommand)]
    pub(crate) command: Option<Command>,
    /// Print the version and the services this build serves.
    #[arg(short = 'V', long)]
    pub(crate) version: bool,
}

/// The commands.
#[derive(Debug, Subcommand)]
pub(crate) enum Command {
    /// Print the shell lines that point AWS SDKs and the AWS CLI at the running doze-cloud.
    Env(EnvArgs),
    /// Create or update a CloudFormation stack on the running doze-cloud, following its events as they happen.
    Apply(ApplyArgs),
    /// Print the template a stack on the running doze-cloud was made from.
    Export(ExportArgs),
    /// What doze-cloud keeps on disk, and removing it: one resource, one service, or everything.
    #[command(args_conflicts_with_subcommands = true, after_help = DATA_EXAMPLES)]
    Data(DataArgs),
    /// Check what could get in the way, and say what fixes it.
    Doctor,
    /// Every setting, its value and where the value came from (`config print`).
    #[command(subcommand)]
    Config(ConfigCommand),
    /// Print the version and the services this build serves.
    Version,
    /// Every AWS operation this build answers, as JSON (what the compatibility page is made from).
    #[command(hide = true)]
    Compat,
}

const DATA_EXAMPLES: &str = "\
Examples:
  doze-cloud aws data                              where the space goes, service by service
  doze-cloud aws data s3                           every bucket, largest first
  doze-cloud aws data s3 uploads                   one bucket, and what is in it that you may not know about
  doze-cloud aws data empty sqs orders-dlq         remove a queue's messages, keep the queue
  doze-cloud aws data empty s3 uploads --prefix tmp/ --older-than 7d
  doze-cloud aws data empty s3 uploads --old-versions
  doze-cloud aws data empty logs /aws/lambda/ingest --older-than 3d
  doze-cloud aws data empty lambda --unused        code no function uses any more
  doze-cloud aws data reset s3                     every bucket gone, as if S3 had never run
  doze-cloud aws data reset                        everything: a fresh start
  doze-cloud aws data compact                      give back the space earlier deletes left

A resource name found in one region is emptied there; when it is in several, say which with --region.

Every removal says what will go and asks first (--yes for scripts, --dry-run to only look), and ends by giving the space back to
the disk. It works with doze-cloud running or not.";

/// `doze-cloud aws data ...`.
#[derive(Debug, Args)]
pub(crate) struct DataArgs {
    #[command(subcommand)]
    pub(crate) action: Option<DataAction>,
    /// A service (s3, sqs, logs...): its resources.
    pub(crate) service: Option<String>,
    /// One of its resources: what is in it.
    pub(crate) resource: Option<String>,
    /// The report as JSON (what `GET /_doze/data` answers).
    #[arg(long)]
    pub(crate) json: bool,
}

/// `doze-cloud aws data <action>`.
#[derive(Debug, Subcommand)]
pub(crate) enum DataAction {
    /// Remove a resource's data and keep the resource (its settings, policies and triggers stay).
    Empty(EmptyArgs),
    /// Remove everything doze-cloud keeps, or one service's: resources too, as if it had never run.
    Reset(ResetArgs),
    /// Give back to the disk the space that deletes left inside doze-cloud's files.
    Compact,
}

/// `doze-cloud aws data empty`.
#[derive(Debug, Args)]
pub(crate) struct EmptyArgs {
    /// The service: sqs, s3, dynamodb, kinesis, logs, lambda, stepfunctions, cloudwatch, eventbridge...
    pub(crate) service: String,
    /// The resource: a queue, bucket, table, stream, log group... (not needed with --unused).
    pub(crate) name: Option<String>,
    /// Only what is older than this: 90s, 30m, 12h, 7d, 2w.
    #[arg(long, value_name = "AGE")]
    pub(crate) older_than: Option<String>,
    /// Only keys under this prefix (S3).
    #[arg(long)]
    pub(crate) prefix: Option<String>,
    /// Only old object versions and delete markers; current objects stay (S3).
    #[arg(long)]
    pub(crate) old_versions: bool,
    /// Only what nothing uses: Lambda code no function or version points at; an S3 bucket's unfinished multipart uploads.
    #[arg(long)]
    pub(crate) unused: bool,
    /// Say what would go, and remove nothing.
    #[arg(long)]
    pub(crate) dry_run: bool,
    /// Do not ask.
    #[arg(long, short = 'y')]
    pub(crate) yes: bool,
}

/// `doze-cloud aws data reset`.
#[derive(Debug, Args)]
pub(crate) struct ResetArgs {
    /// Only this service. Default: every service.
    pub(crate) service: Option<String>,
    /// Say what would go, and remove nothing.
    #[arg(long)]
    pub(crate) dry_run: bool,
    /// Do not ask.
    #[arg(long, short = 'y')]
    pub(crate) yes: bool,
}

/// `doze-cloud config ...`.
#[derive(Debug, Subcommand)]
pub(crate) enum ConfigCommand {
    /// Print the effective configuration as commented TOML (a valid doze-cloud-aws.toml), with where each value came from.
    Print,
}

/// `doze-cloud aws env`.
#[derive(Debug, Args)]
pub(crate) struct EnvArgs {
    /// The shell to write for: sh (also bash and zsh), fish or powershell. Default: from $SHELL.
    #[arg(long, value_parser = ["sh", "bash", "zsh", "fish", "powershell", "pwsh"])]
    pub(crate) shell: Option<String>,
    /// Print the lines that undo it instead.
    #[arg(long)]
    pub(crate) unset: bool,
}

/// `doze-cloud aws apply`.
#[derive(Debug, Args)]
pub(crate) struct ApplyArgs {
    /// The template. Default: ./template.yaml, ./template.yml or ./template.json.
    #[arg(id = "template-file", value_name = "TEMPLATE")]
    pub(crate) template: Option<PathBuf>,
    /// The stack's name. Default: the working directory's name.
    #[arg(long)]
    pub(crate) stack: Option<String>,
    /// A template parameter (repeatable). Parameters not given keep the stack's current values.
    #[arg(long = "param", value_name = "KEY=VALUE")]
    pub(crate) params: Vec<String>,
}

/// `doze-cloud aws export`.
#[derive(Debug, Args)]
pub(crate) struct ExportArgs {
    /// The stack. Default: the working directory's name.
    #[arg(long)]
    pub(crate) stack: Option<String>,
    /// The template after its transforms (SAM, includes) were applied, instead of as written.
    #[arg(long)]
    pub(crate) processed: bool,
}

/// The command line, with the settings of each cloud.
pub(crate) fn command() -> clap::Command {
    Cli::command().mut_subcommand(CLOUD, with_settings)
}

/// What to type instead of `words` (what follows `doze-cloud`), when they are a command or a flag of a cloud given without it.
pub(crate) fn without_cloud(words: &[String]) -> Option<String> {
    let first = words.first()?;
    let all = command();
    let aws = all.find_subcommand(CLOUD)?;
    let known = match first.strip_prefix("--") {
        Some(flag) => {
            let name = flag.split('=').next().unwrap_or(flag);
            aws.get_arguments().any(|a| a.get_long() == Some(name))
        }
        None => aws.find_subcommand(first).is_some_and(|c| !c.is_hide_set()),
    };
    known.then(|| crate::called::command(&words.join(" ")))
}

/// The commands of `doze-cloud aws` with the server settings added, at the top and (mostly hidden) on those that find a server.
fn with_settings(aws: clap::Command) -> clap::Command {
    let shown_on_commands = ["config", "data-dir", "listen"];
    let shown_at_the_top = [
        "config",
        "listen",
        "data-dir",
        "region",
        "services",
        "template",
        "console",
        "auth",
        "access-key",
        "secret-key",
        "iam",
    ];
    aws.args(setting_args(&shown_at_the_top))
        .mut_subcommand("env", |c| c.args(setting_args(&shown_on_commands)))
        .mut_subcommand("apply", |c| c.args(setting_args(&shown_on_commands)))
        .mut_subcommand("export", |c| c.args(setting_args(&shown_on_commands)))
        .mut_subcommand("doctor", |c| c.args(setting_args(&shown_on_commands)))
        .mut_subcommand("compat", |c| c.args(setting_args(&shown_on_commands)))
        .mut_subcommand("data", |c| {
            c.args(setting_args(&shown_on_commands))
                .mut_subcommand("empty", |e| e.args(setting_args(&shown_on_commands)))
                .mut_subcommand("reset", |e| e.args(setting_args(&shown_on_commands)))
                .mut_subcommand("compact", |e| e.args(setting_args(&shown_on_commands)))
        })
        .mut_subcommand("config", |c| {
            c.mut_subcommand("print", |p| p.args(setting_args(&[])))
        })
}

/// The variable that names the config file.
const CONFIG_VAR: &str = "DOZE_CLOUD_AWS_CONFIG";

/// Every variable this program reads its settings from.
pub(crate) fn variables() -> Vec<String> {
    let others = [CONFIG_VAR, crate::ses::PASSWORD_VAR].map(str::to_owned);
    KEYS.iter().map(|k| env_var(k.name)).chain(others).collect()
}

/// A flag for every setting, and `--config`. With `shown` non-empty, the others are hidden from help (they still work); what
/// only doze sets is always hidden.
fn setting_args(shown: &[&str]) -> Vec<Arg> {
    let hide = |name: &str| !shown.is_empty() && !shown.contains(&name);
    let config = Arg::new("config")
        .long("config")
        .env(crate::former::variable(CONFIG_VAR))
        .hide_env_values(true)
        .value_name("FILE")
        .value_parser(clap::value_parser!(PathBuf))
        .help("The config file [default: ./doze-cloud-aws.toml when there is one]")
        .hide(hide("config"));
    let mut args = vec![config];
    for key in KEYS {
        let mut arg = Arg::new(key.name)
            .long(key.name)
            .env(crate::former::variable(&env_var(key.name)))
            .hide_env_values(true)
            .help_heading(key.group)
            .hide(key.by_doze || hide(key.name));
        arg = match key.kind {
            Kind::Switch => arg.action(ArgAction::SetTrue).help(key.help),
            Kind::List => arg
                .action(ArgAction::Append)
                .value_delimiter(',')
                .value_name(key.value_name)
                .help(with_default(key.help, key.default)),
            _ => arg
                .value_name(key.value_name)
                .help(with_default(key.help, key.default)),
        };
        if key.name == "account" {
            arg = arg.visible_alias("account-id");
        }
        if key.name == "lab" {
            // `--lab` alone is `--lab=on`; the value is given with an equals sign, so it never takes the next word.
            arg = arg
                .num_args(0..=1)
                .require_equals(true)
                .default_missing_value("on");
        }
        args.push(arg);
        if key.name == "console" {
            // The console is on by default; this is the switch that turns it off (as `--console off`).
            args.push(
                Arg::new(NO_CONSOLE)
                    .long(NO_CONSOLE)
                    .action(ArgAction::SetTrue)
                    .conflicts_with("console")
                    .help("Run without the web console (as --console off)")
                    .help_heading(key.group)
                    .hide(hide("console")),
            );
        }
    }
    args
}

/// The flag that turns the console off.
const NO_CONSOLE: &str = "no-console";

fn with_default(help: &str, default: &str) -> String {
    if default.is_empty() {
        return help.to_owned();
    }
    format!("{help} [default: {default}]")
}

/// What the command line and the environment set, from the top level and then from the command (which wins).
pub(crate) fn given(top: &ArgMatches, sub: Option<&ArgMatches>) -> (Given, Option<PathBuf>) {
    let mut given = Given::new();
    let mut file = None;
    // The command, and the commands under it (`data empty`): a setting may be given on any of them, the innermost winning.
    let mut chain = vec![top];
    let mut next = sub;
    while let Some(m) = next {
        chain.push(m);
        next = m.subcommand().map(|(_, s)| s);
    }
    for m in chain {
        if let Some(p) = m.try_get_one::<PathBuf>("config").ok().flatten() {
            file = Some(p.clone());
        }
        for key in KEYS {
            let source = match m.value_source(key.name) {
                Some(ValueSource::CommandLine) => Source::Flag,
                Some(ValueSource::EnvVariable) => Source::Env,
                _ => continue,
            };
            let value = if key.kind == Kind::Switch {
                vec![m.get_flag(key.name).to_string()]
            } else {
                m.get_many::<String>(key.name)
                    .map(|v| v.cloned().collect())
                    .unwrap_or_default()
            };
            given.insert(key.name, (value, source));
        }
        if m.try_get_one::<bool>(NO_CONSOLE).ok().flatten() == Some(&true) {
            given.insert("console", (vec!["off".to_owned()], Source::Flag));
        }
    }
    (given, file)
}

#[cfg(test)]
#[path = "cli_tests.rs"]
mod tests;
