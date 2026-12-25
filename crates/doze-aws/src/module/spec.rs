//! The `aws` block. Each nested block is one resource of the stack the module keeps (`template.rs`).
//!
//! What it refuses and how it treats what it declares (see check.rs and converge.rs):
//! - refused before boot: a reference to a block nobody
//!   declared; `content_dedup` without `fifo`; `max_receives` without a `dlq`; a rule with both a pattern and a
//!   schedule, or a schedule on another bus; a key attribute with two types; an empty state machine definition;
//!   a function's missing code directory;
//! - a FIFO queue's name gets `.fifo` when its label lacks it (SQS requires it);
//! - `secret` takes text only: CloudFormation's secret has no binary form;
//! - `force` is accepted and does nothing: a declared value is written whenever its declaration changes, so a value an app
//!   rotated is overwritten by the next change to that block;
//! - a resource declared here that already exists outside the stack (made by hand, or by a block removed and added back)
//!   joins the stack with its data.

use std::collections::BTreeMap;

use doze_module::Spec;

/// The `aws` block.
#[derive(Clone, Debug, Default, Spec)]
pub(crate) struct AwsSpec {
    #[spec(
        default = "us-east-1",
        doc = "The AWS Region this stack lives in: its resources are made there, the server answers as that Region, and a client must use \
               the same one (an SDK's region, AWS_REGION). Other modules read it as module.<name>.region. One of AWS's Region names, \
               such as eu-west-2."
    )]
    pub(crate) region: String,
    #[spec(
        default = "soft",
        doc = "What IAM does with a request its caller's policies refuse: soft (the default) logs it and lets it through, enforce refuses \
               it as AWS does, off checks nothing."
    )]
    pub(crate) iam: String,
    #[spec(block, doc = "One S3 bucket (the label is the bucket name).")]
    pub(crate) bucket: Vec<Bucket>,
    #[spec(
        block,
        doc = "One SQS queue; dlq = \"auto\" creates and wires a dead-letter companion."
    )]
    pub(crate) queue: Vec<Queue>,
    #[spec(
        block,
        doc = "One SNS topic with subscribe blocks (queue, lambda or http; filter, raw)."
    )]
    pub(crate) topic: Vec<Topic>,
    #[spec(
        block,
        doc = "One DynamoDB table; key uses the \"pk:S sk:N\" shorthand, plus gsi and lsi blocks."
    )]
    pub(crate) table: Vec<Table>,
    #[spec(
        block,
        doc = "One Lambda function running as a real local process (code = a local directory, deployed by doze)."
    )]
    pub(crate) function: Vec<Function>,
    #[spec(
        block,
        doc = "One EventBridge rule; targets are \"queue:name\", \"topic:name\" or \"lambda:name\"."
    )]
    pub(crate) rule: Vec<Rule>,
    #[spec(block, doc = "One KMS key with real local crypto.")]
    pub(crate) key: Vec<Key>,
    #[spec(block, doc = "One Secrets Manager secret.")]
    pub(crate) secret: Vec<Secret>,
    #[spec(block, doc = "One SSM parameter (the label is the full /path).")]
    pub(crate) parameter: Vec<Parameter>,
    #[spec(
        block,
        doc = "One Step Functions state machine, run locally against the stack's functions, queues and topics."
    )]
    pub(crate) state_machine: Vec<StateMachine>,
    #[spec(
        block,
        doc = "How SES runs: the sandbox switch and the opt-in relay (a real copy through an SMTP server, to allowlisted recipients only)."
    )]
    pub(crate) ses: Vec<super::ses::Ses>,
    #[spec(
        block,
        doc = "Which container engine ECS tasks and container-image functions run on (its socket); the one doze provides when left out."
    )]
    pub(crate) containers: Vec<super::engine::Containers>,
}

impl AwsSpec {
    /// The Region of the block: `region`, or the default when a block was built without one.
    pub(crate) fn region(&self) -> &str {
        if self.region.is_empty() {
            super::DEFAULT_REGION
        } else {
            &self.region
        }
    }

    /// What IAM does with a request its policies refuse: `iam`, or the server's own default when a block was built without one.
    pub(crate) fn iam(&self) -> &str {
        if self.iam.is_empty() {
            super::DEFAULT_IAM
        } else {
            &self.iam
        }
    }

