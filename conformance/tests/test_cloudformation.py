"""CloudFormation through boto3: a template in, real resources out.

Every resource is given its name through a parameter, so the stack's physical
ids are names this run chose and can be compared.
"""

import json

FAST = {"Delay": 1, "MaxAttempts": 240}

# Clocks, and a stack id that ends in a uuid the normalizer numbers by itself.
CLOCK = ("CreationTime", "LastUpdatedTime", "DeletionTime", "Timestamp", "LastUpdatedTimestamp",
         "LastCheckTimestamp", "ExecutionTime")
# Drift has never been checked on a stack this new, on either side; AWS says so
# with a block of its own.
DRIFT = ("DriftInformation",)

TEMPLATE = {
    "AWSTemplateFormatVersion": "2010-09-09",
    "Description": "conformance stack",
    "Parameters": {
        "QueueName": {"Type": "String"},
        "TopicName": {"Type": "String"},
        "Visibility": {"Type": "Number", "Default": 30, "MinValue": 0, "MaxValue": 43200},
    },
    "Resources": {
        "Queue": {"Type": "AWS::SQS::Queue", "Properties": {
            "QueueName": {"Ref": "QueueName"}, "VisibilityTimeout": {"Ref": "Visibility"}}},
        "Topic": {"Type": "AWS::SNS::Topic", "Properties": {"TopicName": {"Ref": "TopicName"}}},
        "Pointer": {"Type": "AWS::SSM::Parameter", "Properties": {
            "Name": {"Fn::Sub": "/${QueueName}/queue-arn"}, "Type": "String",
            "Value": {"Fn::GetAtt": ["Queue", "Arn"]}}},
    },
    "Outputs": {
        "QueueUrl": {"Value": {"Ref": "Queue"}},
        "QueueArn": {"Value": {"Fn::GetAtt": ["Queue", "Arn"]}},
        "TopicArn": {"Value": {"Ref": "Topic"}, "Export": {"Name": {"Fn::Sub": "${AWS::StackName}-topic"}}},
        "Joined": {"Value": {"Fn::Join": ["/", [{"Ref": "AWS::Region"}, {"Ref": "QueueName"}]]}},
    },
}


def params(**kw):
    return [{"ParameterKey": k, "ParameterValue": str(v)} for k, v in kw.items()]


def stack(cfn, names, cleanup, template=TEMPLATE, label="stack", **kw):
    name = names(label)
    made = cfn.create_stack(StackName=name, TemplateBody=json.dumps(template), **kw)

    def delete():
        cfn.delete_stack(StackName=name)
        cfn.get_waiter("stack_delete_complete").wait(StackName=name, WaiterConfig=FAST)

    cleanup(delete)
    return name, made


def test_stack_lifecycle(client, names, cleanup, snapshot):
    cfn, sqs, ssm = client("cloudformation"), client("sqs"), client("ssm")
    queue, topic = names("queue"), names("topic")
    name, made = stack(cfn, names, cleanup, Parameters=params(QueueName=queue, TopicName=topic),
                       Tags=[{"Key": "env", "Value": "dev"}])
    snapshot.match("create", made)
    cfn.get_waiter("stack_create_complete").wait(StackName=name, WaiterConfig=FAST)

    snapshot.match("describe", cfn.describe_stacks(StackName=name),
                   opaque=CLOCK, drop=DRIFT, unordered=("Outputs", "Parameters"))
    snapshot.match("resources", cfn.list_stack_resources(StackName=name),
                   opaque=CLOCK, drop=DRIFT, unordered=("StackResourceSummaries",))
    snapshot.match("one-resource", cfn.describe_stack_resource(
        StackName=name, LogicalResourceId="Queue"), opaque=CLOCK, drop=DRIFT)
    snapshot.match("template", cfn.get_template(StackName=name))
    snapshot.match("exports", [e for e in cfn.list_exports()["Exports"] if e["Name"] == f"{name}-topic"])

    # The resources are real: the queue has the timeout, the parameter the ARN.
    url = sqs.get_queue_url(QueueName=queue)["QueueUrl"]
    snapshot.match("the-queue", sqs.get_queue_attributes(
        QueueUrl=url, AttributeNames=["VisibilityTimeout"]))
    snapshot.match("the-parameter", ssm.get_parameter(Name=f"/{queue}/queue-arn")["Parameter"]["Value"])

    snapshot.match("update", cfn.update_stack(
        StackName=name, UsePreviousTemplate=True,
        Parameters=params(QueueName=queue, TopicName=topic, Visibility=45)))
    cfn.get_waiter("stack_update_complete").wait(StackName=name, WaiterConfig=FAST)
    snapshot.match("the-queue-after", sqs.get_queue_attributes(
        QueueUrl=url, AttributeNames=["VisibilityTimeout"]))
    snapshot.error("update-with-no-change", lambda: cfn.update_stack(
        StackName=name, UsePreviousTemplate=True,
        Parameters=params(QueueName=queue, TopicName=topic, Visibility=45)))
    events = cfn.describe_stack_events(StackName=name)["StackEvents"]
    snapshot.match("stack-level-events", [
        e["ResourceStatus"] for e in reversed(events) if e["LogicalResourceId"] == name])

    snapshot.match("delete", cfn.delete_stack(StackName=name))
    cfn.get_waiter("stack_delete_complete").wait(StackName=name, WaiterConfig=FAST)
    snapshot.error("describe-deleted", lambda: cfn.describe_stacks(StackName=name))
    snapshot.error("the-queue-is-gone", lambda: sqs.get_queue_url(QueueName=queue))


