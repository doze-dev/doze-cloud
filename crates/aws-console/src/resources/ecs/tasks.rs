//! ECS tasks, a cluster at a time: the list (running, or stopped), a task's page (its containers, and a tab of what they wrote
//! to CloudWatch Logs) and the stop.

use super::super::Format::{After, Mono, Number, Tail, Text as Plain, Time};
use super::super::{
    Deep, Delete, Field, Kind, LinkTo, List, Options, Param, ParamKind, Shape, Step, Sub, Tags,
    Text, Write, col, field, op, ops, state,
};
use super::services::TO_DEFINITION;
use super::{CLUSTER, no_cluster};

/// What a tag call names: this task, by its ARN (`task/<cluster>/<id>`).
const ARN: &str = r#"{"resourceArn":"arn:aws:ecs:{region}:{account}:task/{name}"}"#;
/// The task, as `DescribeTasks` takes it.
const DESCRIBE: &str = r#"{"cluster":"{name:head}","tasks":["{name:last}"]}"#;

const IN_CLUSTER: &[LinkTo] = &[LinkTo {
    service: "ecs",
    kind: "clusters",
    after: "",
    when: None,
}];
/// Running tasks, or stopped ones (ECS keeps a stopped task for a while).
const STATUS: Param = Param::member(
    "status",
    "Status",
    ParamKind::Select,
    Options::Fixed(&[("RUNNING", "Running"), ("STOPPED", "Stopped")]),
    "desiredStatus",
)
.or("RUNNING");

pub(super) const TASKS: Kind = Kind {
    id: "tasks",
    title: "Tasks",
    one: "task",
    about: "A task is a task definition's containers, run together on the container engine until the essential ones exit or it is stopped.",
    members: &["task", "taskArn"],
    list: List {
        step: Step::new("ListTasks", r#"{"maxResults":100,"nextToken":"{token}"}"#),
        items: "taskArns",
        item_as: "taskArn",
        token_out: "nextToken",
        id: "taskArn",
        name: Text::after("taskArn", ":task/"),
        label: None,
        split: None,
    },
    elsewhere: "A task is started with RunTask (the AWS CLI, an SDK, a deploy tool) or by a service.",
    each: &[Step::new("DescribeTasks", DESCRIBE)],
    columns: &[
        state("Status", "tasks.0.lastStatus", Plain),
        col(
            "Task definition",
            "tasks.0.taskDefinitionArn",
            After(":task-definition/"),
        ),
        col("Started by", "tasks.0.group", Mono),
        col("Launch type", "tasks.0.launchType", Plain),
        col("Started", "tasks.0.startedAt", Time),
    ],
    detail: &[Step::new("DescribeTasks", DESCRIBE)],
    fields: &[
        field("ARN", "tasks.0.taskArn", Mono),
        field("Status", "tasks.0.lastStatus", Plain),
        field("Desired status", "tasks.0.desiredStatus", Plain),
        Field {
            link: IN_CLUSTER,
            ..field("Cluster", "tasks.0.clusterArn", Tail)
        },
        Field {
            link: TO_DEFINITION,
            ..field(
                "Task definition",
                "tasks.0.taskDefinitionArn",
                After(":task-definition/"),
            )
        },
        field("Group", "tasks.0.group", Mono),
        field("Launch type", "tasks.0.launchType", Plain),
        field("CPU", "tasks.0.cpu", Plain),
        field("Memory", "tasks.0.memory", Plain),
        field("Health", "tasks.0.healthStatus", Plain),
        field("Started by", "tasks.0.startedBy", Mono),
        field("Created", "tasks.0.createdAt", Time),
        field("Started", "tasks.0.startedAt", Time),
        field("Stopped", "tasks.0.stoppedAt", Time),
        field("Stop code", "tasks.0.stopCode", Plain),
        field("Stopped reason", "tasks.0.stoppedReason", Plain),
    ],
    subs: &[Sub {
        title: "Containers",
        step: Step::answered("DescribeTasks"),
        items: "tasks.0.containers",
        item_as: "name",
        columns: &[
            col("Name", "name", Mono),
            state("Status", "lastStatus", Plain),
            col("Image", "image", Mono),
            state("Health", "healthStatus", Plain),
            col("Exit code", "exitCode", Number),
            col("Reason", "reason", Plain),
            col("Address", "networkInterfaces.0.privateIpv4Address", Mono),
        ],
        link: None,
        more: "",
        add: None,
    }],
    delete: Some(Delete {
        verb: "Stop",
        step: Step::new(
            "StopTask",
            r#"{"cluster":"{name:head}","task":"{name:last}","reason":"Stopped in the console"}"#,
        ),
        words: "Stopping sends each container SIGTERM, then SIGKILL after its stop timeout. A service starts a task in its place.",
    }),
    // The task's containers, and the log configuration of each in its task definition; the events are read through the log
    // group (its Search tab's `FilterLogEvents`).
    deep: &[Deep {
        id: "logs",
        title: "Logs",
        ops: &[
            op("DescribeTasks", DESCRIBE),
            ops::free("DescribeTaskDefinition"),
        ],
    }],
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
    confirm: "stop",
    calm: &[no_cluster("ListTasks", r#"{"taskArns":[]}"#)],
    params: &[CLUSTER, STATUS],
    ..Kind::BARE
};
