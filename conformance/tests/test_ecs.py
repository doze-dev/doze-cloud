"""ECS through boto3: the control plane only.

COSTS NOTHING, BY DESIGN: no task is ever run. Clusters, task definitions, capacity-provider settings, services at a desired count of
0 and task sets of an external service are free while they exist. Nothing here names a subnet (a service that does is how ECS starts
Fargate tasks, and the recorder's policy refuses the call), calls RunTask or StartTask, or changes an account-wide setting.

NOT YET RECORDED: until someone records them (`bun tools/aws-rec/record.ts ecs`), every compared label is UNVERIFIED. The refusal
sentences in docs/aws/COMPATIBILITY.md ("doze-cloud's from memory, not yet recorded") are what the recording settles.

Scenarios that ask for what doze-cloud refuses by name (501) are marked xfail on doze-cloud, strictly: they pass on AWS (and record
what AWS answers), and on doze-cloud they say which answers are owed.
"""

import os
import time

import pytest

ON_DOZE = os.environ.get("CONFORMANCE_TARGET", "doze") == "doze"

# A container definition that is valid for every launch type.
WEB = {"name": "web", "image": "public.ecr.aws/docker/library/busybox:latest", "memory": 64, "essential": True}


def family_of(names, label="task"):
    return names(label)


def register(ecs, cleanup, family, containers=None, **kw):
    """Register a revision and take it apart (deregister, then delete) when the test ends."""
    made = ecs.register_task_definition(family=family, containerDefinitions=containers or [WEB], **kw)
    arn = made["taskDefinition"]["taskDefinitionArn"]
    cleanup(ecs.delete_task_definitions, taskDefinitions=[arn])
    cleanup(ecs.deregister_task_definition, taskDefinition=arn)
    return made


def cluster(ecs, names, cleanup, label="cluster", **kw):
    name = names(label)
    made = ecs.create_cluster(clusterName=name, **kw)
    cleanup(ecs.delete_cluster, cluster=name)
    return name, made


def service(ecs, cleanup, cluster_name, name, task_definition, **kw):
    """A service at a desired count of 0 that is deleted, and waited for, before its cluster."""
    kw.setdefault("desiredCount", 0)
    made = ecs.create_service(cluster=cluster_name, serviceName=name, taskDefinition=task_definition, **kw)

    def undo():
        ecs.delete_service(cluster=cluster_name, service=name, force=True)
        deadline = time.time() + 90
        while time.time() < deadline:
            found = ecs.describe_services(cluster=cluster_name, services=[name])["services"]
            if not found or found[0]["status"] == "INACTIVE":
                return
            time.sleep(2)

    cleanup(undo)
    return made


def mine(arns, names_in_run):
    """The ARNs of this run's resources: a listing also shows the rest of the account."""
    return sorted(a for a in arns if any(n in a for n in names_in_run))


def test_cluster_lifecycle(client, names, cleanup, snapshot):
    ecs = client("ecs")
    name = names("cluster")
    snapshot.match("create", ecs.create_cluster(clusterName=name))
    cleanup(ecs.delete_cluster, cluster=name)
    snapshot.outcome("create-again", lambda: ecs.create_cluster(clusterName=name))
    snapshot.match("describe", ecs.describe_clusters(clusters=[name]))
    snapshot.match("describe-by-arn", ecs.describe_clusters(
        clusters=[ecs.describe_clusters(clusters=[name])["clusters"][0]["clusterArn"]]))
    snapshot.match("describe-everything", ecs.describe_clusters(
        clusters=[name], include=["ATTACHMENTS", "CONFIGURATIONS", "SETTINGS", "STATISTICS", "TAGS"]))
    snapshot.match("describe-missing", ecs.describe_clusters(clusters=[names("none")]))
    snapshot.match("listed", {"clusterArns": mine(ecs.list_clusters()["clusterArns"], [name])})
    snapshot.match("update-settings", ecs.update_cluster_settings(
        cluster=name, settings=[{"name": "containerInsights", "value": "enabled"}]))
    snapshot.match("settings-read-back", ecs.describe_clusters(clusters=[name], include=["SETTINGS"]))
    snapshot.match("delete", ecs.delete_cluster(cluster=name))
    snapshot.match("describe-deleted", ecs.describe_clusters(clusters=[name]))
    # AWS 2026-12-17 does not refuse this: the answer is what is held.
    snapshot.outcome("delete-again", lambda: ecs.delete_cluster(cluster=name))
    snapshot.error("delete-missing", lambda: ecs.delete_cluster(cluster=names("none")))
    snapshot.error("update-deleted", lambda: ecs.update_cluster_settings(
        cluster=name, settings=[{"name": "containerInsights", "value": "disabled"}]))