def test_change_set(client, names, cleanup, snapshot):
    cfn = client("cloudformation")
    queue, topic = names("queue"), names("topic")
    name, change = names("stack"), names("change")

    def delete():
        cfn.delete_stack(StackName=name)
        cfn.get_waiter("stack_delete_complete").wait(StackName=name, WaiterConfig=FAST)

    cleanup(delete)
    made = cfn.create_change_set(
        StackName=name, ChangeSetName=change, ChangeSetType="CREATE",
        TemplateBody=json.dumps(TEMPLATE), Parameters=params(QueueName=queue, TopicName=topic))
    snapshot.match("create", made)
    cfn.get_waiter("change_set_create_complete").wait(
        StackName=name, ChangeSetName=change, WaiterConfig=FAST)

    snapshot.match("describe", cfn.describe_change_set(StackName=name, ChangeSetName=change),
                   opaque=CLOCK, unordered=("Changes", "Parameters"))
    # A stack that exists only as an unexecuted change set.
    snapshot.match("stack-in-review", [s["StackStatus"] for s in cfn.describe_stacks(
        StackName=name)["Stacks"]])
    snapshot.match("execute", cfn.execute_change_set(StackName=name, ChangeSetName=change))
    cfn.get_waiter("stack_create_complete").wait(StackName=name, WaiterConfig=FAST)
    snapshot.match("after", [s["StackStatus"] for s in cfn.describe_stacks(StackName=name)["Stacks"]])
    snapshot.error("execute-again", lambda: cfn.execute_change_set(
        StackName=name, ChangeSetName=change))


def test_a_resource_that_fails_rolls_the_stack_back(client, names, cleanup, snapshot, eventually):
    cfn, sqs = client("cloudformation"), client("sqs")
    queue = names("queue")
    template = {"Resources": {
        "Good": {"Type": "AWS::SQS::Queue", "Properties": {"QueueName": queue}},
        # A timeout SQS refuses, so the resource fails after Good was made.
        "Bad": {"Type": "AWS::SQS::Queue", "DependsOn": "Good",
                "Properties": {"VisibilityTimeout": 99999}},
    }}
    name = names("stack")

    def delete():
        cfn.delete_stack(StackName=name)
        cfn.get_waiter("stack_delete_complete").wait(StackName=name, WaiterConfig=FAST)

    cleanup(delete)
    # AWS accepts the call and fails the stack afterwards; a target that does
    # the work before answering may refuse here instead. Either way the stack
    # is left to be read, and what it says is what is compared.
    snapshot.outcome("create", lambda: cfn.create_stack(
        StackName=name, TemplateBody=json.dumps(template)))

    def settled():
        s = cfn.describe_stacks(StackName=name)["Stacks"][0]
        assert not s["StackStatus"].endswith("IN_PROGRESS"), s["StackStatus"]
        return s["StackStatus"]

    snapshot.match("status", eventually(settled, timeout=300, every=2))
    snapshot.error("the-good-queue-was-taken-back", lambda: sqs.get_queue_url(QueueName=queue))
    snapshot.error("a-rolled-back-stack-cannot-be-updated", lambda: cfn.update_stack(
        StackName=name, TemplateBody=json.dumps({"Resources": {"Good": template["Resources"]["Good"]}})))
    snapshot.error("nor-created-over", lambda: cfn.create_stack(
        StackName=name, TemplateBody=json.dumps({"Resources": {"Good": template["Resources"]["Good"]}})))
    events = cfn.describe_stack_events(StackName=name)["StackEvents"]
    statuses = {(e["LogicalResourceId"], e["ResourceStatus"]) for e in events}
    # Whatever else the trail says, it must say that Bad failed and must
    # never say it was created.
    assert ("Bad", "CREATE_FAILED") in statuses, sorted(statuses)
    assert ("Bad", "CREATE_COMPLETE") not in statuses, sorted(statuses)
    snapshot.match("what-failed", sorted(s for s in statuses if s[1].endswith("FAILED")))


def test_validate_template(client, snapshot):
    cfn = client("cloudformation")
    snapshot.match("valid", cfn.validate_template(TemplateBody=json.dumps(TEMPLATE)),
                   unordered=("Parameters",))
    yaml = "Resources:\n  Q:\n    Type: AWS::SQS::Queue\n    Properties:\n      QueueName: !Sub '${AWS::StackName}-q'\n"
    snapshot.match("yaml-with-short-forms", cfn.validate_template(TemplateBody=yaml))
    snapshot.error("not-a-template", lambda: cfn.validate_template(TemplateBody="{nope"))
    snapshot.error("no-resources", lambda: cfn.validate_template(
        TemplateBody=json.dumps({"Description": "empty"})))
    snapshot.error("ref-to-nothing", lambda: cfn.validate_template(TemplateBody=json.dumps({
        "Resources": {"Q": {"Type": "AWS::SQS::Queue", "Properties": {"QueueName": {"Ref": "Ghost"}}}}})))
    snapshot.error("getatt-of-nothing", lambda: cfn.validate_template(TemplateBody=json.dumps({
        "Resources": {"Q": {"Type": "AWS::SQS::Queue"}},
        "Outputs": {"O": {"Value": {"Fn::GetAtt": ["Ghost", "Arn"]}}}})))
    snapshot.error("resource-without-a-type", lambda: cfn.validate_template(
        TemplateBody=json.dumps({"Resources": {"Q": {"Properties": {}}}})))


