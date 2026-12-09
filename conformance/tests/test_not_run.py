"""A service AWS has and doze-cloud does not run, through boto3: the SDK reports NotImplemented, not bad credentials.

A request signed for a service this build does not run used to be refused 400 UnrecognizedClientException, the code SDKs use
for a key AWS does not know, which sent people debugging their credentials. It is now 501 NotImplemented in the service's own
protocol (crates/aws-gateway/src/not_run.rs), with X-Doze-Not-Built: service, naming the service and, where the request says
it, the operation. One scenario per protocol family, each through a real boto3 client of that service.

UNRECORDABLE: real AWS runs these services, so there is nothing to compare with; it runs on the doze target only, and asserts
behaviour rather than holding labels.
"""

import pytest
from botocore.exceptions import ClientError

CASES = [
    # (service as boto3 names it, protocol family, a call, the operation the answer names or None)
    ("cognito-idp", "awsJson1_1", lambda c: c.list_user_pools(MaxResults=10), "ListUserPools"),
    ("acm-pca", "rpcv2Cbor", lambda c: c.list_certificate_authorities(), "ListCertificateAuthorities"),
    ("rds", "awsQuery", lambda c: c.describe_db_instances(), "DescribeDBInstances"),
    ("ec2", "ec2Query", lambda c: c.describe_instances(), "DescribeInstances"),
    ("opensearch", "restJson1", lambda c: c.list_domain_names(), None),
    ("route53", "restXml", lambda c: c.list_hosted_zones(), None),
]


@pytest.mark.parametrize("service,family,call,operation", CASES, ids=[c[1] for c in CASES])
def test_a_service_not_run_is_not_implemented_not_an_auth_error(target, monkeypatch, service, family, call, operation):
    if target.name == "aws":
        pytest.skip("AWS runs this service: the scenario is for doze-cloud only")
    if family == "rpcv2Cbor":
        # botocore prefers JSON where a service offers both; this makes the client speak RPC v2 CBOR, as newer SDKs choose to.
        import botocore.model

        monkeypatch.setattr(botocore.model, "PRIORITY_ORDERED_SUPPORTED_PROTOCOLS",
                            ("smithy-rpc-v2-cbor", *botocore.model.PRIORITY_ORDERED_SUPPORTED_PROTOCOLS))
    c = target.client(service)
    with pytest.raises(ClientError) as raised:
        call(c)
    err = raised.value.response
    assert err["Error"]["Code"] == "NotImplemented", (family, err)
    assert err["ResponseMetadata"]["HTTPStatusCode"] == 501, (family, err)
    assert err["ResponseMetadata"]["HTTPHeaders"].get("x-doze-not-built") == "service", (family, err)
    # One request: a 501 is not retried.
    assert err["ResponseMetadata"].get("RetryAttempts", 0) == 0, (family, err)
    message = err["Error"]["Message"]
    assert message.startswith("doze-cloud does not run "), (family, message)
    if operation:
        assert f"{operation} is not available" in message, (family, message)


def test_a_service_aws_does_not_have_keeps_its_400(target):
    if target.name == "aws":
        pytest.skip("doze-cloud only")
    # A client for SQS signed as a service no AWS model names.
    c = target.client("sqs")
    c._request_signer._signing_name = "no-such-service"  # noqa: SLF001
    with pytest.raises(ClientError) as raised:
        c.list_queues()
    err = raised.value.response
    assert err["ResponseMetadata"]["HTTPStatusCode"] == 400, err
    assert "no-such-service" in err["Error"]["Message"], err
