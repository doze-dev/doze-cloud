//! ECS: clusters, the services and tasks in them, and task definitions. Services and tasks are listed a cluster at a time (the
//! `default` cluster without a choice), as ECS lists them; a task's page has its containers and what they wrote to CloudWatch
//! Logs. Tasks run as containers on the engine doze-cloud finds; a task definition is registered with the AWS CLI or a deploy
//! tool, so the console lists, shows and deregisters them.

use super::{Calm, Options, Param, ParamKind, Step, Text};

mod clusters;
mod definitions;
mod services;
mod tasks;

pub(super) static ECS: super::Descriptor = super::Descriptor {
    service: "ecs",
    target: "ecs",
    kinds: &[
        clusters::CLUSTERS,
        services::SERVICES,
        tasks::TASKS,
        definitions::DEFINITIONS,
    ],
};

/// A cluster's name, from its ARN.
const CLUSTER_NAME: Text = Text::after("clusterArn", ":cluster/");

/// The cluster a list of services or tasks is of: every cluster there is, the `default` one when none is picked.
const CLUSTER: Param = Param {
    key: "cluster",
    label: "Cluster",
    input: ParamKind::Select,
    options: Options::Listed {
        step: Step::new("ListClusters", r#"{"maxResults":100}"#),
        items: "clusterArns",
        item_as: "clusterArn",
        value: CLUSTER_NAME,
    },
    // What ECS lists when no cluster is named.
    default: "default",
    apply: super::Apply::Member("cluster"),
};

/// ECS answers a list of a cluster that is not there (the `default` one, before anything made it) with a refusal: the list is
/// then empty.
const fn no_cluster(op: &'static str, answer: &'static str) -> Calm {
    Calm {
        op,
        code: "ClusterNotFoundException",
        says: "Cluster not found",
        answer,
    }
}