def test_refusals(client, names, cleanup, snapshot):
    cfn = client("cloudformation")
    absent = names("absent")
    body = json.dumps(TEMPLATE)
    snapshot.error("describe-absent", lambda: cfn.describe_stacks(StackName=absent))
    snapshot.error("update-absent", lambda: cfn.update_stack(StackName=absent, TemplateBody=body))
    snapshot.error("resources-of-absent", lambda: cfn.list_stack_resources(StackName=absent))
    # Deleting a stack that is not there is not an error.
    snapshot.match("delete-absent", cfn.delete_stack(StackName=absent))

    for leaf in ("missing-param", "bad-param", "unknown-param", "both-bodies"):
        cleanup(cfn.delete_stack, StackName=names(leaf))
    snapshot.error("missing-parameter", lambda: cfn.create_stack(
        StackName=names("missing-param"), TemplateBody=body, Parameters=params(QueueName="q")))
    snapshot.error("parameter-out-of-range", lambda: cfn.create_stack(
        StackName=names("bad-param"), TemplateBody=body,
        Parameters=params(QueueName="q", TopicName="t", Visibility=50000)))
    snapshot.error("parameter-not-in-template", lambda: cfn.create_stack(
        StackName=names("unknown-param"), TemplateBody=body,
        Parameters=params(QueueName="q", TopicName="t", Nope="x")))
    # Prefixed like every name here, so the refusal is CloudFormation's own and not the recorder policy's.
    snapshot.error("bad-stack-name", lambda: cfn.create_stack(
        StackName=names("has_underscore"), TemplateBody=body, Parameters=params(QueueName="q", TopicName="t")))
    snapshot.error("no-template", lambda: cfn.create_stack(StackName=names("both-bodies")))

    name, _ = stack(cfn, names, cleanup, Parameters=params(
        QueueName=names("queue"), TopicName=names("topic")))
    cfn.get_waiter("stack_create_complete").wait(StackName=name, WaiterConfig=FAST)
    snapshot.error("create-twice", lambda: cfn.create_stack(
        StackName=name, TemplateBody=body,
        Parameters=params(QueueName=names("queue"), TopicName=names("topic"))))
    snapshot.error("absent-resource", lambda: cfn.describe_stack_resource(
        StackName=name, LogicalResourceId="Ghost"))
    snapshot.error("absent-change-set", lambda: cfn.describe_change_set(
        StackName=name, ChangeSetName=absent))


def settled(cfn, eventually, name):
    """Wait for a stack to stop moving, and return where it stopped."""
    def read():
        s = cfn.describe_stacks(StackName=name)["Stacks"][0]
        assert not s["StackStatus"].endswith("IN_PROGRESS"), s["StackStatus"]
        return s["StackStatus"]
    return eventually(read, timeout=300, every=2)


# An SSM parameter SSM refuses: it fails after the queues beside it are made,
# which is the situation a rollback exists for.
def bad(param):
    """The parameter, named with the run prefix so the recorder role may touch it (and so a sweep finds it)."""
    return {"Type": "AWS::SSM::Parameter",
            "Properties": {"Name": f"/{param}/has space", "Type": "String", "Value": "v"}}


def trail(cfn, name):
    """A stack's events, oldest first, as (logical id, status)."""
    events = cfn.describe_stack_events(StackName=name)["StackEvents"]
    return [(e["LogicalResourceId"], e["ResourceStatus"]) for e in reversed(events)]


def test_a_failed_update_goes_back_to_the_previous_template(client, names, cleanup, snapshot, eventually):
    cfn, sqs = client("cloudformation"), client("sqs")
    queue, extra, param = names("queue"), names("extra"), names("param")
    v1 = {"Resources": {"Q": {"Type": "AWS::SQS::Queue",
                              "Properties": {"QueueName": queue, "VisibilityTimeout": 30}}}}
    name, _ = stack(cfn, names, cleanup, v1)
    cfn.get_waiter("stack_create_complete").wait(StackName=name, WaiterConfig=FAST)
    url = sqs.get_queue_url(QueueName=queue)["QueueUrl"]

    v2 = {"Resources": {
        "Q": {"Type": "AWS::SQS::Queue", "Properties": {"QueueName": queue, "VisibilityTimeout": 45}},
        "Extra": {"Type": "AWS::SQS::Queue", "Properties": {"QueueName": extra}},
        "Bad": {**bad(param), "DependsOn": ["Q", "Extra"]},
    }}
    snapshot.match("update", cfn.update_stack(StackName=name, TemplateBody=json.dumps(v2)))
    snapshot.match("status", settled(cfn, eventually, name))
    snapshot.match("the-queue-is-as-it-was", sqs.get_queue_attributes(
        QueueUrl=url, AttributeNames=["VisibilityTimeout"]))
    snapshot.error("what-the-update-added-is-gone", lambda: sqs.get_queue_url(QueueName=extra))
    snapshot.match("the-template-is-the-old-one",
                   sorted(cfn.get_template(StackName=name)["TemplateBody"]["Resources"]))
    statuses = set(trail(cfn, name))
    assert ("Bad", "CREATE_FAILED") in statuses or ("Bad", "UPDATE_FAILED") in statuses, sorted(statuses)
    snapshot.match("stack-level-events", [s for who, s in trail(cfn, name) if who == name])

    # It is a working stack again.
    snapshot.match("a-good-update-after", cfn.update_stack(StackName=name, TemplateBody=json.dumps(
        {"Resources": {"Q": {"Type": "AWS::SQS::Queue",
                             "Properties": {"QueueName": queue, "VisibilityTimeout": 60}}}})))
    snapshot.match("status-after", settled(cfn, eventually, name))


def test_an_update_deletes_what_its_template_drops(client, names, cleanup, snapshot, eventually):
    cfn, sqs = client("cloudformation"), client("sqs")
    keep, drop, held = names("keep"), names("drop"), names("held")
    q = lambda n, **extra: {"Type": "AWS::SQS::Queue", "Properties": {"QueueName": n}, **extra}
    name, _ = stack(cfn, names, cleanup, {"Resources": {
        "Keep": q(keep), "Drop": q(drop), "Held": q(held, DeletionPolicy="Retain")}})
    cfn.get_waiter("stack_create_complete").wait(StackName=name, WaiterConfig=FAST)
    cleanup(lambda: sqs.delete_queue(QueueUrl=sqs.get_queue_url(QueueName=held)["QueueUrl"]))

    cfn.update_stack(StackName=name, TemplateBody=json.dumps({"Resources": {"Keep": q(keep)}}))
    snapshot.match("status", settled(cfn, eventually, name))
    snapshot.error("the-dropped-queue-is-gone", lambda: sqs.get_queue_url(QueueName=drop))
    snapshot.match("the-kept-queue", sqs.get_queue_url(QueueName=keep))
    snapshot.match("the-retained-queue-outlives-its-stack-entry", sqs.get_queue_url(QueueName=held))
    snapshot.match("resources", sorted(r["LogicalResourceId"] for r in cfn.list_stack_resources(
        StackName=name)["StackResourceSummaries"]))
    snapshot.match("stack-level-events", [s for who, s in trail(cfn, name) if who == name])


