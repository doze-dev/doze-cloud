"""Lambda through boto3: real code, really run.

The functions are Python. On AWS that is the python3.12 runtime; on doze-aws
it is whatever python3 the host has, which is why the handlers use nothing
past the standard library.
"""

import json
import re

from botocore.exceptions import ClientError

from harness.helpers import zip_bytes

BASIC = "arn:aws:iam::aws:policy/service-role/AWSLambdaBasicExecutionRole"
SQS_EXEC = "arn:aws:iam::aws:policy/service-role/AWSLambdaSQSQueueExecutionRole"

ECHO = '''
import os

def handler(event, context):
    if event.get("fail"):
        raise ValueError("asked to fail")
    return {"echo": event, "greeting": os.environ.get("GREETING", "unset"),
            "function": context.function_name, "version": context.function_version}
'''

FAST = {"Delay": 1, "MaxAttempts": 120}

URL_NEEDS_BOTH = ("Forbidden. Invoking a Function URL requires both the lambda:InvokeFunctionUrl and lambda:InvokeFunction "
                  "permissions. For troubleshooting, see: https://docs.aws.amazon.com/lambda/latest/dg/urls-auth.html")

# Clock readings and where AWS keeps the code: not ours to match.
MINTED = ("LastModified", "Location", "RepositoryType")
# Lifecycle the two sides move through at different speeds. What a function
# settles into is compared; how long it spent Pending is not.
SETTLING = ("State", "StateReason", "StateReasonCode", "LastUpdateStatus",
            "LastUpdateStatusReason", "LastUpdateStatusReasonCode")
# The exact runtime build AWS happens to be on this week.
RUNTIME_BUILD = ("RuntimeVersionConfig",)


def function(lam, names, cleanup, role, source=ECHO, label="fn", **kw):
    name = names(label)
    made = lam.create_function(
        FunctionName=name, Runtime="python3.12", Role=role, Handler="index.handler",
        Code={"ZipFile": zip_bytes({"index.py": source})}, Timeout=10, **kw)
    cleanup(lam.delete_function, FunctionName=name)
    lam.get_waiter("function_active_v2").wait(FunctionName=name, WaiterConfig=FAST)
    return name, made


def invoke(lam, name, payload, **kw):
    r = lam.invoke(FunctionName=name, Payload=json.dumps(payload).encode(), **kw)
    r["Payload"] = json.loads(r["Payload"].read() or b"null")
    return r


def test_function_lifecycle_and_invoke(client, names, cleanup, snapshot, service_role):
    lam = client("lambda")
    name, made = function(lam, names, cleanup, service_role("lambda", BASIC),
                          Description="conformance", Environment={"Variables": {"GREETING": "hello"}})
    snapshot.match("create", made, opaque=MINTED, drop=SETTLING + RUNTIME_BUILD)
    snapshot.match("configuration", lam.get_function_configuration(FunctionName=name),
                   opaque=MINTED, drop=RUNTIME_BUILD)
    got = lam.get_function(FunctionName=name)
    snapshot.match("get", got, opaque=MINTED, drop=RUNTIME_BUILD)

    snapshot.match("invoke", invoke(lam, name, {"n": 1}))
    snapshot.match("invoke-fails", invoke(lam, name, {"fail": True}), drop=("stackTrace", "requestId"))
    snapshot.match("invoke-async", lam.invoke(
        FunctionName=name, InvocationType="Event", Payload=b"{}"), drop=("Payload",))
    snapshot.match("invoke-dry-run", lam.invoke(
        FunctionName=name, InvocationType="DryRun", Payload=b"{}"), drop=("Payload",))

    snapshot.match("update-configuration", lam.update_function_configuration(
        FunctionName=name, Environment={"Variables": {"GREETING": "goodbye"}}, MemorySize=256),
        opaque=MINTED, drop=SETTLING + RUNTIME_BUILD)
    lam.get_waiter("function_updated_v2").wait(FunctionName=name, WaiterConfig=FAST)
    snapshot.match("invoke-after-update", invoke(lam, name, {"n": 2}))

    snapshot.match("delete", lam.delete_function(FunctionName=name))
    snapshot.error("get-deleted", lambda: lam.get_function(FunctionName=name))


