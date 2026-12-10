"""Outbound web identity federation and delegation requests, through boto3, against doze-aws only.

These are NOT compared with AWS and have no recording. Outbound federation's issuer is on doze-aws's own endpoint, which AWS cannot
reach, so the round trip (a token STS signs, verified by STS against the issuer's published keys) exists only locally; and delegation
requests need a partner onboarded with AWS. What these hold is that boto3 drives the calls and the pieces fit together: a token
doze-aws signs is accepted by its own AssumeRoleWithWebIdentity, and a delegation request's exchange token reaches the partner's SNS
topic and is traded for working credentials. Against real AWS they are skipped. They count in no fidelity score.
"""

import json
import time
import urllib.request

import pytest
from botocore.exceptions import ClientError


@pytest.fixture
def local_only(target):
    if target.name == "aws":
        pytest.skip("the issuer is on doze-aws's endpoint and delegation needs partner onboarding; doze-cloud only")


def enabled_issuer(iam):
    try:
        return iam.enable_outbound_web_identity_federation()["IssuerIdentifier"]
    except ClientError as e:
        assert e.response["Error"]["Code"] == "FeatureEnabled"
        return iam.get_outbound_web_identity_federation_info()["IssuerIdentifier"]


def test_a_token_sts_signs_is_accepted_by_its_own_assume_role_with_web_identity(client, names, cleanup, target, local_only):
    iam, sts = client("iam"), client("sts")
    issuer = enabled_issuer(iam)
    with urllib.request.urlopen(f"{issuer}/.well-known/openid-configuration") as r:
        config = json.load(r)
    assert config["issuer"] == issuer
    with urllib.request.urlopen(config["jwks_uri"]) as r:
        algs = sorted(k["alg"] for k in json.load(r)["keys"])
    assert algs == ["ES384", "RS256"]

    made = iam.create_open_id_connect_provider(Url=issuer, ClientIDList=["doze-conformance"])
    cleanup(iam.delete_open_id_connect_provider, OpenIDConnectProviderArn=made["OpenIDConnectProviderArn"])
    role = f"arn:aws:iam::{target.account}:role/{names('outbound')}"
    for alg in ("ES384", "RS256"):
        got = sts.get_web_identity_token(Audience=["doze-conformance"], SigningAlgorithm=alg, DurationSeconds=60)
        assert got["Expiration"].timestamp() - time.time() <= 61
        assumed = sts.assume_role_with_web_identity(
            RoleArn=role, RoleSessionName="outbound", WebIdentityToken=got["WebIdentityToken"])
        assert assumed["Provider"] == issuer
        assert assumed["SubjectFromWebIdentityToken"] == f"arn:aws:iam::{target.account}:root"


def test_a_delegation_request_ends_in_working_credentials_for_the_partner(client, names, cleanup, target, local_only):
    iam, sns, sqs = client("iam"), client("sns"), client("sqs")
    topic = sns.create_topic(Name=names("partner"))["TopicArn"]
    cleanup(sns.delete_topic, TopicArn=topic)
    queue = sqs.create_queue(QueueName=names("partner"))["QueueUrl"]
    cleanup(sqs.delete_queue, QueueUrl=queue)
    queue_arn = sqs.get_queue_attributes(QueueUrl=queue, AttributeNames=["QueueArn"])["Attributes"]["QueueArn"]
    sns.subscribe(TopicArn=topic, Protocol="sqs", Endpoint=queue_arn, Attributes={"RawMessageDelivery": "true"})

    made = iam.create_delegation_request(
        Description="Read the reports bucket", RequestorWorkflowId=names("workflow"), NotificationChannel=topic,
        SessionDuration=900, Permissions={"PolicyTemplateArn": "arn:aws:iam::aws:delegation-template/doze-conformance"})
    request = made["DelegationRequestId"]
    with urllib.request.urlopen(made["ConsoleDeepLink"]) as r:
        assert json.load(r)["DelegationRequest"]["State"] == "UNASSIGNED"
    iam.associate_delegation_request(DelegationRequestId=request)
    iam.accept_delegation_request(DelegationRequestId=request)
    iam.send_delegation_token(DelegationRequestId=request)
    got = iam.get_delegation_request(DelegationRequestId=request)["DelegationRequest"]
    assert got["State"] == "FINALIZED"
    summary = iam.get_human_readable_summary(
        EntityArn=f"arn:aws:iam::{target.account}:delegation-request/{request}")
    assert summary["SummaryState"] == "AVAILABLE" and "900" not in summary["SummaryContent"]

    messages = []
    for _ in range(10):
        received = sqs.receive_message(QueueUrl=queue, MaxNumberOfMessages=10, WaitTimeSeconds=1).get("Messages", [])
        messages += [json.loads(m["Body"]) for m in received]
        if any(m["Type"] == "ExchangeToken" for m in messages):
            break
    exchange = next(m for m in messages if m["Type"] == "ExchangeToken")
    assert exchange["RequestId"] == request

    creds = client("sts").get_delegated_access_token(TradeInToken=exchange["ExchangeToken"])
    assert creds["AssumedPrincipal"] == f"arn:aws:iam::{target.account}:root"
    c = creds["Credentials"]
    as_delegate = client("sts", aws_access_key_id=c["AccessKeyId"], aws_secret_access_key=c["SecretAccessKey"],
                         aws_session_token=c["SessionToken"])
    assert as_delegate.get_caller_identity()["Account"] == target.account