def test_a_failed_create_can_be_left_or_deleted(client, names, cleanup, snapshot, eventually):
    cfn, sqs = client("cloudformation"), client("sqs")
    kept_q, gone_q, param = names("kept-queue"), names("gone-queue"), names("param")
    body = lambda queue: json.dumps({"Resources": {
        "Good": {"Type": "AWS::SQS::Queue", "Properties": {"QueueName": queue}},
        "Bad": {**bad(param), "DependsOn": "Good"}}})

    kept = names("kept")
    cleanup(lambda: (cfn.delete_stack(StackName=kept),
                     cfn.get_waiter("stack_delete_complete").wait(StackName=kept, WaiterConfig=FAST)))
    cfn.create_stack(StackName=kept, TemplateBody=body(kept_q), DisableRollback=True)
    snapshot.match("disable-rollback-status", settled(cfn, eventually, kept))
    snapshot.match("what-was-made-is-left", sqs.get_queue_url(QueueName=kept_q))
    snapshot.error("a-failed-create-cannot-be-updated", lambda: cfn.update_stack(
        StackName=kept, TemplateBody=body(kept_q).replace("has space", "fine")))

    gone = names("gone")
    made = cfn.create_stack(StackName=gone, TemplateBody=body(gone_q), OnFailure="DELETE")

    def deleted():
        s = cfn.describe_stacks(StackName=made["StackId"])["Stacks"][0]
        assert s["StackStatus"] == "DELETE_COMPLETE", s["StackStatus"]
        return s["StackStatus"]

    snapshot.match("on-failure-delete-status", eventually(deleted, timeout=300, every=2))
    snapshot.error("what-was-made-is-deleted", lambda: sqs.get_queue_url(QueueName=gone_q))
    snapshot.error("the-stack-is-gone-by-name", lambda: cfn.describe_stacks(StackName=gone))


def test_a_taken_name_fails_the_create(client, names, cleanup, snapshot, eventually):
    """A stack never takes over a resource it did not make: the create fails,
    and the queue that was there is neither changed nor deleted with it."""
    cfn, sqs = client("cloudformation"), client("sqs")
    theirs = names("theirs")
    url = sqs.create_queue(QueueName=theirs, Attributes={"VisibilityTimeout": "5"})["QueueUrl"]
    cleanup(sqs.delete_queue, QueueUrl=url)
    name, _ = stack(cfn, names, cleanup, {"Resources": {
        "Theirs": {"Type": "AWS::SQS::Queue",
                   "Properties": {"QueueName": theirs, "VisibilityTimeout": 30}}}})

    snapshot.match("status", settled(cfn, eventually, name))
    events = cfn.describe_stack_events(StackName=name)["StackEvents"]
    snapshot.match("why", [e.get("ResourceStatusReason") for e in events
                           if e["LogicalResourceId"] == "Theirs" and e["ResourceStatus"] == "CREATE_FAILED"])
    snapshot.match("their-queue-is-unchanged", sqs.get_queue_attributes(
        QueueUrl=url, AttributeNames=["VisibilityTimeout"]))

    cfn.delete_stack(StackName=name)
    cfn.get_waiter("stack_delete_complete").wait(StackName=name, WaiterConfig=FAST)
    # Unnamed, DescribeStacks lists live stacks only.
    assert name not in [s["StackName"] for s in cfn.describe_stacks()["Stacks"]]
    snapshot.match("their-queue-outlives-the-stack", sqs.get_queue_url(QueueName=theirs))


# Written ahead of a recording (UNVERIFIED until recorded): YAML templates, change set records, nested stacks, custom
# resources, dynamic references, IAM resources, SAM, termination protection and exports in use.

WAIT = {"Delay": 1, "MaxAttempts": 300}
CAPS = ["CAPABILITY_IAM", "CAPABILITY_NAMED_IAM", "CAPABILITY_AUTO_EXPAND"]


def deploy(cfn, names, cleanup, template, label="stack", wait=True, **kw):
    name = names(label)
    body = template if isinstance(template, str) else json.dumps(template)
    cfn.create_stack(StackName=name, TemplateBody=body, Capabilities=CAPS, **kw)

    def delete():
        cfn.update_termination_protection(StackName=name, EnableTerminationProtection=False)
        cfn.delete_stack(StackName=name)
        cfn.get_waiter("stack_delete_complete").wait(StackName=name, WaiterConfig=WAIT)

    cleanup(delete)
    if wait:
        cfn.get_waiter("stack_create_complete").wait(StackName=name, WaiterConfig=WAIT)
    return name


def outputs(cfn, name):
    stack = cfn.describe_stacks(StackName=name)["Stacks"][0]
    return {o["OutputKey"]: o["OutputValue"] for o in stack.get("Outputs", [])}


YAML = """
Parameters:
  Env: {Type: String, AllowedValues: [dev, prod], Default: dev}
  Names: {Type: CommaDelimitedList, Default: 'a,b,c'}
Mappings:
  Sizes:
    dev: {Memory: 128}
    prod: {Memory: 1024}
Conditions:
  IsProd: !Equals [!Ref Env, prod]
Resources:
  Q:
    Type: AWS::SQS::Queue
    Properties:
      QueueName: !Sub '${QueueName}'
      DelaySeconds: !If [IsProd, 5, !Ref AWS::NoValue]
  OnlyProd:
    Type: AWS::SQS::Queue
    Condition: IsProd
Outputs:
  Name: {Value: !GetAtt Q.QueueName}
  Second: {Value: !Select [1, !Ref Names]}
  Joined: {Value: !Join ['-', !Split [',', 'x,y,z']]}
  Mem: {Value: !FindInMap [Sizes, !Ref Env, Memory]}
  Cidr: {Value: !Select [1, !Cidr ['10.0.0.0/16', 3, 8]]}
  B64: {Value: !Base64 hi}
  Literal: {Value: !Sub '${!NotAVar}'}
"""