def test_versions_and_aliases(client, names, cleanup, snapshot, service_role, eventually):
    lam = client("lambda")
    name, _ = function(lam, names, cleanup, service_role("lambda", BASIC),
                       Environment={"Variables": {"GREETING": "one"}})

    v1 = snapshot.match("publish-v1", lam.publish_version(FunctionName=name, Description="first"),
                        opaque=MINTED, drop=SETTLING + RUNTIME_BUILD)
    snapshot.match("publish-unchanged", lam.publish_version(FunctionName=name),
                   opaque=MINTED, drop=SETTLING + RUNTIME_BUILD)

    lam.update_function_configuration(
        FunctionName=name, Environment={"Variables": {"GREETING": "two"}})
    lam.get_waiter("function_updated_v2").wait(FunctionName=name, WaiterConfig=FAST)
    snapshot.match("publish-v2", lam.publish_version(FunctionName=name),
                   opaque=MINTED, drop=SETTLING + RUNTIME_BUILD)

    # A published version is frozen: v1 still says what it said.
    snapshot.match("invoke-v1", invoke(lam, name, {}, Qualifier=v1["Version"]))
    snapshot.match("invoke-latest", invoke(lam, name, {}))

    snapshot.match("create-alias", lam.create_alias(
        FunctionName=name, Name="live", FunctionVersion="1"))
    snapshot.match("invoke-alias", invoke(lam, name, {}, Qualifier="live"))
    snapshot.match("repoint-alias", lam.update_alias(
        FunctionName=name, Name="live", FunctionVersion="2"))
    # An alias moved is eventually consistent on AWS: the 2026-11-15 recording ran version 1 straight after the move. What it
    # settles into is compared.
    def repointed():
        r = invoke(lam, name, {}, Qualifier="live")
        assert r["ExecutedVersion"] == "2", "the alias still runs the old version"
        return r

    snapshot.match("invoke-alias-repointed", eventually(repointed))
    snapshot.match("versions", [v["Version"] for v in lam.list_versions_by_function(
        FunctionName=name)["Versions"]])
    snapshot.match("aliases", lam.list_aliases(FunctionName=name))

    snapshot.error("alias-to-absent-version", lambda: lam.create_alias(
        FunctionName=name, Name="ghost", FunctionVersion="9"))
    snapshot.error("alias-twice", lambda: lam.create_alias(
        FunctionName=name, Name="live", FunctionVersion="1"))
    snapshot.error("change-a-published-version", lambda: lam.update_function_configuration(
        FunctionName=f"{name}:1", MemorySize=512))
    snapshot.match("delete-alias", lam.delete_alias(FunctionName=name, Name="live"))
    snapshot.match("delete-v1", lam.delete_function(FunctionName=name, Qualifier="1"))


def test_permissions(client, names, cleanup, snapshot, service_role, target):
    lam = client("lambda")
    name, _ = function(lam, names, cleanup, service_role("lambda", BASIC))
    snapshot.error("no-policy-yet", lambda: lam.get_policy(FunctionName=name))

    added = lam.add_permission(
        FunctionName=name, StatementId="sns", Action="lambda:InvokeFunction",
        Principal="sns.amazonaws.com",
        SourceArn=f"arn:aws:sns:{target.region}:{target.account}:{names('topic')}")
    snapshot.match("add", json.loads(added["Statement"]))
    snapshot.match("policy", json.loads(lam.get_policy(FunctionName=name)["Policy"]))
    snapshot.error("add-twice", lambda: lam.add_permission(
        FunctionName=name, StatementId="sns", Action="lambda:InvokeFunction",
        Principal="sns.amazonaws.com"))
    snapshot.match("remove", lam.remove_permission(FunctionName=name, StatementId="sns"))
    snapshot.error("remove-again", lambda: lam.remove_permission(
        FunctionName=name, StatementId="sns"))