def test_cluster_names_that_are_refused(client, names, snapshot):
    ecs = client("ecs")
    # The policy matches on the prefix: a name that breaks a rule must keep it, or IAM answers before ECS does.
    snapshot.error("space", lambda: ecs.create_cluster(clusterName="doze-rec-cluster name"))
    snapshot.error("punctuation", lambda: ecs.create_cluster(clusterName="doze-rec-cluster!"))
    snapshot.error("too-long", lambda: ecs.create_cluster(clusterName="doze-rec-" + "x" * 250))
    snapshot.error("bad-setting-name", lambda: ecs.create_cluster(
        clusterName=names("cluster"), settings=[{"name": "nonsense", "value": "enabled"}]))
    snapshot.error("bad-setting-value", lambda: ecs.create_cluster(
        clusterName=names("cluster"), settings=[{"name": "containerInsights", "value": "sometimes"}]))
    snapshot.outcome("describe-bad-include", lambda: ecs.describe_clusters(clusters=[names("none")], include=["NOPE"]))


def test_cluster_tags(client, names, cleanup, snapshot):
    ecs = client("ecs")
    name, made = cluster(ecs, names, cleanup, tags=[{"key": "team", "value": "red"}, {"key": "env", "value": "dev"}])
    snapshot.match("create", made)
    arn = made["cluster"]["clusterArn"]
    snapshot.match("list", ecs.list_tags_for_resource(resourceArn=arn), unordered=("tags",))
    snapshot.match("tag", ecs.tag_resource(resourceArn=arn, tags=[{"key": "team", "value": "blue"}, {"key": "extra", "value": ""}]))
    snapshot.match("list-after-tag", ecs.list_tags_for_resource(resourceArn=arn), unordered=("tags",))
    snapshot.match("untag", ecs.untag_resource(resourceArn=arn, tagKeys=["env", "never-there"]))
    snapshot.match("list-after-untag", ecs.list_tags_for_resource(resourceArn=arn), unordered=("tags",))
    snapshot.match("describe-with-tags", ecs.describe_clusters(clusters=[name], include=["TAGS"]), unordered=("tags",))
    missing = arn.replace(name, names("none"))
    snapshot.error("tag-missing", lambda: ecs.tag_resource(resourceArn=missing, tags=[{"key": "a", "value": "b"}]))
    snapshot.error("list-missing", lambda: ecs.list_tags_for_resource(resourceArn=missing))
    snapshot.error("tag-key-with-aws-prefix", lambda: ecs.tag_resource(resourceArn=arn, tags=[{"key": "aws:mine", "value": "x"}]))
    snapshot.error("tag-duplicate-keys", lambda: ecs.tag_resource(
        resourceArn=arn, tags=[{"key": "same", "value": "1"}, {"key": "same", "value": "2"}]))
    snapshot.error("tag-key-too-long", lambda: ecs.tag_resource(resourceArn=arn, tags=[{"key": "k" * 129, "value": "x"}]))


def settled(ecs, eventually, name):
    """A change to a cluster's capacity providers is made in the background; the next one is refused until it is done."""
    def check():
        got = ecs.describe_clusters(clusters=[name], include=["ATTACHMENTS"])["clusters"][0]
        assert got.get("attachmentsStatus", "UPDATE_COMPLETE") in ("UPDATE_COMPLETE", "UPDATE_FAILED"), got.get("attachmentsStatus")
    eventually(check, timeout=120)