def test_a_yaml_template_with_conditions_and_mappings(client, names, cleanup, snapshot):
    cfn = client("cloudformation")
    queue = names("queue")
    template = YAML.replace("Parameters:\n", "Parameters:\n  QueueName: {Type: String}\n", 1)
    name = deploy(cfn, names, cleanup, template,
                  Parameters=[{"ParameterKey": "QueueName", "ParameterValue": queue}])
    snapshot.match("outputs", outputs(cfn, name))
    snapshot.match("resources", sorted((r["LogicalResourceId"], r["ResourceType"]) for r in cfn.list_stack_resources(
        StackName=name)["StackResourceSummaries"]))
    snapshot.match("summary", cfn.get_template_summary(StackName=name), unordered=("Parameters", "ResourceTypes"))


def test_a_change_set_records_what_it_would_change(client, names, cleanup, snapshot):
    cfn = client("cloudformation")
    queue = names("queue")
    template = {"Parameters": {"V": {"Type": "Number", "Default": 30}},
                "Resources": {"Q": {"Type": "AWS::SQS::Queue", "Properties": {"QueueName": queue, "VisibilityTimeout": {"Ref": "V"}}},
                              "P": {"Type": "AWS::SSM::Parameter", "Properties": {
                                  "Name": f"/{queue}/p", "Type": "String", "Value": {"Fn::GetAtt": ["Q", "Arn"]}}}}}
    name = deploy(cfn, names, cleanup, template)
    template["Resources"]["T"] = {"Type": "AWS::SNS::Topic", "Properties": {"TopicName": names("topic")}}
    change = names("change")
    cfn.create_change_set(StackName=name, ChangeSetName=change, TemplateBody=json.dumps(template),
                          Parameters=[{"ParameterKey": "V", "ParameterValue": "45"}])
    cfn.get_waiter("change_set_create_complete").wait(StackName=name, ChangeSetName=change, WaiterConfig=WAIT)
    described = cfn.describe_change_set(StackName=name, ChangeSetName=change)
    snapshot.match("changes", described["Changes"], unordered=("Changes",))
    snapshot.match("listed", [(s["ChangeSetName"], s["Status"], s["ExecutionStatus"]) for s in cfn.list_change_sets(
        StackName=name)["Summaries"]])
    cfn.delete_change_set(StackName=name, ChangeSetName=change)
    snapshot.error("deleted", lambda: cfn.describe_change_set(StackName=name, ChangeSetName=change))


def test_a_nested_stack_from_s3(client, names, cleanup, snapshot):
    cfn, s3 = client("cloudformation"), client("s3")
    bucket = names("bucket")
    s3.create_bucket(Bucket=bucket)
    cleanup(s3.delete_bucket, Bucket=bucket)
    child = {"Parameters": {"QueueName": {"Type": "String"}},
             "Resources": {"Q": {"Type": "AWS::SQS::Queue", "Properties": {"QueueName": {"Ref": "QueueName"}}}},
             "Outputs": {"Arn": {"Value": {"Fn::GetAtt": ["Q", "Arn"]}}}}
    s3.put_object(Bucket=bucket, Key="child.json", Body=json.dumps(child).encode())
    cleanup(s3.delete_object, Bucket=bucket, Key="child.json")
    queue = names("queue")
    parent = {"Resources": {"Child": {"Type": "AWS::CloudFormation::Stack", "Properties": {
        "TemplateURL": f"https://{bucket}.s3.amazonaws.com/child.json", "Parameters": {"QueueName": queue}}}},
        "Outputs": {"FromChild": {"Value": {"Fn::GetAtt": ["Child", "Outputs.Arn"]}}}}
    name = deploy(cfn, names, cleanup, parent)
    snapshot.match("outputs", outputs(cfn, name))
    child_id = cfn.describe_stack_resource(StackName=name, LogicalResourceId="Child")["StackResourceDetail"]["PhysicalResourceId"]
    nested = cfn.describe_stacks(StackName=child_id)["Stacks"][0]
    snapshot.match("child", {k: nested[k] for k in ("StackStatus", "ParentId", "RootId")})


CUSTOM = """
import cfnresponse

def handler(event, context):
    data = {"Doubled": str(int(event["ResourceProperties"]["Number"]) * 2)}
    cfnresponse.send(event, context, cfnresponse.SUCCESS, data, "custom-" + event["LogicalResourceId"])
"""


def test_a_custom_resource_backed_by_an_inline_function(client, names, cleanup, snapshot):
    cfn, logs = client("cloudformation"), client("logs")
    fn = names("fn")
    # The function writes its log group when it runs; the stack never owns it, so it outlives the stack unless removed.
    cleanup(logs.delete_log_group, logGroupName=f"/aws/lambda/{fn}")
    trust = {"Version": "2012-10-17", "Statement": [{"Effect": "Allow", "Principal": {"Service": "lambda.amazonaws.com"},
                                                     "Action": "sts:AssumeRole"}]}
    template = {"Resources": {
        "Role": {"Type": "AWS::IAM::Role", "Properties": {"RoleName": names("role"), "AssumeRolePolicyDocument": trust,
                 "ManagedPolicyArns": ["arn:aws:iam::aws:policy/service-role/AWSLambdaBasicExecutionRole"]}},
        "Fn": {"Type": "AWS::Lambda::Function", "Properties": {"FunctionName": fn, "Runtime": "python3.12",
               "Handler": "index.handler", "Role": {"Fn::GetAtt": ["Role", "Arn"]}, "Code": {"ZipFile": CUSTOM}, "Timeout": 30}},
        "Custom": {"Type": "Custom::Doubler", "Properties": {"ServiceToken": {"Fn::GetAtt": ["Fn", "Arn"]}, "Number": 21}}},
        "Outputs": {"Doubled": {"Value": {"Fn::GetAtt": ["Custom", "Doubled"]}}, "Id": {"Value": {"Ref": "Custom"}}}}
    name = deploy(cfn, names, cleanup, template, label="custom")
    snapshot.match("outputs", outputs(cfn, name))