def test_a_queue_drives_the_function(client, names, cleanup, snapshot, service_role, eventually):
    """An event source mapping, proved by what the function logs: the message
    body, which only an invocation with that record could have printed."""
    lam, sqs, logs = client("lambda"), client("sqs"), client("logs")
    source = '''
def handler(event, context):
    for record in event["Records"]:
        print("CONSUMED", record["body"], record["eventSource"])
'''
    name, _ = function(lam, names, cleanup, service_role("lambda", BASIC, SQS_EXEC), source)
    cleanup(logs.delete_log_group, logGroupName=f"/aws/lambda/{name}")
    url = sqs.create_queue(QueueName=names("queue"))["QueueUrl"]
    cleanup(sqs.delete_queue, QueueUrl=url)
    arn = sqs.get_queue_attributes(QueueUrl=url, AttributeNames=["QueueArn"])["Attributes"]["QueueArn"]

    made = lam.create_event_source_mapping(FunctionName=name, EventSourceArn=arn, BatchSize=1)
    cleanup(lam.delete_event_source_mapping, UUID=made["UUID"])
    snapshot.match("create-mapping", made, opaque=MINTED, drop=("State", "StateTransitionReason"))

    def enabled():
        got = lam.get_event_source_mapping(UUID=made["UUID"])
        assert got["State"] == "Enabled", got["State"]
        return got

    snapshot.match("mapping", eventually(enabled, timeout=120), opaque=MINTED)
    sqs.send_message(QueueUrl=url, MessageBody="order-42")

    def logged():
        try:
            r = logs.filter_log_events(logGroupName=f"/aws/lambda/{name}", filterPattern="CONSUMED")
        except logs.exceptions.ResourceNotFoundException:
            raise AssertionError("the function has not logged yet")
        assert r["events"], "no CONSUMED line yet"
        return [e["message"].strip() for e in r["events"]]

    snapshot.match("consumed", eventually(logged, timeout=120))
    # A message the function handled is deleted from the queue for it.
    def drained():
        r = sqs.receive_message(QueueUrl=url, WaitTimeSeconds=1)
        assert not r.get("Messages"), "still on the queue"
        return True

    snapshot.match("queue-is-empty", eventually(drained, timeout=60))


def test_refusals(client, names, cleanup, snapshot, service_role, target):
    lam = client("lambda")
    absent = names("absent")
    role = service_role("lambda", BASIC)
    code = {"ZipFile": zip_bytes({"index.py": ECHO})}
    snapshot.error("get-absent", lambda: lam.get_function(FunctionName=absent))
    snapshot.error("invoke-absent", lambda: lam.invoke(FunctionName=absent))
    snapshot.error("delete-absent", lambda: lam.delete_function(FunctionName=absent))
    snapshot.error("absent-mapping", lambda: lam.get_event_source_mapping(
        UUID="00000000-0000-4000-8000-000000000000"))

    for leaf in ("bad-runtime", "not-a-zip", "bad-role"):
        cleanup(lam.delete_function, FunctionName=names(leaf))
    snapshot.error("bad-runtime", lambda: lam.create_function(
        FunctionName=names("bad-runtime"), Runtime="cobol85", Role=role,
        Handler="index.handler", Code=code))
    snapshot.error("not-a-zip", lambda: lam.create_function(
        FunctionName=names("not-a-zip"), Runtime="python3.12", Role=role,
        Handler="index.handler", Code={"ZipFile": b"this is not a zip"}))
    snapshot.error("role-is-not-an-arn", lambda: lam.create_function(
        FunctionName=names("bad-role"), Runtime="python3.12", Role="not-an-arn",
        Handler="index.handler", Code=code))

    name, _ = function(lam, names, cleanup, role)
    snapshot.error("create-twice", lambda: lam.create_function(
        FunctionName=name, Runtime="python3.12", Role=role, Handler="index.handler", Code=code))
    snapshot.error("absent-qualifier", lambda: lam.invoke(FunctionName=name, Qualifier="9"))
    snapshot.error("payload-not-json", lambda: lam.invoke(FunctionName=name, Payload=b"{not json"))
    # Fifteen minutes was the ceiling for years; the current service model
    # allows more. Whichever AWS does with 901, do that.
    snapshot.outcome("timeout-past-fifteen-minutes", lambda: lam.update_function_configuration(
        FunctionName=name, Timeout=901), opaque=MINTED, drop=SETTLING + RUNTIME_BUILD)
    snapshot.error("timeout-of-a-day", lambda: lam.update_function_configuration(
        FunctionName=name, Timeout=86400))
    snapshot.error("mapping-to-absent-queue", lambda: lam.create_event_source_mapping(
        FunctionName=name,
        EventSourceArn=f"arn:aws:sqs:{target.region}:{target.account}:{absent}"))


def queue_arn(sqs, url):
    return sqs.get_queue_attributes(QueueUrl=url, AttributeNames=["QueueArn"])["Attributes"]["QueueArn"]


