//! ECS clusters: the list, a cluster's page (its counts, services and tasks) and what the console makes and deletes.

use super::super::Format::{Mono, Number, Pairs, Tail, Text as Plain};
use super::super::{
    Create, Delete, Input, InputKind, Kind, List, Shape, Step, Sub, Tags, Text, Write, col, field,
    input, op, state,
};
use super::CLUSTER_NAME;

/// What a tag call names: this cluster, by its ARN.
const ARN: &str = r#"{"resourceArn":"arn:aws:ecs:{region}:{account}:cluster/{name}"}"#;

pub(super) const CLUSTERS: Kind = Kind {
    id: "clusters",
    title: "Clusters",
    one: "cluster",
    about: "A cluster groups services and tasks; here it is also a network on the container engine, where they find each other by name.",
    members: &["cluster", "clusterName"],
    list: List {
        step: Step::new(
            "ListClusters",
            r#"{"maxResults":100,"nextToken":"{token}"}"#,
        ),
        items: "clusterArns",
        item_as: "clusterArn",
        token_out: "nextToken",
        id: "clusterArn",
        name: CLUSTER_NAME,
        label: None,
        split: None,
    },
    each: &[Step::new("DescribeClusters", r#"{"clusters":["{name}"]}"#)],
    columns: &[
        state("Status", "clusters.0.status", Plain),
        col("Services", "clusters.0.activeServicesCount", Number),
        col("Running tasks", "clusters.0.runningTasksCount", Number),
        col("Pending tasks", "clusters.0.pendingTasksCount", Number),
    ],
    detail: &[Step::new(
        "DescribeClusters",
        r#"{"clusters":["{name}"],"include":["SETTINGS","STATISTICS"]}"#,
    )],
    fields: &[
        field("ARN", "clusters.0.clusterArn", Mono),
        field("Status", "clusters.0.status", Plain),
        field("Services", "clusters.0.activeServicesCount", Number),
        field("Running tasks", "clusters.0.runningTasksCount", Number),
        field("Pending tasks", "clusters.0.pendingTasksCount", Number),
        field("Capacity providers", "clusters.0.capacityProviders", Pairs),
        field("Settings", "clusters.0.settings", Pairs),
    ],
    subs: &[
        Sub {
            title: "Services",
            step: Step::new("ListServices", r#"{"cluster":"{name}","maxResults":100}"#),
            items: "serviceArns",
            item_as: "serviceArn",
            columns: &[
                col("Service", "serviceArn", Tail),
                col("ARN", "serviceArn", Mono),
            ],
            link: Some(("ecs", "services", Text::after("serviceArn", ":service/"))),
            more: "nextToken",
            add: None,
        },
        Sub {
            title: "Tasks",
            step: Step::new("ListTasks", r#"{"cluster":"{name}","maxResults":100}"#),
            items: "taskArns",
            item_as: "taskArn",
            columns: &[col("Task", "taskArn", Tail), col("ARN", "taskArn", Mono)],
            link: Some(("ecs", "tasks", Text::after("taskArn", ":task/"))),
            more: "nextToken",
            add: None,
        },
    ],
    create: Some(Create {
        inputs: &[Input {
            required: true,
            placeholder: "market",
            ..input(
                "clusterName",
                "Name",
                "Up to 255 letters, digits, - and _.",
                InputKind::Text,
            )
        }],
        steps: &[Step::new(
            "CreateCluster",
            r#"{"clusterName":"{form:clusterName}"}"#,
        )],
        name: Text::at("cluster.clusterName"),
        key: "clusterName",
    }),
    delete: Some(Delete {
        verb: "Delete",
        step: Step::new("DeleteCluster", r#"{"cluster":"{name}"}"#),
        words: "ECS refuses while the cluster has services or tasks. Deleting it also removes its network on the container engine.",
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
    ..Kind::BARE
};
