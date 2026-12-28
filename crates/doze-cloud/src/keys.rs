//! Every server setting, once: its flag, its `DOZE_CLOUD_AWS_*` variable, its `doze-cloud-aws.toml` key (all the same name), its default and
//! its help. The command line, the environment, the file and `config print` are all made from this table, so they cannot drift.

mod kind;

use kind::key;
pub(crate) use kind::{Key, Kind};

/// What every setting's variable begins with.
pub(crate) const ENV_PREFIX: &str = "DOZE_CLOUD_AWS_";

const SERVER: &str = "Server";
const ACCESS: &str = "Access";
const SERVICES: &str = "Services";

/// Every setting, in the order help and `config print` list them.
pub(crate) const KEYS: &[Key] = &[
    key(
        "listen",
        Kind::Text,
        "127.0.0.1:4566",
        "ADDR",
        "Where to listen (port 0 picks a free one)",
        SERVER,
    ),
    key(
        "data-dir",
        Kind::Text,
        "./doze-cloud-aws-data",
        "DIR",
        "Where state is kept (in the file: relative to the file)",
        SERVER,
    ),
    key(
        "full-fsync",
        Kind::Switch,
        "false",
        "",
        "macOS: flush each durable write out of the drive's cache too (F_FULLFSYNC), so an answer also survives a power cut; slower",
        SERVER,
    ),
    key(
        "data-warn-gb",
        Kind::Count(0),
        "1",
        "GB",
        "Say so at start (and in doctor) when the data directory is larger than this; 0 never. `doze-cloud aws data` shows where it goes",
        SERVER,
    ),
    key(
        "region",
        Kind::Text,
        "us-east-1",
        "REGION",
        "The region `doze-cloud aws env` points at, and that requests naming none (unsigned S3) are for",
        SERVER,
    ),
    key(
        "account",
        Kind::Text,
        aws_core::account::DEFAULT,
        "ID",
        "The twelve-digit account every request is for",
        SERVER,
    ),
    key(
        "services",
        Kind::List,
        "all",
        "LIST",
        "The services to serve (comma-separated); the rest answer with how to turn them on",
        SERVER,
    ),
    key(
        "template",
        Kind::Text,
        "",
        "FILE",
        "A CloudFormation template to apply once listening (as `doze-cloud aws apply` would)",
        SERVER,
    ),
    key(
        "console",
        Kind::Text,
        "on",
        "ADDR",
        "The web console: on (127.0.0.1 at the gateway's port + 1), off (or --no-console), or an address of this machine. It has no login",
        SERVER,
    ),
    key(
        "advertise",
        Kind::Text,
        "",
        "URL",
        "The address to tell clients to use (the console, `doze-cloud aws env` and `doctor`), when it is not the one this server listens on: set by doze, whose address stands in front of it",
        SERVER,
    ),
    key(
        "advertise-console",
        Kind::Text,
        "",
        "URL",
        "The address the console is reached at, when it is not the one it listens on: set by doze, whose address stands in front of it",
        SERVER,
    ),
    key(
        "doze-hcl",
        Kind::Text,
        "",
        "FILE",
        "Set by doze when it runs doze-cloud as its aws module: the doze.hcl whose aws block holds these settings (the console says to change them there)",
        SERVER,
    )
    .by_doze(),
    key(
        "lab",
        Kind::Text,
        "on",
        "on|off",
        "The Lab: rules made in the console that make calls slow, fail or drop on purpose, kept in memory. On with the console; off by default where the console is served beyond this machine",
        SERVER,
    ),
    key(
        "console-allow-host",
        Kind::List,
        "",
        "HOST",
        "A host name the console answers to besides localhost and IP addresses (`*` turns the check off)",
        SERVER,
    ),
    key(
        "auth",
        Kind::Choice(&["trust", "verify"]),
        "trust",
        "MODE",
        "trust: route by the credential scope, accept any key; verify: check every signature",
        ACCESS,
    ),
    key(
        "access-key",
        Kind::Text,
        "test",
        "KEY",
        "The access key `--auth verify` accepts (and function URLs with AWS_IAM check under trust)",
        ACCESS,
    ),
    key(
        "secret-key",
        Kind::Text,
        "test",
        "KEY",
        "The secret key `--auth verify` accepts",
        ACCESS,
    ),
    key(
        "iam",
        Kind::Choice(&["off", "soft", "enforce"]),
        "soft",
        "MODE",
        "What IAM does with a request its policies refuse: off, soft (log it, let it through), enforce",
        ACCESS,
    ),
    key(
        "idle-secs",
        Kind::Count(0),
        "300",
        "SECS",
        "Seconds without a request before a service lets go of its memory and files",
        SERVICES,
    ),
    key(
        "lambda-idle-secs",
        Kind::Count(0),
        "300",
        "SECS",
        "Seconds a warm Lambda process waits for its next invocation",
        SERVICES,
    ),
    key(
        "lambda-max-processes",
        Kind::Count(1),
        "32",
        "N",
        "The most Lambda function processes alive at once; when full, the one idle longest makes room",
        SERVICES,
    ),
    key(
        "lambda-quiet",
        Kind::Switch,
        "false",
        "",
        "Keep what Lambda functions print out of this log (it is always in CloudWatch Logs)",
        SERVICES,
    ),
    key(
        "containers-socket",
        Kind::Text,
        "",
        "PATH",
        "The container engine's socket, for container-image Lambda functions (unix:///path or /path); when empty: DOCKER_HOST, then doze-containers' and the usual engines' sockets",
        SERVICES,
    ),
    key(
        "containers-instance",
        Kind::Text,
        "",
        "NAME",
        "Set by doze: the instance its containers are labelled with (dev.doze.owner=aws/<NAME>); standalone when empty",
        SERVICES,
    )
    .by_doze(),
    key(
        "containers-engine",
        Kind::Text,
        "",
        "PATH",
        "Set by doze: the socket of the engine doze handed this instance (its built-in engine), used when --containers-socket is empty",
        SERVICES,
    )
    .by_doze(),
    key(
        "containers-owner",
        Kind::Text,
        "",
        "VALUE",
        "Set by doze: the dev.doze.owner label on each container (aws/<instance>.<stack>), which doze stops and removes by",
        SERVICES,
    )
    .by_doze(),
    key(
        "containers-host-name",
        Kind::Text,
        "",
        "NAME",
        "Set by doze: the name a container reaches this instance by (its .doze name, else host.docker.internal)",
        SERVICES,
    )
    .by_doze(),
    key(
        "logs-retention-days",
        Kind::Count(0),
        "7",
        "DAYS",
        "Days a log event is kept in a group with no retention of its own (0 keeps them)",
        SERVICES,
    ),
    key(
        "logs-max-events",
        Kind::Count(0),
        "100000",
        "N",
        "The most events a log group with no retention of its own keeps (0 is no cap)",
        SERVICES,
    ),
    key(
        "cloudwatch-retention-hours",
        Kind::Count(1),
        "24",
        "HOURS",
        "Hours CloudWatch metric data is kept",
        SERVICES,
    ),
    key(
        "cfn-unsupported",
        Kind::Choice(&["skip", "fail"]),
        "skip",
        "MODE",
        "Resource types doze-cloud does not make: skip (created unmade, logged) or fail (strict: refuse the template)",
        SERVICES,
    ),
    key(
        "cfn-skip",
        Kind::List,
        "",
        "TYPE",
        "Resource types CloudFormation accepts unmade even in strict mode",
        SERVICES,
    ),
    key(
        "cfn-fail",
        Kind::List,
        "",
        "TYPE",
        "Resource types CloudFormation refuses instead of skipping them",
        SERVICES,
    ),
    key(
        "cfn-logical-names",
        Kind::Switch,
        "false",
        "",
        "Name resources a template leaves unnamed after their logical id",
        SERVICES,
    ),
    key(
        "sqs-skip-60s-waits",
        Kind::Switch,
        "false",
        "",
        "Let a deleted SQS queue's name be reused, and a queue be purged again, at once (AWS makes both wait 60 seconds)",
        SERVICES,
    ),
    key(
        "dynamodb-create-ms",
        Kind::Count(0),
        "0",
        "MS",
        "Milliseconds a new DynamoDB table or index stays CREATING (AWS takes seconds; 0 lets a waiter pass at once)",
        SERVICES,
    ),
    key(
        "dynamodb-update-ms",
        Kind::Count(0),
        "0",
        "MS",
        "Milliseconds a DynamoDB table stays UPDATING after UpdateTable",
        SERVICES,
    ),
    key(
        "dynamodb-delete-ms",
        Kind::Count(0),
        "0",
        "MS",
        "Milliseconds a DynamoDB table stays DELETING after DeleteTable",
        SERVICES,
    ),
    key(
        "ca-file",
        Kind::Text,
        "",
        "PEM",
        "Certificate authorities trusted for outbound https (SNS, API destinations, API Gateway, JWT issuers), beside the OS store",
        SERVICES,
    ),
    key(
        "ses-sandbox",
        Kind::Switch,
        "false",
        "",
        "SES acts as an account in the SES sandbox: recipients must be verified (or the mailbox simulator), 200 messages a day",
        SERVICES,
    ),
    key(
        "ses-max-messages",
        Kind::Count(1),
        "1000",
        "N",
        "The most sent SES messages kept to read back (the oldest go first)",
        SERVICES,
    ),
    key(
        "ses-max-mb",
        Kind::Count(1),
        "50",
        "MB",
        "The most megabytes of sent SES messages kept (the oldest go first)",
        SERVICES,
    ),
    key(
        "ses-relay-host",
        Kind::Text,
        "",
        "HOST",
        "An SMTP server SES also sends a real copy of each message through, to the allowlisted recipients only; off when empty",
        SERVICES,
    ),
    key(
        "ses-relay-port",
        Kind::Count(1),
        "587",
        "PORT",
        "The relay's port",
        SERVICES,
    ),
    key(
        "ses-relay-tls",
        Kind::Choice(&["starttls", "tls", "none"]),
        "starttls",
        "MODE",
        "How the relay's connection is protected: STARTTLS (required), TLS from the first byte, or none (a local catcher)",
        SERVICES,
    ),
    key(
        "ses-relay-username",
        Kind::Text,
        "",
        "NAME",
        "The relay's login; its password is read from DOZE_CLOUD_AWS_SES_RELAY_PASSWORD or --ses-relay-password-file, never logged",
        SERVICES,
    ),
    key(
        "ses-relay-password-file",
        Kind::Text,
        "",
        "FILE",
        "A file holding the relay's password (its first line)",
        SERVICES,
    ),
    key(
        "ses-relay-allow",
        Kind::List,
        "",
        "GLOBS",
        "The recipients the relay may send to (`*@example.com,me+*@gmail.com`); no one when empty",
        SERVICES,
    ),
    key(
        "insecure-outbound-tls",
        Kind::Switch,
        "false",
        "",
        "Do not verify outbound https certificates (local self-signed servers only)",
        SERVICES,
    ),
];

/// The setting called `name`.
pub(crate) fn find(name: &str) -> Option<&'static Key> {
    KEYS.iter().find(|k| k.name == name)
}

/// The environment variable for `name`: `DOZE_CLOUD_AWS_DATA_DIR` for `data-dir`.
pub(crate) fn env_var(name: &str) -> String {
    format!(
        "{ENV_PREFIX}{}",
        name.to_ascii_uppercase().replace('-', "_")
    )
}

/// The setting nearest to an unknown `name`, if one is near.
pub(crate) fn nearest(name: &str) -> Option<&'static str> {
    KEYS.iter()
        .map(|k| (strsim::jaro_winkler(k.name, name), k.name))
        .filter(|(score, _)| *score > 0.8)
        .max_by(|a, b| a.0.total_cmp(&b.0))
        .map(|(_, n)| n)
}
