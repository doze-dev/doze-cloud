"""SES, both APIs (v1 `ses`, v2 `sesv2`), through boto3.

NOT YET RECORDED: no recording of real AWS exists for these, so every compared label is UNVERIFIED until someone records them
(`CONFORMANCE_TARGET=aws`; sends need a verified sender in the recorder account, named by `CONFORMANCE_SES_FROM`, and go only to
the mailbox simulator, which costs nothing and reaches no one).

Known differences, by design (docs/aws/compatibility-notes.toml): an identity is verified the moment it is made (there is no DNS
or inbox locally), so `VerifiedForSendingStatus` is true where AWS says false until DNS or a click proves it.

The sent-mail address (`/_doze/ses/...`) is doze's own and is tested against doze-aws only.
"""

import json
import os
import urllib.request

import pytest

MESSAGE_ID = ("MessageId",)
SIMULATOR = "success@simulator.amazonses.com"


@pytest.fixture
def local_only(target):
    if target.name == "aws":
        pytest.skip("doze's sent-mail address does not exist on AWS")


@pytest.fixture
def sender(client, target, names, cleanup):
    """A verified sender: the recorder's own on AWS, one made here on doze-aws (verified at once)."""
    if target.name == "aws":
        sender = os.environ.get("CONFORMANCE_SES_FROM")
        if not sender:
            pytest.skip("set CONFORMANCE_SES_FROM to a verified identity of the recorder account")
        return sender
    domain = f"{names('shop')}.example"
    ses = client("sesv2")
    ses.create_email_identity(EmailIdentity=domain)
    cleanup(ses.delete_email_identity, EmailIdentity=domain)
    return f"orders@{domain}"


def local(target, method, path, body=None):
    data = None if body is None else json.dumps(body).encode()
    req = urllib.request.Request(f"{target.endpoint}/_doze/ses/{path}", method=method, data=data,
                                 headers={"content-type": "application/json"})
    with urllib.request.urlopen(req) as r:
        return json.loads(r.read())


def test_templates_through_both_apis(client, names, cleanup, snapshot):
    v1, v2 = client("ses"), client("sesv2")
    name = names("tpl")
    snapshot.match("create-v1", v1.create_template(Template={
        "TemplateName": name, "SubjectPart": "Hi {{name}}", "TextPart": "{{#each items}}{{this}} {{/each}}",
        "HtmlPart": "<p>{{#if vip}}VIP{{else}}Hello{{/if}}</p>"}))
    cleanup(v1.delete_template, TemplateName=name)
    snapshot.match("get-v2", v2.get_email_template(TemplateName=name))
    rendered = v2.test_render_email_template(TemplateName=name, TemplateData=json.dumps({"name": "Ann", "items": ["tea"]}))
    assert "Subject: Hi Ann" in rendered["RenderedTemplate"]
    snapshot.error("render-missing-v1", lambda: v1.test_render_template(TemplateName=name, TemplateData="{}"))
    snapshot.error("create-twice-v2", lambda: v2.create_email_template(
        TemplateName=name, TemplateContent={"Subject": "x"}))
    snapshot.match("update-v2", v2.update_email_template(TemplateName=name, TemplateContent={"Subject": "Hello {{name}}"}))
    snapshot.match("get-v1", v1.get_template(TemplateName=name))
    snapshot.error("get-missing-v1", lambda: v1.get_template(TemplateName=names("none")))
    snapshot.error("get-missing-v2", lambda: v2.get_email_template(TemplateName=names("none")))


def test_a_configuration_set_and_its_destination(client, names, cleanup, snapshot):
    v1, v2 = client("ses"), client("sesv2")
    name = names("set")
    snapshot.match("create-v2", v2.create_configuration_set(
        ConfigurationSetName=name, SendingOptions={"SendingEnabled": True},
        SuppressionOptions={"SuppressedReasons": ["BOUNCE"]}))
    cleanup(v2.delete_configuration_set, ConfigurationSetName=name)
    snapshot.match("destination-v1", v1.create_configuration_set_event_destination(
        ConfigurationSetName=name, EventDestination={
            "Name": "metrics", "Enabled": True, "MatchingEventTypes": ["send", "bounce"],
            "CloudWatchDestination": {"DimensionConfigurations": [{
                "DimensionName": "campaign", "DimensionValueSource": "messageTag", "DefaultDimensionValue": "none"}]}}))
    snapshot.match("destinations-v2", v2.get_configuration_set_event_destinations(ConfigurationSetName=name))
    snapshot.match("get-v2", v2.get_configuration_set(ConfigurationSetName=name))
    snapshot.match("describe-v1", v1.describe_configuration_set(
        ConfigurationSetName=name, ConfigurationSetAttributeNames=["eventDestinations", "reputationOptions"]))
    snapshot.error("create-twice-v1", lambda: v1.create_configuration_set(ConfigurationSet={"Name": name}))
    snapshot.error("missing-destination-v2", lambda: v2.delete_configuration_set_event_destination(
        ConfigurationSetName=name, EventDestinationName="none"))


def test_sends_to_the_mailbox_simulator(client, sender, snapshot):
    v1, v2 = client("ses"), client("sesv2")
    snapshot.match("send-v2", v2.send_email(
        FromEmailAddress=sender, Destination={"ToAddresses": [SIMULATOR]},
        Content={"Simple": {"Subject": {"Data": "Hello"}, "Body": {"Text": {"Data": "Hi"}}}}), opaque=MESSAGE_ID)
    snapshot.match("send-v1", v1.send_email(
        Source=sender, Destination={"ToAddresses": [SIMULATOR]},
        Message={"Subject": {"Data": "Hello"}, "Body": {"Text": {"Data": "Hi"}}}), opaque=MESSAGE_ID)
    raw = f"From: {sender}\r\nTo: {SIMULATOR}\r\nSubject: Raw\r\n\r\nBody\r\n".encode()
    snapshot.match("send-raw-v1", v1.send_raw_email(RawMessage={"Data": raw}), opaque=MESSAGE_ID)
    snapshot.error("unverified-sender", lambda: v2.send_email(
        FromEmailAddress="nobody@unverified.doze-rec.example", Destination={"ToAddresses": [SIMULATOR]},
        Content={"Simple": {"Subject": {"Data": "x"}, "Body": {"Text": {"Data": "x"}}}}))


def test_sent_mail_reads_back_and_a_bounce_joins_the_list(client, sender, target, local_only):
    v2 = client("sesv2")
    to = "ann@example.com"
    sent = v2.send_email(FromEmailAddress=sender, Destination={"ToAddresses": [to]}, Content={"Simple": {
        "Subject": {"Data": "Verify your address"},
        "Body": {"Text": {"Data": "Open https://app.example/verify?t=abc to verify."}}}})
    found = local(target, "GET", f"messages?to={to}&subject=verify")["messages"]
    assert [m["id"] for m in found][:1] == [sent["MessageId"]]
    one = local(target, "GET", f"messages/{sent['MessageId']}")
    assert "https://app.example/verify?t=abc" in one["message"]["text"]
    bounced = local(target, "POST", f"messages/{sent['MessageId']}/bounce", {"recipient": to})
    assert bounced["events"][-1]["type"] == "Bounce"
    listed = v2.get_suppressed_destination(EmailAddress=to)["SuppressedDestination"]
    assert listed["Reason"] == "BOUNCE"
    v2.delete_suppressed_destination(EmailAddress=to)
    assert local(target, "DELETE", f"messages?to={to}")["deleted"] >= 1