def test_capacity_providers_on_a_cluster(client, names, cleanup, snapshot, eventually):
    ecs = client("ecs")
    name, _ = cluster(ecs, names, cleanup)
    snapshot.match("built-in", ecs.describe_capacity_providers(capacityProviders=["FARGATE", "FARGATE_SPOT"]),
                   unordered=("capacityProviders",))
    snapshot.match("put", ecs.put_cluster_capacity_providers(
        cluster=name, capacityProviders=["FARGATE", "FARGATE_SPOT"],
        defaultCapacityProviderStrategy=[{"capacityProvider": "FARGATE", "weight": 1, "base": 0}]),
        unordered=("capacityProviders",))
    settled(ecs, eventually, name)
    snapshot.match("read-back", ecs.describe_clusters(clusters=[name]), unordered=("capacityProviders",))
    snapshot.match("put-none", ecs.put_cluster_capacity_providers(
        cluster=name, capacityProviders=[], defaultCapacityProviderStrategy=[]))
    settled(ecs, eventually, name)
    snapshot.error("strategy-names-a-provider-not-in-the-list", lambda: ecs.put_cluster_capacity_providers(
        cluster=name, capacityProviders=["FARGATE"],
        defaultCapacityProviderStrategy=[{"capacityProvider": "FARGATE_SPOT", "weight": 1}]))
    snapshot.error("unknown-provider", lambda: ecs.put_cluster_capacity_providers(
        cluster=name, capacityProviders=[names("none")], defaultCapacityProviderStrategy=[]))
    snapshot.error("missing-cluster", lambda: ecs.put_cluster_capacity_providers(
        cluster=names("none"), capacityProviders=["FARGATE"], defaultCapacityProviderStrategy=[]))
    snapshot.match("describe-missing-provider", ecs.describe_capacity_providers(capacityProviders=[names("none")]))


def test_a_capacity_provider_that_is_not_there(client, names, snapshot):
    """Nothing is made. Creating one is not recorded: AWS answers a fake Auto Scaling group with a refusal about the caller's Auto
    Scaling rights, which the recorder does not have and must not be given (it would launch instances)."""
    ecs = client("ecs")
    snapshot.error("delete-missing", lambda: ecs.delete_capacity_provider(capacityProvider=names("none")))
    snapshot.error("update-missing", lambda: ecs.update_capacity_provider(
        name=names("none"), autoScalingGroupProvider={"managedScaling": {"status": "DISABLED"}}))


def test_task_definition_lifecycle(client, names, cleanup, snapshot):
    ecs = client("ecs")
    family = names("task")
    first = snapshot.match("register", register(ecs, cleanup, family, tags=[{"key": "team", "value": "red"}]))
    second = snapshot.match("register-same-again", register(ecs, cleanup, family))
    arn1 = first["taskDefinition"]["taskDefinitionArn"]
    arn2 = second["taskDefinition"]["taskDefinitionArn"]
    snapshot.match("describe-family", ecs.describe_task_definition(taskDefinition=family))
    snapshot.match("describe-revision", ecs.describe_task_definition(taskDefinition=f"{family}:1", include=["TAGS"]))
    snapshot.match("describe-arn", ecs.describe_task_definition(taskDefinition=arn2))
    snapshot.error("describe-missing-family", lambda: ecs.describe_task_definition(taskDefinition=names("none")))
    snapshot.error("describe-missing-revision", lambda: ecs.describe_task_definition(taskDefinition=f"{family}:99"))
    snapshot.match("list", ecs.list_task_definitions(familyPrefix=family))
    snapshot.match("list-descending", ecs.list_task_definitions(familyPrefix=family, sort="DESC"))
    # AWS 2026-12-17: a prefix that stops inside the family's last word finds nothing (doze-rec- finds none of doze-rec-x-task).
    snapshot.match("list-by-a-prefix-that-ends-mid-word", ecs.list_task_definitions(familyPrefix=family[:-2]))
    snapshot.match("list-families-by-a-prefix-that-ends-mid-word", ecs.list_task_definition_families(familyPrefix=family[:-2]))
    snapshot.match("list-families", ecs.list_task_definition_families(familyPrefix=family))
    snapshot.match("list-families-inactive", ecs.list_task_definition_families(familyPrefix=family, status="INACTIVE"))
    snapshot.match("delete-while-active", ecs.delete_task_definitions(taskDefinitions=[arn1]))
    snapshot.match("deregister", ecs.deregister_task_definition(taskDefinition=arn1))
    snapshot.outcome("deregister-again", lambda: ecs.deregister_task_definition(taskDefinition=arn1))
    snapshot.match("describe-inactive", ecs.describe_task_definition(taskDefinition=arn1))
    snapshot.match("list-active-only", ecs.list_task_definitions(familyPrefix=family))
    snapshot.match("list-inactive", ecs.list_task_definitions(familyPrefix=family, status="INACTIVE"))
    snapshot.match("list-families-after", ecs.list_task_definition_families(familyPrefix=family))
    snapshot.match("delete", ecs.delete_task_definitions(taskDefinitions=[arn1]))
    snapshot.match("describe-deleted", ecs.describe_task_definition(taskDefinition=arn1))
    snapshot.match("delete-missing", ecs.delete_task_definitions(taskDefinitions=[f"{family}:99"]))
    snapshot.error("deregister-missing", lambda: ecs.deregister_task_definition(taskDefinition=f"{family}:99"))
    snapshot.match("revisions-never-reused", register(ecs, cleanup, family)["taskDefinition"]["revision"])


