//! What lets the block's own connections work under `iam = "enforce"`: the policies a person would write in AWS for them. A queue or
//! topic something of the block sends to gets a policy naming that sender; a function something of the block invokes gets a
//! permission for it; and a function or state machine gets a role, which for a function allows what its triggers, dead-letter queue
//! and destinations need and its logs. Nothing else is allowed: what a function's own code calls, and anything the block does not
//! connect, is refused until someone allows it.

use std::collections::BTreeMap;

use serde_json::{Map, Value, json};

use super::spec::{AwsSpec, Destination, Function};
use super::template::{Resources, arn, id, queue_name, resource};

/// Who may send to a queue or a topic, or invoke a function, of the block.
#[derive(Default)]
struct Senders {
    /// By the receiver's kind and label: the sending service and the ARN it sends for.
    to: BTreeMap<(&'static str, String), Vec<(&'static str, Value)>>,
}

impl Senders {
    fn add(&mut self, kind: &'static str, name: &str, service: &'static str, source: &Value) {
        let from = self.to.entry((kind, name.to_owned())).or_default();
        if !from.iter().any(|(s, v)| *s == service && v == source) {
            from.push((service, source.clone()));
        }
    }
}

/// A policy or permission: it goes with the connection it is for, so it is not kept when that leaves doze.hcl.
fn passing(kind: &str, props: Value) -> Value {
    json!({ "Type": kind, "Properties": props })
}

fn senders(s: &AwsSpec) -> Senders {
    let mut all = Senders::default();
    for t in &s.topic {
        let source = json!({ "Ref": id("Topic", &t.name) });
        for sub in &t.subscribe {
            if let Some(q) = &sub.queue {
                all.add("Queue", q, "sns.amazonaws.com", &source);
            } else if let Some(f) = &sub.lambda {
                all.add("Function", f, "sns.amazonaws.com", &source);
            }
        }
    }
    for x in &s.rule {
        let source = arn("Rule", &x.name);
        for t in &x.targets {
            let kind = match t.split_once(':') {
                Some(("queue", _)) => "Queue",
                Some(("topic", _)) => "Topic",
                Some(("lambda", _)) => "Function",
                _ => continue,
            };
            let name = t.split_once(':').map_or("", |(_, n)| n);
            all.add(kind, name, "events.amazonaws.com", &source);
        }
    }
    for b in &s.bucket {
        // The bucket's ARN in words: the bucket is made after these, as S3 asks whether it may send when it is told to.
        let source = Value::from(bucket_arn(&b.name));
        for n in &b.notify {
            if let Some(q) = &n.queue {
                all.add("Queue", q, "s3.amazonaws.com", &source);
            } else if let Some(t) = &n.topic {
                all.add("Topic", t, "s3.amazonaws.com", &source);
            } else if let Some(f) = &n.lambda {
                all.add("Function", f, "s3.amazonaws.com", &source);
            }
        }
    }
    all
}

fn bucket_arn(name: &str) -> String {
    format!("arn:aws:s3:::{name}")
}

/// Adds the policies and permissions of the block's connections, and makes each bucket wait for those of its notifications.
pub(crate) fn connections(r: &mut Resources, s: &AwsSpec) {
    // By bucket ARN: what must be there before it.
    let mut first: BTreeMap<String, Vec<Value>> = BTreeMap::new();
    for ((kind, name), from) in senders(s).to {
        let receiver = id(kind, &name);
        if kind == "Function" {
            for (i, (service, source)) in from.iter().enumerate() {
                let permission = format!("{receiver}Permission{i}");
                wait(&mut first, source, &permission);
                r.insert(
                    permission,
                    passing(
                        "AWS::Lambda::Permission",
                        json!({
                            "FunctionName": { "Ref": receiver },
                            "Action": "lambda:InvokeFunction",
                            "Principal": service,
                            "SourceArn": source,
                        }),
                    ),
                );
            }
            continue;
        }
        let (resource_type, member, action, on) = if kind == "Queue" {
            (
                "AWS::SQS::QueuePolicy",
                "Queues",
                "sqs:SendMessage",
                arn("Queue", &name),
            )
        } else {
            (
                "AWS::SNS::TopicPolicy",
                "Topics",
                "sns:Publish",
                json!({ "Ref": receiver }),
            )
        };
        let policy = format!("{receiver}Policy");
        let mut statements = Vec::new();
        for (service, source) in &from {
            wait(&mut first, source, &policy);
            statements.push(json!({
                "Effect": "Allow",
                "Principal": { "Service": service },
                "Action": action,
                "Resource": on,
                "Condition": { "ArnEquals": { "aws:SourceArn": source } },
            }));
        }
        let mut props = Map::new();
        props.insert(member.into(), json!([{ "Ref": receiver }]));
        props.insert(
            "PolicyDocument".into(),
            json!({ "Version": "2012-10-17", "Statement": statements }),
        );
        r.insert(policy, passing(resource_type, props.into()));
    }
    for b in &s.bucket {
        if let Some(needed) = first.remove(&bucket_arn(&b.name))
            && let Some(o) = r
                .get_mut(&id("Bucket", &b.name))
                .and_then(Value::as_object_mut)
        {
            o.insert("DependsOn".into(), needed.into());
        }
    }
}