def test_dynamic_references_resolve_at_create(client, names, cleanup, snapshot):
    cfn, ssm = client("cloudformation"), client("ssm")
    source = f"/{names('src')}"
    ssm.put_parameter(Name=source, Value="from-ssm", Type="String")
    cleanup(ssm.delete_parameter, Name=source)
    target = f"/{names('dst')}"
    template = {"Resources": {"P": {"Type": "AWS::SSM::Parameter", "Properties": {
        "Name": target, "Type": "String", "Value": f"x-{{{{resolve:ssm:{source}}}}}"}}}}
    deploy(cfn, names, cleanup, template)
    snapshot.match("resolved", ssm.get_parameter(Name=target)["Parameter"]["Value"])


def test_iam_resources_land_in_iam(client, names, cleanup, snapshot):
    cfn, iam = client("cloudformation"), client("iam")
    role = names("role")
    trust = {"Version": "2012-10-17", "Statement": [{"Effect": "Allow", "Principal": {"Service": "lambda.amazonaws.com"},
                                                     "Action": "sts:AssumeRole"}]}
    template = {"Resources": {"R": {"Type": "AWS::IAM::Role", "Properties": {"RoleName": role, "AssumeRolePolicyDocument": trust,
                "Policies": [{"PolicyName": "inline", "PolicyDocument": {"Version": "2012-10-17", "Statement": [
                    {"Effect": "Allow", "Action": "sqs:SendMessage", "Resource": "*"}]}}]}}},
                "Outputs": {"Arn": {"Value": {"Fn::GetAtt": ["R", "Arn"]}}}}
    name = deploy(cfn, names, cleanup, template)
    snapshot.match("outputs", outputs(cfn, name))
    snapshot.match("inline", iam.list_role_policies(RoleName=role)["PolicyNames"])


def test_a_sam_template(client, names, cleanup, snapshot):
    cfn = client("cloudformation")
    template = {"Transform": "AWS::Serverless-2016-10-31", "Resources": {
        "Table": {"Type": "AWS::Serverless::SimpleTable"},
        "Fn": {"Type": "AWS::Serverless::Function", "Properties": {"Runtime": "python3.12", "Handler": "index.handler",
               "InlineCode": "def handler(e, c):\n    return 1\n", "Environment": {"Variables": {"TABLE": {"Ref": "Table"}}}}}}}
    name = deploy(cfn, names, cleanup, template, label="sam")
    snapshot.match("resources", sorted((r["LogicalResourceId"], r["ResourceType"]) for r in cfn.list_stack_resources(
        StackName=name)["StackResourceSummaries"]))
    processed = cfn.get_template(StackName=name, TemplateStage="Processed")["TemplateBody"]
    snapshot.match("processed-types", sorted({r["Type"] for r in processed["Resources"].values()}))


def test_termination_protection_keeps_a_stack(client, names, cleanup, snapshot):
    cfn = client("cloudformation")
    name = deploy(cfn, names, cleanup, {"Resources": {"Q": {"Type": "AWS::SQS::Queue", "Properties": {"QueueName": names("q")}}}},
                  EnableTerminationProtection=True)
    snapshot.error("protected", lambda: cfn.delete_stack(StackName=name))
    cfn.update_termination_protection(StackName=name, EnableTerminationProtection=False)
    snapshot.match("unprotected", cfn.describe_stacks(StackName=name)["Stacks"][0]["EnableTerminationProtection"])


def test_an_export_in_use_keeps_its_stack(client, names, cleanup, snapshot, eventually):
    cfn = client("cloudformation")
    export = names("export")
    exporter = deploy(cfn, names, cleanup, {"Resources": {"Q": {"Type": "AWS::SQS::Queue", "Properties": {"QueueName": names("q")}}},
                                            "Outputs": {"U": {"Value": {"Ref": "Q"}, "Export": {"Name": export}}}}, label="exporter")
    importer = deploy(cfn, names, cleanup, {"Resources": {"P": {"Type": "AWS::SSM::Parameter", "Properties": {
        "Name": f"/{names('p')}", "Type": "String", "Value": {"Fn::ImportValue": export}}}}}, label="importer")
    snapshot.match("imports", cfn.list_imports(ExportName=export)["Imports"] == [importer])
    cfn.delete_stack(StackName=exporter)

    def settled():
        s = cfn.describe_stacks(StackName=exporter)["Stacks"][0]
        assert not s["StackStatus"].endswith("IN_PROGRESS"), s["StackStatus"]
        return s["StackStatus"]

    snapshot.match("exporter-status", eventually(settled, timeout=300, every=2))


# Written ahead of a recording (UNVERIFIED until recorded): CancelUpdateStack, SignalResource, drift detection,
# DescribeEvents, the hook reads and the account limits.

def waiting_for(count, timeout):
    """A wait condition that waits for SignalResource (what `cfn-signal --stack --resource` calls)."""
    return {"Type": "AWS::CloudFormation::WaitCondition",
            "CreationPolicy": {"ResourceSignal": {"Count": count, "Timeout": timeout}}}


def resource_status(cfn, name, logical):
    """The resource's status, or None before the stack has it."""
    for r in cfn.list_stack_resources(StackName=name)["StackResourceSummaries"]:
        if r["LogicalResourceId"] == logical:
            return r["ResourceStatus"]
    return None


def test_cancel_update_stack_rolls_the_update_back(client, names, cleanup, snapshot, eventually):
    cfn, sqs = client("cloudformation"), client("sqs")
    queue, extra = names("queue"), names("extra")
    q = lambda n: {"Type": "AWS::SQS::Queue", "Properties": {"QueueName": n}}
    name = deploy(cfn, names, cleanup, {"Resources": {"Q": q(queue)}}, label="cancel")
    snapshot.error("nothing-to-cancel", lambda: cfn.cancel_update_stack(StackName=name))
    snapshot.error("cancel-absent", lambda: cfn.cancel_update_stack(StackName=names("absent")))

    cfn.update_stack(StackName=name, TemplateBody=json.dumps({"Resources": {
        "Q": q(queue), "Extra": q(extra), "Wait": {**waiting_for(1, "PT1H"), "DependsOn": "Extra"}}}))

    def waits():
        assert resource_status(cfn, name, "Wait") == "CREATE_IN_PROGRESS"
    eventually(waits, timeout=300, every=2)
    snapshot.match("cancel", cfn.cancel_update_stack(StackName=name))
    snapshot.match("status", settled(cfn, eventually, name))
    snapshot.error("the-update-queue-is-gone", lambda: sqs.get_queue_url(QueueName=extra))
    snapshot.match("stack-level-events", [s for who, s in trail(cfn, name) if who == name])
    snapshot.match("wait-condition-events", [s for who, s in trail(cfn, name) if who == "Wait"])