def test_task_definition_pagination(client, names, cleanup, snapshot):
    ecs = client("ecs")
    family = names("task")
    for _ in range(3):
        register(ecs, cleanup, family)
    page = snapshot.match("first-page", ecs.list_task_definitions(familyPrefix=family, maxResults=2))
    snapshot.match("second-page", ecs.list_task_definitions(familyPrefix=family, maxResults=2, nextToken=page["nextToken"]))
    snapshot.error("bad-token", lambda: ecs.list_task_definitions(familyPrefix=family, nextToken="not-a-token"))
    snapshot.error("max-results-too-big", lambda: ecs.list_task_definitions(familyPrefix=family, maxResults=101))
    snapshot.error("max-results-zero", lambda: ecs.list_task_definitions(familyPrefix=family, maxResults=0))


def test_task_definition_options(client, names, cleanup, snapshot):
    ecs = client("ecs")
    family = names("task")
    snapshot.match("register", register(
        ecs, cleanup, family,
        containers=[
            {"name": "init", "image": "public.ecr.aws/docker/library/busybox:latest", "memory": 32, "essential": False,
             "command": ["true"]},
            {"name": "web", "image": "public.ecr.aws/docker/library/busybox:latest", "memory": 64, "memoryReservation": 32, "cpu": 128,
             "essential": True, "portMappings": [{"containerPort": 8080, "hostPort": 0, "protocol": "tcp"}],
             "environment": [{"name": "MODE", "value": "dev"}], "entryPoint": ["sh", "-c"], "command": ["sleep 1"],
             "healthCheck": {"command": ["CMD-SHELL", "true"], "interval": 30, "timeout": 5, "retries": 3, "startPeriod": 0},
             "dependsOn": [{"containerName": "init", "condition": "SUCCESS"}],
             "logConfiguration": {"logDriver": "awslogs", "options": {
                 "awslogs-group": names("logs"), "awslogs-region": "us-east-1", "awslogs-stream-prefix": "web"}},
             "ulimits": [{"name": "nofile", "softLimit": 1024, "hardLimit": 2048}], "stopTimeout": 5},
        ],
        volumes=[{"name": "scratch"}], networkMode="bridge", cpu="256", memory="512",
        placementConstraints=[{"type": "memberOf", "expression": "attribute:ecs.instance-type =~ t3.*"}]))
    snapshot.match("describe", ecs.describe_task_definition(taskDefinition=family))


def test_a_fargate_task_definition(client, names, cleanup, snapshot):
    ecs = client("ecs")
    family = names("task")
    snapshot.match("register", register(
        ecs, cleanup, family, containers=[{"name": "web", "image": "public.ecr.aws/docker/library/busybox:latest", "essential": True}],
        requiresCompatibilities=["FARGATE"], networkMode="awsvpc", cpu="256", memory="512",
        runtimePlatform={"cpuArchitecture": "ARM64", "operatingSystemFamily": "LINUX"}))
    snapshot.match("describe", ecs.describe_task_definition(taskDefinition=family))
    both = names("task")
    snapshot.match("register-ec2-and-fargate", register(
        ecs, cleanup, both, requiresCompatibilities=["EC2", "FARGATE"], networkMode="awsvpc", cpu="512", memory="1024"))
    plain = names("task")
    snapshot.match("awsvpc-without-fargate", register(ecs, cleanup, plain, networkMode="awsvpc"))