def test_a_trigger_whose_queue_hides_for_less_than_the_function_runs(
        client, names, cleanup, snapshot, service_role, eventually):
    """LAM-5 / SQS plan section 9. "Your function's timeout must be less than or
    equal to the queue's visibility timeout. Lambda validates this requirement
    when you create or update an event source mapping and returns an error if the
    function timeout exceeds the queue's visibility timeout." The function's
    timeout is 10 s (function() above)."""
    lam, sqs = client("lambda"), client("sqs")
    name, _ = function(lam, names, cleanup, service_role("lambda", BASIC, SQS_EXEC))

    def queue(label, visibility):
        url = sqs.create_queue(QueueName=names(label), Attributes={"VisibilityTimeout": visibility})["QueueUrl"]
        cleanup(sqs.delete_queue, QueueUrl=url)
        return queue_arn(sqs, url)

    snapshot.error("visibility-2-timeout-10", lambda: lam.create_event_source_mapping(
        FunctionName=name, EventSourceArn=queue("short", "2"), BatchSize=1))
    made = snapshot.outcome("visibility-10-timeout-10", lambda: lam.create_event_source_mapping(
        FunctionName=name, EventSourceArn=queue("equal", "10"), BatchSize=1),
        opaque=MINTED, drop=("State", "StateTransitionReason"))
    if isinstance(made, dict):
        cleanup(lam.delete_event_source_mapping, UUID=made["UUID"])

        # A mapping is changed only once it has settled: AWS refuses an update while it is still being made
        # (ResourceInUseException, recorded 2026-11-15).
        def settled():
            listed = lam.list_event_source_mappings(FunctionName=name)["EventSourceMappings"]
            assert [m["State"] for m in listed if m["UUID"] == made["UUID"]] == ["Enabled"], "the mapping is still being made"

        eventually(settled, timeout=120, every=2)
        # Raised past the queue's after the mapping was made: the next update.
        lam.update_function_configuration(FunctionName=name, Timeout=60)
        lam.get_waiter("function_updated_v2").wait(FunctionName=name, WaiterConfig=FAST)
        snapshot.outcome("update-after-the-timeout-was-raised", lambda: lam.update_event_source_mapping(
            UUID=made["UUID"], BatchSize=5), opaque=MINTED, drop=("State", "StateTransitionReason"))


def test_a_deleted_functions_mapping(client, names, cleanup, snapshot, service_role, eventually):
    """SQS plan section 9: does the mapping of a deleted function go on reading
    its queue? The model says only that "to delete Lambda event source mappings
    that invoke a function, use DeleteEventSourceMapping". Recorded: what the
    queue holds some time after a message is sent, and what the mapping says."""
    import time

    lam, sqs = client("lambda"), client("sqs")
    name, _ = function(lam, names, cleanup, service_role("lambda", BASIC, SQS_EXEC))
    url = sqs.create_queue(QueueName=names("queue"), Attributes={"VisibilityTimeout": "30"})["QueueUrl"]
    cleanup(sqs.delete_queue, QueueUrl=url)
    made = lam.create_event_source_mapping(FunctionName=name, EventSourceArn=queue_arn(sqs, url), BatchSize=1)
    cleanup(lam.delete_event_source_mapping, UUID=made["UUID"])

    def enabled():
        got = lam.get_event_source_mapping(UUID=made["UUID"])
        assert got["State"] == "Enabled", got["State"]

    eventually(enabled, timeout=120)
    lam.delete_function(FunctionName=name)
    time.sleep(10)  # a poller mid-receive when the function went
    sqs.send_message(QueueUrl=url, MessageBody="for nobody")
    time.sleep(20)

    # The counters are approximate: AWS had the message in neither of them 20 s after the send (recorded 2026-12-29).
    def counted():
        got = sqs.get_queue_attributes(QueueUrl=url, AttributeNames=[
            "ApproximateNumberOfMessages", "ApproximateNumberOfMessagesNotVisible"])["Attributes"]
        assert sum(int(n) for n in got.values()) == 1, f"{got} so far"
        return got

    snapshot.match("the-queue", eventually(counted, timeout=180, every=5))
    snapshot.outcome("the-mapping", lambda: lam.get_event_source_mapping(UUID=made["UUID"]), opaque=MINTED)


# ---- scenarios written for doze-aws's Lambda (A13): they pass their own assertions and are UNVERIFIED until recorded ----