    /// What a client of the instance needs beside `AWS_ENDPOINT_URL` (`module.<name>.env`): keys, since doze-cloud takes
    /// any (an SDK given none stops before it asks: "Unable to locate credentials"), and a Region other than the default.
    /// An app that sets its own keeps them.
    pub(crate) fn client_env(&self) -> BTreeMap<String, String> {
        let mut env = BTreeMap::from([
            ("AWS_ACCESS_KEY_ID".to_owned(), "test".to_owned()),
            ("AWS_SECRET_ACCESS_KEY".to_owned(), "test".to_owned()),
        ]);
        if self.region() != super::DEFAULT_REGION {
            for k in ["AWS_REGION", "AWS_DEFAULT_REGION"] {
                env.insert(k.to_owned(), self.region().to_owned());
            }
        }
        env
    }
}

#[cfg(test)]
mod client_env_tests {
    use super::AwsSpec;

    #[test]
    fn a_client_gets_keys_doze_cloud_takes_and_a_region_only_when_it_is_not_the_default() {
        let keys = [
            ("AWS_ACCESS_KEY_ID", "test"),
            ("AWS_SECRET_ACCESS_KEY", "test"),
        ];
        let got = AwsSpec::default().client_env();
        assert_eq!(
            got.iter()
                .map(|(k, v)| (k.as_str(), v.as_str()))
                .collect::<Vec<_>>(),
            keys
        );
        let eu = AwsSpec {
            region: "eu-west-1".into(),
            ..AwsSpec::default()
        }
        .client_env();
        assert_eq!(eu["AWS_REGION"], "eu-west-1");
        assert_eq!(eu["AWS_DEFAULT_REGION"], "eu-west-1");
        assert_eq!(eu["AWS_ACCESS_KEY_ID"], "test");
        assert_eq!(
            AwsSpec {
                region: "us-east-1".into(),
                ..AwsSpec::default()
            }
            .client_env()
            .len(),
            2
        );
    }
}

#[derive(Debug, Default, Spec)]
pub(crate) struct Bucket {
    #[spec(label)]
    pub(crate) name: String,
    #[spec(default = false, doc = "Enable object versioning.")]
    pub(crate) versioning: bool,
    #[spec(default = false, doc = "Enable object lock (implies versioning).")]
    pub(crate) object_lock: bool,
    #[spec(doc = "Tags.")]
    pub(crate) tags: BTreeMap<String, String>,
    #[spec(block, doc = "Send the bucket's events to a queue, topic or function.")]
    pub(crate) notify: Vec<Notify>,
}

#[derive(Clone, Debug, Default, Spec)]
pub(crate) struct Notify {
    #[spec(doc = "S3 event names; all object-created events when left out.")]
    pub(crate) events: Vec<String>,
    #[spec(doc = "Only keys with this prefix.")]
    pub(crate) prefix: Option<String>,
    #[spec(doc = "Only keys with this suffix.")]
    pub(crate) suffix: Option<String>,
    #[spec(doc = "A queue of this block to send to.")]
    pub(crate) queue: Option<String>,
    #[spec(doc = "A topic of this block to send to.")]
    pub(crate) topic: Option<String>,
    #[spec(doc = "A function of this block to invoke.")]
    pub(crate) lambda: Option<String>,
}

#[derive(Clone, Debug, Default, Spec)]
pub(crate) struct Queue {
    #[spec(label)]
    pub(crate) name: String,
    #[spec(default = false, doc = "FIFO queue (its name gets .fifo).")]
    pub(crate) fifo: bool,
    #[spec(default = false, doc = "Content-based deduplication (FIFO only).")]
    pub(crate) content_dedup: bool,
    #[spec(doc = "\"auto\" or the name of another queue of this block.")]
    pub(crate) dlq: Option<String>,
    #[spec(doc = "Receives before a message is dead-lettered (needs dlq).")]
    pub(crate) max_receives: Option<i64>,
    #[spec(doc = "Visibility timeout, seconds.")]
    pub(crate) visibility: Option<i64>,
    #[spec(doc = "Delivery delay, seconds.")]
    pub(crate) delay: Option<i64>,
    #[spec(doc = "Message retention, seconds.")]
    pub(crate) retention: Option<i64>,
    #[spec(doc = "Long-poll wait, seconds.")]
    pub(crate) receive_wait: Option<i64>,
    #[spec(doc = "Largest message, bytes.")]
    pub(crate) max_size: Option<i64>,
    #[spec(doc = "Tags.")]
    pub(crate) tags: BTreeMap<String, String>,
}