def test_task_definitions_that_are_refused(client, names, cleanup, snapshot):
    ecs = client("ecs")
    ok = "public.ecr.aws/docker/library/busybox:latest"

    def reg(**kw):
        kw.setdefault("family", names("task"))
        kw.setdefault("containerDefinitions", [WEB])
        return lambda: ecs.register_task_definition(**kw)

    snapshot.error("empty-containers", reg(containerDefinitions=[]))
    # The recorder's policy matches on the prefix, so a name that breaks a rule keeps it: "doze rec task" would be refused by IAM, not ECS.
    snapshot.error("family-with-a-space", reg(family="doze-rec-task name"))
    snapshot.error("family-too-long", reg(family="doze-rec-" + "x" * 250))
    snapshot.error("no-image", reg(containerDefinitions=[{"name": "web", "memory": 64, "essential": True}]))
    snapshot.error("empty-image", reg(containerDefinitions=[{"name": "web", "image": "", "memory": 64, "essential": True}]))
    snapshot.error("no-memory", reg(containerDefinitions=[{"name": "web", "image": ok, "essential": True}]))
    snapshot.error("no-name", reg(containerDefinitions=[{"image": ok, "memory": 64, "essential": True}]))
    snapshot.error("duplicate-names", reg(containerDefinitions=[
        {"name": "web", "image": ok, "memory": 64, "essential": True}, {"name": "web", "image": ok, "memory": 64}]))
    snapshot.error("no-essential-container", reg(containerDefinitions=[
        {"name": "web", "image": ok, "memory": 64, "essential": False}]))
    snapshot.error("depends-on-a-container-that-is-not-there", reg(containerDefinitions=[
        {"name": "web", "image": ok, "memory": 64, "essential": True, "dependsOn": [{"containerName": "ghost", "condition": "START"}]}]))
    snapshot.error("reservation-above-the-limit", reg(containerDefinitions=[
        {"name": "web", "image": ok, "memory": 64, "memoryReservation": 128, "essential": True}]))
    snapshot.error("bad-network-mode", reg(networkMode="mesh"))
    snapshot.error("fargate-without-awsvpc", reg(requiresCompatibilities=["FARGATE"], cpu="256", memory="512"))
    snapshot.error("fargate-without-task-size", reg(requiresCompatibilities=["FARGATE"], networkMode="awsvpc"))
    snapshot.error("fargate-size-that-does-not-exist", reg(
        requiresCompatibilities=["FARGATE"], networkMode="awsvpc", cpu="256", memory="8192"))
    snapshot.error("fargate-host-port", reg(
        requiresCompatibilities=["FARGATE"], networkMode="awsvpc", cpu="256", memory="512", containerDefinitions=[
            {"name": "web", "image": ok, "essential": True, "portMappings": [{"containerPort": 80, "hostPort": 8080}]}]))
    snapshot.error("port-out-of-range", reg(containerDefinitions=[
        {"name": "web", "image": ok, "memory": 64, "essential": True, "portMappings": [{"containerPort": 70000}]}]))
    snapshot.error("task-memory-below-the-containers", reg(cpu="256", memory="128", containerDefinitions=[
        {"name": "web", "image": ok, "memory": 512, "essential": True}]))
    snapshot.error("volume-without-a-name", reg(volumes=[{"host": {"sourcePath": "/tmp"}}]))
    snapshot.error("mount-of-a-volume-that-is-not-there", reg(containerDefinitions=[
        {"name": "web", "image": ok, "memory": 64, "essential": True, "mountPoints": [{"sourceVolume": "ghost", "containerPath": "/x"}]}]))
    # AWS 2026-12-17 registers it: the role is not looked at until a task runs.
    snapshot.outcome("role-that-is-not-an-arn", lambda: register(ecs, cleanup, names("task"), taskRoleArn="doze-rec-not-an-arn"))


