//! ECS task definitions: every revision of every family, a revision's page (its containers) and the deregister.

use super::super::Format::{Json, Mono, Named, Number, Pairs, Text as Plain, Time};
use super::super::{
    Delete, Kind, List, Options, Param, ParamKind, Shape, Step, Sub, Tags, Text, Write, col,
    col_or, field, op, state,
};

/// What a tag call names: this revision, by its ARN.
const ARN: &str = r#"{"resourceArn":"arn:aws:ecs:{region}:{account}:task-definition/{name}"}"#;
/// The revision, as `DescribeTaskDefinition` takes it (`family:revision`).
const DESCRIBE: &str = r#"{"taskDefinition":"{name}"}"#;

/// Active revisions, or deregistered ones (which run no new task but stay readable).
const STATUS: Param = Param::member(
    "status",
    "Status",
    ParamKind::Select,
    Options::Fixed(&[("ACTIVE", "Active"), ("INACTIVE", "Deregistered")]),
    "status",
)
.or("ACTIVE");

pub(super) const DEFINITIONS: Kind = Kind {
    id: "definitions",
    title: "Task definitions",
    one: "task definition",
    about: "A task definition says which containers a task runs: images, commands, ports, environment, secrets and logs.",
    members: &["taskDefinition"],
    list: List {
        step: Step::new(
            "ListTaskDefinitions",
            r#"{"maxResults":100,"nextToken":"{token}"}"#,
        ),
        items: "taskDefinitionArns",
        item_as: "taskDefinitionArn",
        token_out: "nextToken",
        id: "taskDefinitionArn",
        name: Text::after("taskDefinitionArn", ":task-definition/"),
        label: None,
        split: None,
    },
    elsewhere: "A task definition is registered with the AWS CLI, an SDK or a deploy tool; each register makes a new revision.",
    each: &[Step::new("DescribeTaskDefinition", DESCRIBE)],
    columns: &[
        state("Status", "taskDefinition.status", Plain),
        col(
            "Compatible with",
            "taskDefinition.requiresCompatibilities",
            Pairs,
        ),
        col("Network mode", "taskDefinition.networkMode", Mono),
        col("CPU", "taskDefinition.cpu", Plain),
        col("Memory", "taskDefinition.memory", Plain),
        col("Registered", "taskDefinition.registeredAt", Time),
    ],
    detail: &[Step::new(
        "DescribeTaskDefinition",
        r#"{"taskDefinition":"{name}","include":["TAGS"]}"#,
    )],
    fields: &[
        field("ARN", "taskDefinition.taskDefinitionArn", Mono),
        field("Family", "taskDefinition.family", Mono),
        field("Revision", "taskDefinition.revision", Number),
        field("Status", "taskDefinition.status", Plain),
        field(
            "Compatible with",
            "taskDefinition.requiresCompatibilities",
            Pairs,
        ),
        field("Network mode", "taskDefinition.networkMode", Mono),
        field("CPU", "taskDefinition.cpu", Plain),
        field("Memory", "taskDefinition.memory", Plain),
        field("Task role", "taskDefinition.taskRoleArn", Mono),
        field("Execution role", "taskDefinition.executionRoleArn", Mono),
        field("Registered", "taskDefinition.registeredAt", Time),
        field(
            "Containers, as registered",
            "taskDefinition.containerDefinitions",
            Json,
        ),
        field("Volumes, as registered", "taskDefinition.volumes", Json),
    ],
    subs: &[Sub {
        title: "Containers",
        step: Step::answered("DescribeTaskDefinition"),
        items: "taskDefinition.containerDefinitions",
        item_as: "name",
        columns: &[
            col("Name", "name", Mono),
            col("Image", "image", Mono),
            // ECS takes a container that does not say as essential.
            col_or(
                "Essential",
                "essential",
                Named(&[("true", "Yes"), ("false", "No")]),
                "Yes",
            ),
            col("Command", "command", Pairs),
            col("Memory", "memory", Number),
            col("Logs", "logConfiguration.logDriver", Plain),
        ],
        link: None,
        more: "",
        add: None,
    }],
    delete: Some(Delete {
        verb: "Deregister",
        step: Step::new("DeregisterTaskDefinition", DESCRIBE),
        words: "A deregistered revision starts no new task or service; tasks running it go on, and it stays readable.",
    }),
    tags: Some(Tags::new(
        Step::new("ListTagsForResource", ARN),
        "tags",
        Shape::Pairs("key", "value"),
        Write::Delta {
            add: op("TagResource", ARN),
            at: "tags",
            remove: op("UntagResource", ARN),
            keys: "tagKeys",
        },
    )),
    params: &[STATUS],
    ..Kind::BARE
};
