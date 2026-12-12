//! ECS services, a cluster at a time: the list, a service's page (its deployments, events and tasks), and the delete.

use super::super::Format::{After, Json, Mono, Number, Tail, Text as Plain, Time};
use super::super::{
    Delete, Field, Kind, LinkTo, List, Shape, Step, Sub, Tags, Text, Write, col, field, op, state,
};
use super::{CLUSTER, no_cluster};

/// What a tag call names: this service, by its ARN (`service/<cluster>/<name>`).
const ARN: &str = r#"{"resourceArn":"arn:aws:ecs:{region}:{account}:service/{name}"}"#;
/// The service, as `DescribeServices` takes it.
const DESCRIBE: &str = r#"{"cluster":"{name:head}","services":["{name:last}"]}"#;

/// The cluster a service is in.
const IN_CLUSTER: &[LinkTo] = &[LinkTo {
    service: "ecs",
    kind: "clusters",
    after: "",
    when: None,
}];
/// The task definition a service runs (`family:revision`).
pub(super) const TO_DEFINITION: &[LinkTo] = &[LinkTo {
    service: "ecs",
    kind: "definitions",
    after: ":task-definition/",
    when: None,
}];

pub(super) const SERVICES: Kind = Kind {
    id: "services",
    title: "Services",
    one: "service",
    about: "A service keeps a number of tasks running, replaces those that stop, and answers by its name on its cluster's network.",
    members: &["service", "serviceName"],
    list: List {
        step: Step::new(
            "ListServices",
            r#"{"maxResults":100,"nextToken":"{token}"}"#,
        ),
        items: "serviceArns",
        item_as: "serviceArn",
        token_out: "nextToken",
        id: "serviceArn",
        name: Text::after("serviceArn", ":service/"),
        label: None,
        split: None,
    },
    elsewhere: "A service is made with the AWS CLI, CloudFormation or a deploy tool, from a task definition registered the same way.",
    each: &[Step::new("DescribeServices", DESCRIBE)],
    columns: &[
        state("Status", "services.0.status", Plain),
        col("Desired", "services.0.desiredCount", Number),
        col("Running", "services.0.runningCount", Number),
        col(
            "Task definition",
            "services.0.taskDefinition",
            After(":task-definition/"),
        ),
        state("Deployment", "services.0.deployments.0.rolloutState", Plain),
    ],
    detail: &[Step::new("DescribeServices", DESCRIBE)],
    fields: &[
        field("ARN", "services.0.serviceArn", Mono),
        field("Status", "services.0.status", Plain),
        Field {
            link: IN_CLUSTER,
            ..field("Cluster", "services.0.clusterArn", Tail)
        },
        Field {
            link: TO_DEFINITION,
            ..field(
                "Task definition",
                "services.0.taskDefinition",
                After(":task-definition/"),
            )
        },
        field("Launch type", "services.0.launchType", Plain),
        field("Desired tasks", "services.0.desiredCount", Number),
        field("Running tasks", "services.0.runningCount", Number),
        field("Pending tasks", "services.0.pendingCount", Number),
        field("Deployment", "services.0.deploymentConfiguration", Json),
        field("Network", "services.0.networkConfiguration", Json),
        field("Created", "services.0.createdAt", Time),
    ],
    subs: &[
        Sub {
            title: "Deployments",
            step: Step::answered("DescribeServices"),
            items: "services.0.deployments",
            item_as: "id",
            columns: &[
                state("Status", "status", Plain),
                col(
                    "Task definition",
                    "taskDefinition",
                    After(":task-definition/"),
                ),
                col("Desired", "desiredCount", Number),
                col("Running", "runningCount", Number),
                state("Rollout", "rolloutState", Plain),
                col("Started", "createdAt", Time),
            ],
            link: None,
            more: "",
            add: None,
        },
        Sub {
            title: "Tasks",
            step: Step::new(
                "ListTasks",
                r#"{"cluster":"{name:head}","serviceName":"{name:last}","maxResults":100}"#,
            ),
            items: "taskArns",
            item_as: "taskArn",
            columns: &[col("Task", "taskArn", Tail), col("ARN", "taskArn", Mono)],
            link: Some(("ecs", "tasks", Text::after("taskArn", ":task/"))),
            more: "nextToken",
            add: None,
        },
        Sub {
            title: "Events",
            step: Step::answered("DescribeServices"),
            items: "services.0.events",
            item_as: "message",
            columns: &[
                col("When", "createdAt", Time),
                col("Event", "message", Plain),
            ],
            link: None,
            more: "",
            add: None,
        },
    ],
    delete: Some(Delete {
        verb: "Delete",
        step: Step::new(
            "DeleteService",
            r#"{"cluster":"{name:head}","service":"{name:last}","force":true}"#,
        ),
        words: "Deleting stops every task of the service; it is DRAINING until they have stopped, then INACTIVE.",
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
    calm: &[no_cluster("ListServices", r#"{"serviceArns":[]}"#)],
    params: &[CLUSTER],
    ..Kind::BARE
};