def test_services_at_a_desired_count_of_zero(client, names, cleanup, snapshot):
    ecs = client("ecs")
    cl, _ = cluster(ecs, names, cleanup)
    family = names("task")
    register(ecs, cleanup, family)
    register(ecs, cleanup, family)
    name = names("svc")
    # Events are the service's log of what it tried and are weather; ids a deployment is given are its own business.
    weather = ("events",)
    snapshot.match("create", service(ecs, cleanup, cl, name, f"{family}:1", tags=[{"key": "team", "value": "red"}]),
                   drop=weather, opaque=("id",))
    snapshot.match("describe", ecs.describe_services(cluster=cl, services=[name]), drop=weather, opaque=("id",))
    snapshot.match("describe-with-tags", ecs.describe_services(cluster=cl, services=[name], include=["TAGS"]), drop=weather, opaque=("id",))
    snapshot.match("describe-missing", ecs.describe_services(cluster=cl, services=[names("none")]))
    snapshot.match("list", ecs.list_services(cluster=cl))
    snapshot.match("list-ec2", ecs.list_services(cluster=cl, launchType="EC2"))
    snapshot.match("list-fargate", ecs.list_services(cluster=cl, launchType="FARGATE"))
    snapshot.match("update-task-definition", ecs.update_service(cluster=cl, service=name, taskDefinition=f"{family}:2"),
                   drop=weather, opaque=("id",))
    snapshot.match("update-deployment-settings", ecs.update_service(
        cluster=cl, service=name, deploymentConfiguration={"maximumPercent": 150, "minimumHealthyPercent": 50}),
        drop=weather, opaque=("id",))
    snapshot.match("tags", ecs.list_tags_for_resource(
        resourceArn=ecs.describe_services(cluster=cl, services=[name])["services"][0]["serviceArn"]))
    snapshot.match("delete", ecs.delete_service(cluster=cl, service=name), drop=weather, opaque=("id",))


def test_services_that_are_refused(client, names, cleanup, snapshot):
    ecs = client("ecs")
    cl, _ = cluster(ecs, names, cleanup)
    family = names("task")
    register(ecs, cleanup, family)
    fargate = names("task")
    register(ecs, cleanup, fargate, requiresCompatibilities=["FARGATE"], networkMode="awsvpc", cpu="256", memory="512")
    name = names("svc")

    def create(**kw):
        kw.setdefault("cluster", cl)
        kw.setdefault("serviceName", names("svc"))
        kw.setdefault("taskDefinition", family)
        kw.setdefault("desiredCount", 0)
        return lambda: ecs.create_service(**kw)

    snapshot.error("missing-cluster", create(cluster=names("none")))
    snapshot.error("missing-task-definition", create(taskDefinition=names("none")))
    snapshot.error("missing-revision", create(taskDefinition=f"{family}:99"))
    snapshot.error("name-with-a-space", create(serviceName="doze rec svc"))
    snapshot.error("negative-count", create(desiredCount=-1))
    snapshot.error("fargate-with-an-ec2-only-task-definition", create(launchType="FARGATE"))
    snapshot.error("awsvpc-without-a-network-configuration", create(taskDefinition=fargate, launchType="FARGATE"))
    snapshot.error("bad-launch-type", create(launchType="MOON"))
    snapshot.error("bad-scheduling-strategy", create(schedulingStrategy="MOON"))
    snapshot.error("daemon-with-a-desired-count", create(schedulingStrategy="DAEMON", desiredCount=1))
    snapshot.error("maximum-below-minimum", create(deploymentConfiguration={"maximumPercent": 50, "minimumHealthyPercent": 100}))
    snapshot.error("update-missing-service", lambda: ecs.update_service(cluster=cl, service=names("none"), desiredCount=0))
    snapshot.error("update-in-a-missing-cluster", lambda: ecs.update_service(cluster=names("none"), service=name, desiredCount=0))
    snapshot.error("delete-missing-service", lambda: ecs.delete_service(cluster=cl, service=names("none")))
    snapshot.error("describe-in-a-missing-cluster", lambda: ecs.describe_services(cluster=names("none"), services=[name]))
    snapshot.error("list-in-a-missing-cluster", lambda: ecs.list_services(cluster=names("none")))
    snapshot.error("describe-nothing", lambda: ecs.describe_services(cluster=cl, services=[]))