def test_signal_resource_completes_a_wait_condition(client, names, cleanup, snapshot, eventually):
    cfn = client("cloudformation")
    name = deploy(cfn, names, cleanup, {"Resources": {"Wait": waiting_for(2, "PT10M")},
                                        "Outputs": {"Data": {"Value": {"Fn::GetAtt": ["Wait", "Data"]}}}},
                  label="signal", wait=False)

    def waits():
        assert resource_status(cfn, name, "Wait") == "CREATE_IN_PROGRESS"
    eventually(waits, timeout=300, every=2)
    snapshot.match("first", cfn.signal_resource(StackName=name, LogicalResourceId="Wait", UniqueId="one",
                                                 Status="SUCCESS"))
    cfn.signal_resource(StackName=name, LogicalResourceId="Wait", UniqueId="two", Status="SUCCESS")
    cfn.get_waiter("stack_create_complete").wait(StackName=name, WaiterConfig=WAIT)
    snapshot.match("data", outputs(cfn, name))
    snapshot.match("wait-condition-events", [(s, r) for who, s, r in (
        (e["LogicalResourceId"], e["ResourceStatus"], e.get("ResourceStatusReason"))
        for e in reversed(cfn.describe_stack_events(StackName=name)["StackEvents"])) if who == "Wait"])
    snapshot.outcome("signal-after-complete", lambda: cfn.signal_resource(
        StackName=name, LogicalResourceId="Wait", UniqueId="three", Status="SUCCESS"))
    snapshot.outcome("signal-absent-resource", lambda: cfn.signal_resource(
        StackName=name, LogicalResourceId="Ghost", UniqueId="x", Status="SUCCESS"))
    snapshot.error("signal-absent-stack", lambda: cfn.signal_resource(
        StackName=names("absent"), LogicalResourceId="Wait", UniqueId="x", Status="SUCCESS"))


def test_a_failure_signal_fails_the_wait_condition(client, names, cleanup, snapshot, eventually):
    cfn = client("cloudformation")
    name = deploy(cfn, names, cleanup, {"Resources": {"Wait": waiting_for(1, "PT10M")}}, label="signal-fail", wait=False)

    def waits():
        assert resource_status(cfn, name, "Wait") == "CREATE_IN_PROGRESS"
    eventually(waits, timeout=300, every=2)
    cfn.signal_resource(StackName=name, LogicalResourceId="Wait", UniqueId="bad", Status="FAILURE")
    snapshot.match("status", settled(cfn, eventually, name))
    snapshot.match("wait-condition-events", [(s, r) for who, s, r in (
        (e["LogicalResourceId"], e["ResourceStatus"], e.get("ResourceStatusReason"))
        for e in reversed(cfn.describe_stack_events(StackName=name)["StackEvents"])) if who == "Wait"])


def drift_results(cfn, name):
    drifts = cfn.describe_stack_resource_drifts(StackName=name)["StackResourceDrifts"]
    return sorted(({k: d.get(k) for k in ("LogicalResourceId", "ResourceType", "StackResourceDriftStatus")}
                   | {"Differences": sorted((p["PropertyPath"], p["DifferenceType"], p["ExpectedValue"], p["ActualValue"])
                                            for p in d.get("PropertyDifferences", []))}
                   for d in drifts), key=lambda d: d["LogicalResourceId"])


def detect(cfn, eventually, name, **kw):
    detection = cfn.detect_stack_drift(StackName=name, **kw)["StackDriftDetectionId"]

    def done():
        s = cfn.describe_stack_drift_detection_status(StackDriftDetectionId=detection)
        assert s["DetectionStatus"] != "DETECTION_IN_PROGRESS", s
        return {k: s.get(k) for k in ("DetectionStatus", "StackDriftStatus", "DriftedStackResourceCount")}
    return eventually(done, timeout=300, every=2)


def test_drift_detection_finds_changes_made_out_of_band(client, names, cleanup, snapshot, eventually):
    cfn, sqs, ssm = client("cloudformation"), client("sqs"), client("ssm")
    queue, param = names("queue"), f"/{names('param')}"
    name = deploy(cfn, names, cleanup, {"Resources": {
        "Queue": {"Type": "AWS::SQS::Queue", "Properties": {"QueueName": queue, "VisibilityTimeout": 30}},
        "Param": {"Type": "AWS::SSM::Parameter", "Properties": {"Name": param, "Type": "String", "Value": "one"}},
        "Handle": {"Type": "AWS::CloudFormation::WaitConditionHandle"},
    }}, label="drift")
    snapshot.match("before", cfn.describe_stacks(StackName=name)["Stacks"][0]["DriftInformation"]["StackDriftStatus"])
    snapshot.match("in-sync", detect(cfn, eventually, name))
    snapshot.match("in-sync-resources", drift_results(cfn, name))

    url = sqs.get_queue_url(QueueName=queue)["QueueUrl"]
    sqs.set_queue_attributes(QueueUrl=url, Attributes={"VisibilityTimeout": "45"})
    ssm.put_parameter(Name=param, Value="two", Type="String", Overwrite=True)
    snapshot.match("drifted", detect(cfn, eventually, name))
    snapshot.match("drifted-resources", drift_results(cfn, name))
    snapshot.match("only-modified", sorted(d["LogicalResourceId"] for d in cfn.describe_stack_resource_drifts(
        StackName=name, StackResourceDriftStatusFilters=["MODIFIED"])["StackResourceDrifts"]))
    stack = cfn.describe_stacks(StackName=name)["Stacks"][0]
    snapshot.match("stack-drift", stack["DriftInformation"]["StackDriftStatus"])
    snapshot.match("resource-drift", sorted((r["LogicalResourceId"], r["DriftInformation"]["StackResourceDriftStatus"])
                                            for r in cfn.list_stack_resources(StackName=name)["StackResourceSummaries"]))

    sqs.set_queue_attributes(QueueUrl=url, Attributes={"VisibilityTimeout": "30"})
    one = cfn.detect_stack_resource_drift(StackName=name, LogicalResourceId="Queue")["StackResourceDrift"]
    snapshot.match("queue-put-back", one["StackResourceDriftStatus"])
    snapshot.error("handle-not-checked", lambda: cfn.detect_stack_resource_drift(
        StackName=name, LogicalResourceId="Handle"))
    snapshot.outcome("absent-resource", lambda: cfn.detect_stack_drift(StackName=name, LogicalResourceIds=["Ghost"]))

    ssm.delete_parameter(Name=param)
    snapshot.match("deleted", detect(cfn, eventually, name, LogicalResourceIds=["Param"]))
    snapshot.match("deleted-resource", [d for d in drift_results(cfn, name) if d["LogicalResourceId"] == "Param"])


