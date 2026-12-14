//! One owner per behaviour: a behaviour the services share is written once, in the crate that owns it, and every other crate
//! calls that owner. This test refuses the copies coming back: each rule names a pattern of a hand-made copy and the only
//! files where it may appear.

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::{Path, PathBuf};

    /// A pattern refused under `crates/`, the files (paths from the repository root, or folder prefixes) that own it, and why.
    struct Rule {
        pattern: &'static str,
        owners: &'static [&'static str],
        why: &'static str,
    }

    const RULES: &[Rule] = &[
        Rule {
            pattern: "starts_with(\"no service",
            owners: &[],
            why: "a call to a service that is not running is told by aws_peers::not_running, not by its words",
        },
        Rule {
            pattern: "\"RoleSessionName\"",
            owners: &[
                "crates/aws-peers/src/role_sessions.rs",
                "crates/aws-peers/src/summary",
                "crates/aws-iam/",
            ],
            why: "a service's role session is made by aws_peers::role_sessions",
        },
        Rule {
            pattern: "getrandom::",
            owners: &["crates/aws-seal/src/random.rs"],
            why: "randomness is drawn through aws_seal::random, which fails rather than make an id that could collide",
        },
        Rule {
            pattern: "\"DetailType\": ",
            owners: &[
                "crates/aws-peers/src/event_bus.rs",
                "crates/aws-eventbridge/",
            ],
            why: "an event is put on a bus from another service by aws_peers::event_bus",
        },
        Rule {
            pattern: "splitn(6, ':')",
            // SNS answers a bad ARN with AWS's recorded words, which count the fields; a policy's ARN pattern is matched field by
            // field with wildcards; an API Gateway integration URI is no resource ARN (its fifth field is a service).
            owners: &[
                "crates/aws-core/src/arn.rs",
                "crates/aws-sns/src/arn.rs",
                "crates/aws-iam-policy/",
                "crates/aws-apigateway/src/plane/aws.rs",
            ],
            why: "an ARN is read by aws_core::arn::Arn",
        },
        Rule {
            pattern: "split(':').nth(",
            // An S3 event name (`s3:ObjectCreated:Put`) is split on colons too, and is no ARN.
            owners: &[
                "crates/aws-core/src/arn.rs",
                "crates/aws-console/src/resources/says/s3.rs",
            ],
            why: "an ARN's fields are read by aws_core::arn::Arn",
        },
        Rule {
            pattern: "\".000Z\"",
            owners: &["crates/aws-core/src/time.rs"],
            why: "a time is written by aws_core::time, in each of its forms",
        },
        Rule {
            pattern: "\"Key\": k, \"Value\": v",
            // A SAM template's tag values are JSON values as written, not text.
            owners: &[
                "crates/aws-wire/src/tags.rs",
                "crates/aws-cloudformation/src/transform/sam.rs",
            ],
            why: "a tag is written by aws_wire::tags",
        },
        Rule {
            pattern: "\"ap-northeast-3\"",
            owners: &["crates/aws-core/src/regions.rs"],
            why: "the Regions of AWS are listed once, in aws_core::regions",
        },
        Rule {
            pattern: "Keyed::new(",
            owners: &["crates/aws-actor/"],
            why: "a service's actors are made by aws_actor::Driver",
        },
        Rule {
            pattern: "keys_on_disk()",
            owners: &["crates/aws-actor/"],
            why: "the regions a service keeps on disk are listed by aws_actor::Driver::regions",
        },
        Rule {
            pattern: "Owner::new(",
            // A deadline's settle is made before the driver it belongs beside, so it holds an owner of its own (an owner keeps
            // nothing but the service's name and tasks).
            owners: &[
                "crates/aws-actor/",
                "crates/aws-dynamodb/src/lib.rs",
                "crates/aws-lambda/src/durable/run.rs",
            ],
            why: "what follows an actor's answer is the driver's (aws_actor::Driver::owner)",
        },
        Rule {
            pattern: "enum DataAsk",
            // Lambda's emptying carries how long new code is left alone, and its reset names the processes to end.
            owners: &["crates/aws-actor/", "crates/aws-lambda/src/storage.rs"],
            why: "a data question is aws_actor::DataAsk, asked of every region by aws_actor::Driver",
        },
        Rule {
            pattern: "oneshot::Sender<DataReply>",
            owners: &["crates/aws-actor/"],
            why: "a data question travels in aws_actor::DataCall",
        },
        Rule {
            pattern: "compact_off_loop()",
            // DynamoDB and SQS write through a disk of their own, and S3's file is always open.
            owners: &[
                "crates/aws-actor/src/store.rs",
                "crates/aws-dynamodb/src/",
                "crates/aws-sqs/src/",
                "crates/aws-s3/src/data.rs",
            ],
            why: "a service's file is compacted by aws_actor::store::compact",
        },
        Rule {
            pattern: "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/\"",
            // IAM draws a secret key's characters from the same alphabet: a set of characters, not an encoding.
            owners: &[
                "crates/aws-core/src/base64.rs",
                "crates/aws-iam/src/keys.rs",
            ],
            why: "base64 is aws_core::base64 (encode, decode), in services and tests alike",
        },
        Rule {
            pattern: "e.code.contains(\"Throttl\")",
            owners: &[],
            why: "whether a failed delivery may pass on a retry is aws_wire::ApiError::may_pass",
        },
        Rule {
            pattern: "duration_since(std::time::UNIX_EPOCH)",
            // S3's staging files and the container engine's run label are named with the nanosecond the run began: a name, not a time.
            owners: &[
                "crates/aws-core/src/time.rs",
                "crates/aws-s3/src/blob.rs",
                "crates/aws-containers/src/lazy.rs",
            ],
            why: "the wall clock is read by aws_core::time::now_ms (and now_secs); a service's time is its doze_runtime::Clock",
        },
        Rule {
            pattern: "duration_since(UNIX_EPOCH)",
            owners: &[],
            why: "the wall clock is read by aws_core::time::now_ms (and now_secs); a service's time is its doze_runtime::Clock",
        },
        Rule {
            pattern: "const HOME_REGION: &str",
            owners: &["crates/aws-core/src/regions.rs"],
            why: "the region kept in a service's own directory is aws_core::regions::HOME",
        },
        Rule {
            pattern: "const HOME: &str",
            owners: &["crates/aws-core/src/regions.rs"],
            why: "the region kept in a service's own directory is aws_core::regions::HOME",
        },
        Rule {
            pattern: "unwrap_or(\"000000000000\")",
            owners: &[],
            why: "a record without its account is the configured account's, or aws_core::account::DEFAULT where none is configured",
        },
        Rule {
            pattern: "fn settle_data(",
            owners: &[],
            why: "a data question's write is waited for and its file compacted by aws_actor::store::settle",
        },
        Rule {
            pattern: "fn write_and_compact(",
            // DynamoDB stages its pending writes and its tables' records into one write first.
            owners: &["crates/aws-dynamodb/src/storage.rs"],
            why: "a data question's write is waited for and its file compacted by aws_actor::store::settle",
        },
        Rule {
            pattern: "a failed write is the writer's to report",
            owners: &[],
            why: "a reset or an emptying answers only once it is on disk (aws_actor::store::settle): a failed write is its answer",
        },
        Rule {
            pattern: "fn tally<",
            owners: &["crates/aws-actor/src/store.rs"],
            why: "records are counted by aws_actor::store::tally",
        },
        Rule {
            pattern: "from_str(&call.body)",
            // The gateway reads a held call's input back to answer it again. DynamoDB Streams, API Gateway and CloudFormation
            // still parse the body a second time: they are the reader's remaining work, and leave this list as they move.
            owners: &[
                "crates/aws-gateway/src/held.rs",
                "crates/aws-dynamodb-streams/src/lib.rs",
                "crates/aws-apigateway/src/",
                "crates/aws-cloudformation/src/",
            ],
            why: "a handler reads the decoded request through aws_wire::input::In; parsing the body again is a second reader",
        },
        Rule {
            pattern: "body(&call.body)",
            // DynamoDB still parses the body a second time; it leaves this list when it moves.
            owners: &["crates/aws-dynamodb/src/core.rs"],
            why: "a handler reads the decoded request through aws_wire::input::In; parsing the body again is a second reader",
        },
        Rule {
            pattern: "pub fn set_endpoint(",
            owners: &[],
            why: "where the server is reached is told once, to the bus (aws_peers::Peers::set_address), and every service asks it; none keeps its own, or learns it from a call",
        },
        Rule {
            pattern: "x-doze-source-arn\"",
            owners: &["crates/aws-wire/src/service.rs"],
            why: "the source-ARN header is named by aws_wire::service::SOURCE_ARN_HEADER, which the gateway drops from outside requests",
        },
        Rule {
            pattern: "mod req;",
            // The three services whose request copy is not yet gone.
            owners: &[
                "crates/aws-dynamodb/src/lib.rs",
                "crates/aws-apigateway/src/lib.rs",
                "crates/aws-cloudformation/src/lib.rs",
            ],
            why: "a service's request is read through aws_wire::input::In, not a request type of its own",
        },
    ];

    fn sources(dir: &Path, out: &mut Vec<PathBuf>) {
        let Ok(entries) = fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if path.is_dir() {
                // The generated model crates, fuzz workspaces and the console's bundle hold no service code; a test may speak to a
                // service as any client does.
                let skipped = ["target", "web-dist", "tests", "fuzz"].contains(&name.as_ref());
                if !(name.starts_with("aws-model-") || skipped) {
                    sources(&path, out);
                }
            } else if name.ends_with(".rs") && name != "tests.rs" {
                out.push(path);
            }
        }
    }

    #[test]
    fn shared_behaviours_have_one_owner() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
        let mut files = Vec::new();
        sources(&root.join("crates"), &mut files);
        assert!(files.len() > 100, "the crates were not found");
        let mut found = Vec::new();
        for file in &files {
            let Ok(text) = fs::read_to_string(file) else {
                continue;
            };
            let rel = file
                .strip_prefix(&root)
                .unwrap_or(file)
                .to_string_lossy()
                .replace('\\', "/");
            for rule in RULES {
                if text.contains(rule.pattern) && !rule.owners.iter().any(|o| rel.starts_with(o)) {
                    found.push(format!("{rel}: `{}`: {}", rule.pattern, rule.why));
                }
            }
        }
        assert!(
            found.is_empty(),
            "copies of a shared behaviour:\n{}",
            found.join("\n")
        );
    }
}