def test_a_service_twice_and_a_cluster_that_still_has_one(client, names, cleanup, snapshot):
    ecs = client("ecs")
    cl, _ = cluster(ecs, names, cleanup)
    family = names("task")
    register(ecs, cleanup, family)
    name = names("svc")
    weather = ("events",)
    service(ecs, cleanup, cl, name, family)
    snapshot.outcome("create-again-the-same", lambda: ecs.create_service(
        cluster=cl, serviceName=name, taskDefinition=family, desiredCount=0), drop=weather, opaque=("id",))
    snapshot.outcome("create-again-different", lambda: ecs.create_service(
        cluster=cl, serviceName=name, taskDefinition=family, desiredCount=0, deploymentConfiguration={
            "maximumPercent": 150, "minimumHealthyPercent": 50}), drop=weather, opaque=("id",))
    snapshot.error("delete-the-cluster", lambda: ecs.delete_cluster(cluster=cl))
    snapshot.match("delete-the-service", ecs.delete_service(cluster=cl, service=name), drop=weather, opaque=("id",))
    snapshot.outcome("delete-it-again", lambda: ecs.delete_service(cluster=cl, service=name), drop=weather, opaque=("id",))
    snapshot.outcome("update-a-deleted-service", lambda: ecs.update_service(cluster=cl, service=name, desiredCount=0),
                     drop=weather, opaque=("id",))


def test_services_listed_in_pages(client, names, cleanup, snapshot):
    ecs = client("ecs")
    cl, _ = cluster(ecs, names, cleanup)
    family = names("task")
    register(ecs, cleanup, family)
    for i in range(3):
        service(ecs, cleanup, cl, names(f"svc{i}"), family)
    page = snapshot.match("first-page", ecs.list_services(cluster=cl, maxResults=2))
    snapshot.match("second-page", ecs.list_services(cluster=cl, maxResults=2, nextToken=page["nextToken"]))
    snapshot.error("bad-token", lambda: ecs.list_services(cluster=cl, nextToken="not-a-token"))
    snapshot.error("max-results-too-big", lambda: ecs.list_services(cluster=cl, maxResults=101))
    snapshot.match("describe-many", ecs.describe_services(cluster=cl, services=[names("svc0"), names("svc1"), names("none")]),
                   drop=("events",), opaque=("id",))
    snapshot.error("describe-eleven", lambda: ecs.describe_services(cluster=cl, services=[names(f"svc{i}") for i in range(11)]))


def test_an_external_service_and_its_task_sets(client, names, cleanup, snapshot):
    """A service whose deployments something else controls. Task sets of the EC2 launch type, scaled to nothing, place no task."""
    ecs = client("ecs")
    cl, _ = cluster(ecs, names, cleanup)
    family = names("task")
    register(ecs, cleanup, family)
    name = names("svc")
    weather = ("events",)
    snapshot.match("create", _external(ecs, cleanup, cl, name), drop=weather, opaque=("id",))
    made = snapshot.match("create-task-set", ecs.create_task_set(
        cluster=cl, service=name, taskDefinition=family, externalId="blue", scale={"value": 0, "unit": "PERCENT"}),
        drop=weather, opaque=("id",))
    tid = made["taskSet"]["id"]
    cleanup(ecs.delete_task_set, cluster=cl, service=name, taskSet=tid, force=True)
    snapshot.error("describe-without-naming-any", lambda: ecs.describe_task_sets(cluster=cl, service=name))
    snapshot.match("describe-by-id", ecs.describe_task_sets(cluster=cl, service=name, taskSets=[tid]), drop=weather, opaque=("id",))
    snapshot.match("update", ecs.update_task_set(cluster=cl, service=name, taskSet=tid, scale={"value": 0, "unit": "PERCENT"}),
                   drop=weather, opaque=("id",))
    snapshot.match("make-primary", ecs.update_service_primary_task_set(cluster=cl, service=name, primaryTaskSet=tid),
                   drop=weather, opaque=("id",))
    snapshot.match("service-after", ecs.describe_services(cluster=cl, services=[name]), drop=weather, opaque=("id",))
    snapshot.error("delete-the-primary-without-force", lambda: ecs.delete_task_set(cluster=cl, service=name, taskSet=tid))
    snapshot.error("create-a-second-with-the-same-external-id", lambda: ecs.create_task_set(
        cluster=cl, service=name, taskDefinition=family, externalId="blue"))
    snapshot.error("describe-missing-set", lambda: ecs.describe_task_sets(cluster=cl, service=name, taskSets=[names("none")]))
    snapshot.match("delete", ecs.delete_task_set(cluster=cl, service=name, taskSet=tid, force=True), drop=weather, opaque=("id",))