/// Notes that the bucket `source` names, if it is one, waits for the resource `on`.
fn wait(first: &mut BTreeMap<String, Vec<Value>>, source: &Value, on: &str) {
    if let Some(bucket) = source.as_str() {
        first.entry(bucket.to_owned()).or_default().push(on.into());
    }
}

/// The name of the role a block's function or state machine runs as, so that a person can find it and allow it more: `doze-` and the
/// label, cut to IAM's 64 characters with the label's hash when it is longer.
pub(crate) fn role_name(kind: &str, name: &str) -> String {
    let whole = format!("doze-{name}");
    if whole.len() <= 64 {
        return whole;
    }
    let hash = id(kind, name);
    let hash = hash.get(hash.len().saturating_sub(8)..).unwrap_or_default();
    let start: String = whole.chars().take(55).collect();
    format!("{start}-{hash}")
}

fn allow(actions: &[&str], on: Value) -> Value {
    json!({ "Effect": "Allow", "Action": actions, "Resource": on })
}

/// Adds the role `service` assumes for the block's `kind` called `name`, allowed `statements`; what to give as the role's ARN.
fn role(
    r: &mut Resources,
    (kind, name): (&str, &str),
    service: &str,
    statements: Vec<Value>,
) -> Value {
    let role = format!("{}Role", id(kind, name));
    let mut p = Map::new();
    p.insert("RoleName".into(), role_name(kind, name).into());
    p.insert(
        "AssumeRolePolicyDocument".into(),
        json!({
            "Version": "2012-10-17",
            "Statement": [{
                "Effect": "Allow",
                "Principal": { "Service": service },
                "Action": "sts:AssumeRole",
            }],
        }),
    );
    if !statements.is_empty() {
        p.insert(
            "Policies".into(),
            json!([{
                "PolicyName": "doze",
                "PolicyDocument": { "Version": "2012-10-17", "Statement": statements },
            }]),
        );
    }
    r.insert(role.clone(), resource("AWS::IAM::Role", p));
    json!({ "Fn::GetAtt": [role, "Arn"] })
}

/// The ARN of something of this account and Region in words, so that two functions that send to each other are no circle.
fn named(service: &str, resource: &str) -> Value {
    json!({ "Fn::Sub": format!("arn:aws:{service}:${{AWS::Region}}:${{AWS::AccountId}}:{resource}") })
}

/// The role a declared function runs as.
pub(crate) fn function_role(r: &mut Resources, f: &Function, s: &AwsSpec) -> Value {
    let queue = |name: &str| {
        let real = s.queue.iter().find(|q| q.name == name);
        named("sqs", &real.map_or_else(|| name.to_owned(), queue_name))
    };
    let mut allowed = vec![allow(
        &[
            "logs:CreateLogGroup",
            "logs:CreateLogStream",
            "logs:PutLogEvents",
        ],
        "*".into(),
    )];
    for t in &f.trigger {
        allowed.push(allow(
            &[
                "sqs:ReceiveMessage",
                "sqs:DeleteMessage",
                "sqs:GetQueueAttributes",
            ],
            queue(&t.queue),
        ));
    }
    let sends = |d: &Destination| {
        if let Some(q) = &d.queue {
            Some(allow(&["sqs:SendMessage"], queue(q)))
        } else if let Some(t) = &d.topic {
            Some(allow(&["sns:Publish"], named("sns", t)))
        } else {
            let f = d.lambda.as_ref()?;
            let on = named("lambda", &format!("function:{f}"));
            Some(allow(&["lambda:InvokeFunction"], on))
        }
    };
    for d in f.dlq.iter().chain(&f.on_success).chain(&f.on_failure) {
        allowed.extend(sends(d));
    }
    role(r, ("Function", &f.name), "lambda.amazonaws.com", allowed)
}

/// The role a declared state machine runs as when it names none: it may be assumed, and is allowed nothing.
pub(crate) fn machine_role(r: &mut Resources, name: &str) -> Value {
    role(
        r,
        ("StateMachine", name),
        "states.amazonaws.com",
        Vec::new(),
    )
}