#[derive(Clone, Debug, Default, Spec)]
pub(crate) struct Topic {
    #[spec(label)]
    pub(crate) name: String,
    #[spec(doc = "Tags.")]
    pub(crate) tags: BTreeMap<String, String>,
    #[spec(block, doc = "A subscription: exactly one of queue, lambda or http.")]
    pub(crate) subscribe: Vec<Subscription>,
}

#[derive(Clone, Debug, Default, Spec)]
pub(crate) struct Subscription {
    #[spec(doc = "A queue of this block.")]
    pub(crate) queue: Option<String>,
    #[spec(doc = "A function of this block.")]
    pub(crate) lambda: Option<String>,
    #[spec(doc = "An http(s) endpoint.")]
    pub(crate) http: Option<String>,
    #[spec(doc = "An SNS filter policy, JSON.")]
    pub(crate) filter: Option<String>,
    #[spec(default = false, doc = "Raw message delivery.")]
    pub(crate) raw: bool,
}

#[derive(Clone, Debug, Default, Spec)]
pub(crate) struct Table {
    #[spec(label)]
    pub(crate) name: String,
    #[spec(doc = "The key: \"pk:S\" or \"pk:S sk:N\" (types S, N or B).")]
    pub(crate) key: String,
    #[spec(doc = "The attribute holding each item's expiry time.")]
    pub(crate) ttl: Option<String>,
    #[spec(doc = "Refuse to delete the table.")]
    pub(crate) deletion_protection: Option<bool>,
    #[spec(doc = "Tags.")]
    pub(crate) tags: BTreeMap<String, String>,
    #[spec(block, doc = "A global secondary index.")]
    pub(crate) gsi: Vec<Index>,
    #[spec(
        block,
        doc = "A local secondary index (its partition key is the table's)."
    )]
    pub(crate) lsi: Vec<Index>,
}

#[derive(Clone, Debug, Default, Spec)]
pub(crate) struct Index {
    #[spec(label)]
    pub(crate) name: String,
    #[spec(doc = "The index's key, in the table's shorthand.")]
    pub(crate) key: String,
    #[spec(doc = "ALL (the default), KEYS_ONLY or INCLUDE.")]
    pub(crate) projection: Option<String>,
    #[spec(doc = "The attributes an INCLUDE projection carries.")]
    pub(crate) include: Vec<String>,
}

#[derive(Clone, Debug, Default, Spec)]
pub(crate) struct Function {
    #[spec(label)]
    pub(crate) name: String,
    #[spec(doc = "The runtime; provided.al2023 (a bootstrap in code) when left out.")]
    pub(crate) runtime: Option<String>,
    #[spec(doc = "The handler, for runtimes that take one.")]
    pub(crate) handler: Option<String>,
    #[spec(
        doc = "A local directory with the function's code, relative to doze.hcl. After an edit, `doze sync` deploys it."
    )]
    pub(crate) code: String,
    #[spec(doc = "Environment variables.")]
    pub(crate) env: BTreeMap<String, String>,
    #[spec(doc = "Timeout, seconds.")]
    pub(crate) timeout: Option<i64>,
    #[spec(doc = "Memory, MB.")]
    pub(crate) memory: Option<i64>,
    #[spec(doc = "Retries of an asynchronous invocation (0 to 2).")]
    pub(crate) retries: Option<i64>,
    #[spec(doc = "Tags.")]
    pub(crate) tags: BTreeMap<String, String>,
    #[spec(block, doc = "Where a failed asynchronous invocation goes.")]
    pub(crate) dlq: Vec<Destination>,
    #[spec(
        block,
        doc = "Where a successful asynchronous invocation's result goes."
    )]
    pub(crate) on_success: Vec<Destination>,
    #[spec(block, doc = "Where a failed asynchronous invocation's result goes.")]
    pub(crate) on_failure: Vec<Destination>,
    #[spec(block, doc = "A queue of this block that invokes the function.")]
    pub(crate) trigger: Vec<Trigger>,
}

#[derive(Clone, Debug, Default, Spec)]
pub(crate) struct Destination {
    #[spec(doc = "A queue of this block.")]
    pub(crate) queue: Option<String>,
    #[spec(doc = "A topic of this block.")]
    pub(crate) topic: Option<String>,
    #[spec(doc = "A function of this block.")]
    pub(crate) lambda: Option<String>,
}