def test_layers_tags_and_settings(client, names, cleanup, snapshot, service_role):
    """A layer is published and read back three ways; tags, reserved concurrency and the async settings round-trip."""
    lam = client("lambda")
    layer_name = names("layer")
    layer = lam.publish_layer_version(
        LayerName=layer_name, Content={"ZipFile": zip_bytes({"python/helper.py": "VALUE = 1\n"})},
        CompatibleRuntimes=["python3.12"], Description="helper")
    cleanup(lam.delete_layer_version, LayerName=layer_name, VersionNumber=layer["Version"])
    assert layer["Version"] == 1
    assert lam.get_layer_version_by_arn(Arn=layer["LayerVersionArn"])["Version"] == 1
    assert [v["Version"] for v in lam.list_layer_versions(LayerName=layer_name)["LayerVersions"]] == [1]

    name, made = function(lam, names, cleanup, service_role("lambda", BASIC), Layers=[layer["LayerVersionArn"]])
    assert [l["Arn"] for l in made["Layers"]] == [layer["LayerVersionArn"]]

    lam.tag_resource(Resource=made["FunctionArn"], Tags={"team": "a"})
    assert lam.list_tags(Resource=made["FunctionArn"])["Tags"] == {"team": "a"}
    # Reserving concurrency must leave the account its minimum unreserved. The recording account's limit is 10 (a new account's),
    # so AWS refused even 1 there (2026-11-15); doze-aws's account has AWS's usual 1000. Reserving the whole limit is refused on
    # both, and the minimum in the words is the account's own.
    limit = lam.get_account_settings()["AccountLimit"]["ConcurrentExecutions"]
    try:
        lam.put_function_concurrency(FunctionName=name, ReservedConcurrentExecutions=limit)
        refused = None
    except ClientError as e:
        refused = {"Code": e.response["Error"]["Code"],
                   "Message": re.sub(r"\[\d+\]", "[<minimum>]", e.response["Error"]["Message"]),
                   "Status": e.response["ResponseMetadata"]["HTTPStatusCode"]}
    snapshot.match("reserve-the-whole-limit", {"Error": refused})
    if limit >= 1000:
        lam.put_function_concurrency(FunctionName=name, ReservedConcurrentExecutions=1)
        assert lam.get_function_concurrency(FunctionName=name)["ReservedConcurrentExecutions"] == 1
        lam.delete_function_concurrency(FunctionName=name)
    lam.put_function_event_invoke_config(FunctionName=name, MaximumRetryAttempts=0)
    assert lam.get_function_event_invoke_config(FunctionName=name)["MaximumRetryAttempts"] == 0
    snapshot.match("account", {"count": lam.get_account_settings()["AccountUsage"]["FunctionCount"] >= 1})


def test_response_streaming(client, names, cleanup, snapshot, service_role):
    """InvokeWithResponseStream on a function that does not stream: one chunk, then the end of the stream."""
    lam = client("lambda")
    name, _ = function(lam, names, cleanup, service_role("lambda", BASIC))
    r = lam.invoke_with_response_stream(FunctionName=name, Payload=json.dumps({"n": 1}).encode())
    chunks, complete = [], None
    for event in r["EventStream"]:
        if "PayloadChunk" in event:
            chunks.append(event["PayloadChunk"]["Payload"])
        elif "InvokeComplete" in event:
            complete = event["InvokeComplete"]
    assert complete is not None and not complete.get("ErrorCode")
    assert json.loads(b"".join(chunks))["echo"] == {"n": 1}
    snapshot.match("status", {"StatusCode": r["StatusCode"], "ExecutedVersion": r["ExecutedVersion"]})