def _external(ecs, cleanup, cl, name):
    made = ecs.create_service(cluster=cl, serviceName=name, desiredCount=0, deploymentController={"type": "EXTERNAL"})

    def undo():
        ecs.delete_service(cluster=cl, service=name, force=True)
        deadline = time.time() + 90
        while time.time() < deadline:
            found = ecs.describe_services(cluster=cl, services=[name])["services"]
            if not found or found[0]["status"] == "INACTIVE":
                return
            time.sleep(2)

    cleanup(undo)
    return made


def test_task_sets_on_a_service_that_is_not_external(client, names, cleanup, snapshot):
    ecs = client("ecs")
    cl, _ = cluster(ecs, names, cleanup)
    family = names("task")
    register(ecs, cleanup, family)
    name = names("svc")
    service(ecs, cleanup, cl, name, family)
    snapshot.error("create", lambda: ecs.create_task_set(cluster=cl, service=name, taskDefinition=family))
    snapshot.error("create-on-a-missing-service", lambda: ecs.create_task_set(cluster=cl, service=names("none"), taskDefinition=family))
    snapshot.error("create-in-a-missing-cluster", lambda: ecs.create_task_set(cluster=names("none"), service=name, taskDefinition=family))
    snapshot.error("describe-on-a-missing-service", lambda: ecs.describe_task_sets(cluster=cl, service=names("none")))


def test_tasks_in_a_cluster_that_has_none(client, names, cleanup, snapshot):
    ecs = client("ecs")
    cl, _ = cluster(ecs, names, cleanup)
    snapshot.match("list", ecs.list_tasks(cluster=cl))
    snapshot.match("list-stopped", ecs.list_tasks(cluster=cl, desiredStatus="STOPPED"))
    gone = "0" * 32  # a task id is 32 or 36 characters: anything shorter is refused for its length
    snapshot.match("describe-missing", ecs.describe_tasks(cluster=cl, tasks=[gone]))
    snapshot.error("list-in-a-missing-cluster", lambda: ecs.list_tasks(cluster=names("none")))
    snapshot.error("describe-in-a-missing-cluster", lambda: ecs.describe_tasks(cluster=names("none"), tasks=[gone]))
    snapshot.error("stop-missing", lambda: ecs.stop_task(cluster=cl, task=gone))
    snapshot.error("a-task-id-of-the-wrong-length", lambda: ecs.describe_tasks(cluster=cl, tasks=[names("none")]))
    snapshot.error("stop-in-a-missing-cluster", lambda: ecs.stop_task(cluster=names("none"), task=gone))
    snapshot.error("bad-desired-status", lambda: ecs.list_tasks(cluster=cl, desiredStatus="MOON"))
    snapshot.error("list-by-a-missing-service", lambda: ecs.list_tasks(cluster=cl, serviceName=names("none")))


@pytest.mark.xfail(ON_DOZE, strict=True, reason="doze-cloud refuses these by name (501): it has no container instance, which AWS lists as none")
def test_a_cluster_with_no_container_instances(client, names, cleanup, snapshot):
    ecs = client("ecs")
    cl, _ = cluster(ecs, names, cleanup)
    snapshot.match("list", ecs.list_container_instances(cluster=cl))
    snapshot.match("describe-missing", ecs.describe_container_instances(cluster=cl, containerInstances=["0" * 32]))
    snapshot.error("an-instance-id-of-the-wrong-length", lambda: ecs.describe_container_instances(
        cluster=cl, containerInstances=[names("none")]))
    snapshot.error("describe-in-a-missing-cluster", lambda: ecs.describe_container_instances(
        cluster=names("none"), containerInstances=["0" * 32]))
    snapshot.error("list-in-a-missing-cluster", lambda: ecs.list_container_instances(cluster=names("none")))


@pytest.mark.xfail(ON_DOZE, strict=True, reason="doze-cloud refuses these by name (501)")
def test_deployments_of_what_is_not_there(client, names, cleanup, snapshot):
    """The recorder may not call Get- or UpdateTaskProtection (policy size); the deployments' reads it may."""
    ecs = client("ecs")
    cl, _ = cluster(ecs, names, cleanup)
    snapshot.error("list-deployments-of-a-missing-service", lambda: ecs.list_service_deployments(cluster=cl, service=names("none")))
    snapshot.error("describe-deployments-that-are-missing", lambda: ecs.describe_service_deployments(
        serviceDeploymentArns=[f"arn:aws:ecs:us-east-1:000000000000:service-deployment/{names('none')}/x/y"]))