#[derive(Clone, Debug, Default, Spec)]
pub(crate) struct Trigger {
    #[spec(doc = "A queue of this block.")]
    pub(crate) queue: String,
    #[spec(doc = "Messages per invocation.")]
    pub(crate) batch: Option<i64>,
    #[spec(doc = "Whether the trigger runs.")]
    pub(crate) enabled: Option<bool>,
}

#[derive(Clone, Debug, Default, Spec)]
pub(crate) struct Rule {
    #[spec(label)]
    pub(crate) name: String,
    #[spec(doc = "The event bus; the default bus when left out.")]
    pub(crate) bus: Option<String>,
    #[spec(doc = "An event pattern, JSON.")]
    pub(crate) pattern: Option<String>,
    #[spec(doc = "A schedule: rate(...) or cron(...).")]
    pub(crate) schedule: Option<String>,
    #[spec(doc = "Whether the rule runs.")]
    pub(crate) enabled: Option<bool>,
    #[spec(doc = "\"queue:name\", \"topic:name\" or \"lambda:name\", each of this block.")]
    pub(crate) targets: Vec<String>,
}

#[derive(Clone, Debug, Default, Spec)]
pub(crate) struct Key {
    #[spec(label)]
    pub(crate) name: String,
    #[spec(doc = "The key spec; SYMMETRIC_DEFAULT when left out.")]
    pub(crate) spec: Option<String>,
    #[spec(doc = "The key usage; ENCRYPT_DECRYPT when left out.")]
    pub(crate) usage: Option<String>,
    #[spec(doc = "A description.")]
    pub(crate) description: Option<String>,
    #[spec(default = false, doc = "Rotate the key yearly.")]
    pub(crate) rotation: bool,
    #[spec(doc = "Tags.")]
    pub(crate) tags: BTreeMap<String, String>,
}

#[derive(Clone, Debug, Default, Spec)]
pub(crate) struct Secret {
    #[spec(label)]
    pub(crate) name: String,
    #[spec(
        doc = "The secret's value, as text. A binary secret is made with the AWS CLI or an SDK, not here."
    )]
    pub(crate) value: String,
    #[spec(doc = "A description.")]
    pub(crate) description: Option<String>,
    #[spec(
        default = false,
        doc = "Does nothing, and is accepted so that older files still load: the declared value is always written when its declaration changes."
    )]
    #[expect(
        dead_code,
        reason = "read by the schema only: a stack has no 'stomp' to guard"
    )]
    pub(crate) force: bool,
    #[spec(doc = "Tags.")]
    pub(crate) tags: BTreeMap<String, String>,
}

#[derive(Clone, Debug, Default, Spec)]
pub(crate) struct Parameter {
    #[spec(label)]
    pub(crate) name: String,
    #[spec(doc = "The parameter's value.")]
    pub(crate) value: String,
    #[spec(rename = "type", doc = "String (the default) or StringList.")]
    pub(crate) kind: Option<String>,
    #[spec(doc = "A description.")]
    pub(crate) description: Option<String>,
    #[spec(
        default = false,
        doc = "Does nothing, and is accepted so that older files still load: the declared value is always written when its declaration changes."
    )]
    #[expect(
        dead_code,
        reason = "read by the schema only: a stack has no 'stomp' to guard"
    )]
    pub(crate) force: bool,
    #[spec(doc = "Tags.")]
    pub(crate) tags: BTreeMap<String, String>,
}

#[derive(Clone, Debug, Default, Spec)]
pub(crate) struct StateMachine {
    #[spec(label)]
    pub(crate) name: String,
    #[spec(doc = "The States Language document: a heredoc, or file(\"./flow.asl.json\").")]
    pub(crate) definition: String,
    #[spec(
        doc = "The role it runs as (an ARN). Left out, it gets one of its own, `doze-<name>`, which is allowed nothing: allow it what the \
               definition calls before iam = enforce."
    )]
    pub(crate) role: Option<String>,
    #[spec(rename = "type", doc = "STANDARD (the default) or EXPRESS.")]
    pub(crate) kind: Option<String>,
    #[spec(doc = "Tags.")]
    pub(crate) tags: BTreeMap<String, String>,
}