def test_function_url(client, names, cleanup, snapshot, service_role, target, eventually):
    """A function URL answers an HTTP request with what the function returned."""
    import http.client
    import urllib.parse

    lam = client("lambda")
    source = ('import json\n'
              'def handler(event, context):\n'
              '    return {"statusCode": 201, "headers": {"x-seen": event["rawPath"]},\n'
              '            "body": json.dumps({"method": event["requestContext"]["http"]["method"], "body": event.get("body"),\n'
              '                                "base64": event["isBase64Encoded"]})}\n')
    name, _ = function(lam, names, cleanup, service_role("lambda", BASIC), source)
    made = lam.create_function_url_config(FunctionName=name, AuthType="NONE")
    cleanup(lam.delete_function_url_config, FunctionName=name)
    lam.add_permission(FunctionName=name, StatementId="url", Action="lambda:InvokeFunctionUrl",
                       Principal="*", FunctionUrlAuthType="NONE")
    url = made["FunctionUrl"]
    parts = urllib.parse.urlsplit(url)

    def call(content_type="text/plain"):
        headers = {"Host": parts.netloc, **({"Content-Type": content_type} if content_type else {})}
        if target.name == "aws":
            conn = http.client.HTTPSConnection(parts.netloc, timeout=30)
        else:
            # doze serves the URL on its own address; the name only has to reach it.
            conn = http.client.HTTPConnection(urllib.parse.urlsplit(target.endpoint).netloc, timeout=30)
        conn.request("POST", "/orders/7", body=b"hello", headers=headers)
        resp = conn.getresponse()
        return resp.status, resp.getheader("x-seen"), resp.read()

    if target.name == "aws":
        # Since October 2025 lambda:InvokeFunctionUrl alone does not open a NONE URL: AWS answers 403 (in these words, seen
        # 2026-11-15) until lambda:InvokeFunction is granted too, for calls through the URL. doze-aws answers the same with
        # --iam enforce (its hint after the words); this suite runs it with --iam soft, where it logs and runs the function, so this
        # part is asserted against AWS only.
        import time
        deadline = time.time() + 20
        while time.time() < deadline:
            status, _, body = call()
            assert (status, json.loads(body)) == (403, {"Message": URL_NEEDS_BOTH}), (status, body)
            time.sleep(2)
    lam.add_permission(FunctionName=name, StatementId="url-invoke", Action="lambda:InvokeFunction",
                       Principal="*", InvokedViaFunctionUrl=True)
    policy = json.loads(lam.get_policy(FunctionName=name)["Policy"])
    snapshot.match("policy", {"Statement": policy["Statement"]})

    def answered():
        status, seen, body = call()
        assert status == 201, status
        return status, seen, json.loads(body)

    status, seen, body = eventually(answered, timeout=60)
    assert (seen, body) == ("/orders/7", {"method": "POST", "body": "hello", "base64": False})
    snapshot.match("url-config", {"AuthType": made["AuthType"], "InvokeMode": made.get("InvokeMode")})
    # Which bodies the function is given as base64: the 2026-11-15 recording found a form body (urllib's default type) encoded.
    for kind in ("application/json", "application/x-www-form-urlencoded", "application/octet-stream", "image/png",
                 "application/xml", "text/csv", None):
        status, seen, body = call(kind)
        snapshot.match(f"body-as-{kind or 'nothing'}", {"status": status, "event": json.loads(body)})


def test_function_url_with_iam_auth_refuses_a_bad_signature(client, names, cleanup, snapshot, service_role, target,
                                                            eventually):
    """A function URL with AuthType AWS_IAM answers only a request signed with SigV4 for lambda: an unsigned one and one signed with
    the wrong secret are refused with 403, one signed with the client's own credentials runs the function."""
    import http.client
    import urllib.parse

    from botocore.auth import SigV4Auth
    from botocore.awsrequest import AWSRequest
    from botocore.credentials import Credentials

    lam = client("lambda")
    source = 'def handler(event, context):\n    return {"statusCode": 200, "body": "ran"}\n'
    name, _ = function(lam, names, cleanup, service_role("lambda", BASIC), source)
    made = lam.create_function_url_config(FunctionName=name, AuthType="AWS_IAM")
    cleanup(lam.delete_function_url_config, FunctionName=name)
    parts = urllib.parse.urlsplit(made["FunctionUrl"])
    own = lam._request_signer._credentials.get_frozen_credentials()  # noqa: SLF001 - the client's own

    def call(secret=None, sign=True):
        request = AWSRequest(method="GET", url=f"{parts.scheme}://{parts.netloc}/", headers={"Host": parts.netloc})
        if sign:
            signer = Credentials(own.access_key, secret or own.secret_key, own.token)
            SigV4Auth(signer, "lambda", lam.meta.region_name).add_auth(request)
        if target.name == "aws":
            conn = http.client.HTTPSConnection(parts.netloc, timeout=30)
        else:
            # doze serves the URL on its own address; the name only has to reach it.
            conn = http.client.HTTPConnection(urllib.parse.urlsplit(target.endpoint).netloc, timeout=30)
        conn.request("GET", "/", headers=dict(request.headers.items()))
        resp = conn.getresponse()
        return {"status": resp.status, "body": resp.read().decode()}

    def ran():
        got = call()
        assert got["status"] == 200, got
        return got

    snapshot.match("signed", eventually(ran, timeout=60))
    unsigned = call(sign=False)
    assert unsigned["status"] == 403
    snapshot.match("unsigned", {"status": unsigned["status"], "body": json.loads(unsigned["body"])})
    bad = call(secret="not-the-secret-key")
    assert bad["status"] == 403, bad
    snapshot.match("bad-signature", {"status": bad["status"], "body": json.loads(bad["body"])})