def test_describe_events_of_an_operation(client, names, cleanup, snapshot):
    cfn = client("cloudformation")
    name = names("events")
    made = cfn.create_stack(StackName=name, TemplateBody=json.dumps(
        {"Resources": {"Q": {"Type": "AWS::SQS::Queue", "Properties": {"QueueName": names("q")}}}}))

    def delete():
        cfn.delete_stack(StackName=name)
        cfn.get_waiter("stack_delete_complete").wait(StackName=name, WaiterConfig=WAIT)
    cleanup(delete)
    cfn.get_waiter("stack_create_complete").wait(StackName=name, WaiterConfig=WAIT)
    events = cfn.describe_events(OperationId=made["OperationId"])["OperationEvents"]
    snapshot.match("shape", sorted({(e.get("OperationType") or "", e.get("OperationStatus") or "", e.get("EventType") or "",
                                     e.get("LogicalResourceId") == name, e.get("ResourceStatus") or "") for e in events}))
    snapshot.match("by-stack", len(cfn.describe_events(StackName=name)["OperationEvents"]) >= len(events))
    snapshot.match("failed-only", cfn.describe_events(OperationId=made["OperationId"],
                                                      Filters={"FailedEvents": True})["OperationEvents"])
    snapshot.error("nothing-named", lambda: cfn.describe_events())


def test_hooks_and_account_limits(client, names, cleanup, snapshot):
    cfn = client("cloudformation")
    name = deploy(cfn, names, cleanup, {"Resources": {"Q": {"Type": "AWS::SQS::Queue", "Properties": {"QueueName": names("q")}}}},
                  label="hooks")
    cs = cfn.create_change_set(StackName=name, ChangeSetName=names("cs"), TemplateBody=json.dumps({"Resources": {
        "Q": {"Type": "AWS::SQS::Queue", "Properties": {"QueueName": names("q"), "DelaySeconds": 1}}}}))
    cfn.get_waiter("change_set_create_complete").wait(ChangeSetName=cs["Id"], WaiterConfig=WAIT)
    hooks = cfn.describe_change_set_hooks(ChangeSetName=cs["Id"])
    snapshot.match("change-set-hooks", {k: hooks.get(k) for k in ("Hooks", "Status")})
    snapshot.error("hooks-of-absent-change-set", lambda: cfn.describe_change_set_hooks(
        StackName=name, ChangeSetName=names("absent")))
    snapshot.match("hook-results", cfn.list_hook_results(TargetType="CHANGE_SET", TargetId=cs["Id"]).get("HookResults"))
    snapshot.error("hook-result-absent", lambda: cfn.get_hook_result(HookResultId="00000000-0000-0000-0000-000000000000"))
    snapshot.match("limits", sorted(l["Name"] for l in cfn.describe_account_limits()["AccountLimits"]))


def test_import_existing_resources_adopts_a_retained_queue(client, names, cleanup, snapshot):
    cfn, sqs = client("cloudformation"), client("sqs")
    queue, name, change = names("queue"), names("stack"), names("change")
    url = sqs.create_queue(QueueName=queue)["QueueUrl"]
    cleanup(sqs.delete_queue, QueueUrl=url)

    def delete():
        cfn.delete_stack(StackName=name)
        cfn.get_waiter("stack_delete_complete").wait(StackName=name, WaiterConfig=FAST)

    cleanup(delete)
    template = {"Resources": {
        "Queue": {"Type": "AWS::SQS::Queue", "DeletionPolicy": "Retain", "Properties": {"QueueName": queue}},
        "Pointer": {"Type": "AWS::SSM::Parameter", "Properties": {
            "Name": f"/{queue}/arn", "Type": "String", "Value": {"Fn::GetAtt": ["Queue", "Arn"]}}}}}
    cfn.create_change_set(StackName=name, ChangeSetName=change, ChangeSetType="CREATE",
                          TemplateBody=json.dumps(template), ImportExistingResources=True)
    cfn.get_waiter("change_set_create_complete").wait(StackName=name, ChangeSetName=change, WaiterConfig=FAST)
    described = cfn.describe_change_set(StackName=name, ChangeSetName=change)
    snapshot.match("changes", sorted(
        (c["ResourceChange"]["LogicalResourceId"], c["ResourceChange"]["Action"]) for c in described["Changes"]))
    cfn.execute_change_set(StackName=name, ChangeSetName=change)
    cfn.get_waiter("stack_create_complete").wait(StackName=name, WaiterConfig=FAST)
    snapshot.match("resources", sorted(
        (r["LogicalResourceId"], r["ResourceStatus"]) for r in cfn.list_stack_resources(
            StackName=name)["StackResourceSummaries"]))
    snapshot.match("queue-physical-id", cfn.describe_stack_resource(
        StackName=name, LogicalResourceId="Queue")["StackResourceDetail"]["PhysicalResourceId"] == url)
    cfn.delete_stack(StackName=name)
    cfn.get_waiter("stack_delete_complete").wait(StackName=name, WaiterConfig=FAST)
    snapshot.match("queue-kept", sqs.get_queue_url(QueueName=queue)["QueueUrl"] == url)
