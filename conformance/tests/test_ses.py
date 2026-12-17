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
        TemplateName=name, TemplateContent={"Subject": "x", "Text": "x"}))
    snapshot.match("update-v2", v2.update_email_template(TemplateName=name, TemplateContent={"Subject": "Hello {{name}}", "Text": "x"}))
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
    # The recorder may not make a destination through v1: AWS authorizes that call on "*", not on the set (the policy names sets).
    snapshot.match("destination-v2", v2.create_configuration_set_event_destination(
        ConfigurationSetName=name, EventDestinationName="metrics", EventDestination={
            "Enabled": True, "MatchingEventTypes": ["SEND", "BOUNCE"],
            "CloudWatchDestination": {"DimensionConfigurations": [{
                "DimensionName": "campaign", "DimensionValueSource": "MESSAGE_TAG", "DefaultDimensionValue": "none"}]}}))
    snapshot.match("destinations-v2", v2.get_configuration_set_event_destinations(ConfigurationSetName=name))
    snapshot.match("get-v2", v2.get_configuration_set(ConfigurationSetName=name))
    snapshot.match("describe-v1", v1.describe_configuration_set(
        ConfigurationSetName=name, ConfigurationSetAttributeNames=["eventDestinations", "reputationOptions"]))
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


def test_a_domain_identity_through_v1(client, names, cleanup, snapshot):
    v1 = client("ses")
    domain = f"{names('dom')}.example.com"
    made = snapshot.match("verify", v1.verify_domain_identity(Domain=domain), opaque=("VerificationToken",))
    cleanup(v1.delete_identity, Identity=domain)
    assert made["VerificationToken"]
    snapshot.match("verify-again", v1.verify_domain_identity(Domain=domain), opaque=("VerificationToken",))
    snapshot.match("verification", v1.get_identity_verification_attributes(Identities=[domain]), opaque=("VerificationToken",))
    snapshot.match("dkim", v1.verify_domain_dkim(Domain=domain), opaque=("DkimTokens",))
    snapshot.match("dkim-attributes", v1.get_identity_dkim_attributes(Identities=[domain]), opaque=("DkimTokens",))
    snapshot.match("listed", {"Identities": [i for i in v1.list_identities(IdentityType="Domain")["Identities"] if domain in i]})
    snapshot.match("listed-as-addresses", {"Identities": [i for i in v1.list_identities(IdentityType="EmailAddress")["Identities"]
                                                           if domain in i]})
    snapshot.match("mail-from-before", v1.get_identity_mail_from_domain_attributes(Identities=[domain]))
    snapshot.match("set-mail-from", v1.set_identity_mail_from_domain(
        Identity=domain, MailFromDomain=f"mail.{domain}", BehaviorOnMXFailure="RejectMessage"))
    snapshot.match("mail-from-after", v1.get_identity_mail_from_domain_attributes(Identities=[domain]))
    snapshot.match("clear-mail-from", v1.set_identity_mail_from_domain(Identity=domain))
    snapshot.match("notifications-before", v1.get_identity_notification_attributes(Identities=[domain]))
    snapshot.match("headers-in-notifications", v1.set_identity_headers_in_notifications_enabled(
        Identity=domain, NotificationType="Bounce", Enabled=True))
    snapshot.match("notifications-after", v1.get_identity_notification_attributes(Identities=[domain]))
    snapshot.match("dkim-off", v1.set_identity_dkim_enabled(Identity=domain, DkimEnabled=False))
    snapshot.match("policies", v1.get_identity_policies(Identity=domain, PolicyNames=["none"]))
    snapshot.match("policy-names", v1.list_identity_policies(Identity=domain))
    snapshot.match("delete", v1.delete_identity(Identity=domain))
    snapshot.match("delete-again", v1.delete_identity(Identity=domain))
    snapshot.match("gone", v1.get_identity_verification_attributes(Identities=[domain]))


def test_v1_identities_that_are_refused(client, names, cleanup, snapshot):
    v1 = client("ses")
    domain = f"{names('dom')}.example.com"
    v1.verify_domain_identity(Domain=domain)
    cleanup(v1.delete_identity, Identity=domain)
    absent = f"{names('none')}.example.com"
    # AWS 2026-12-17 takes these without an identity to act on and may make one: it is deleted at the end either way.
    cleanup(v1.delete_identity, Identity=absent)
    nodot = "doze-rec-nodot"
    cleanup(v1.delete_identity, Identity=nodot)
    snapshot.error("domain-with-a-space", lambda: v1.verify_domain_identity(Domain="doze-rec-with space.example.com"))
    snapshot.outcome("domain-that-is-not-one", lambda: v1.verify_domain_identity(Domain=nodot), opaque=("VerificationToken",))
    snapshot.outcome("dkim-of-a-domain-that-was-not-verified", lambda: v1.verify_domain_dkim(Domain=absent), opaque=("DkimTokens",))
    snapshot.error("mail-from-outside-the-domain", lambda: v1.set_identity_mail_from_domain(
        Identity=domain, MailFromDomain="elsewhere.example.org"))
    snapshot.outcome("mail-from-of-a-missing-identity", lambda: v1.set_identity_mail_from_domain(
        Identity=absent, MailFromDomain=f"mail.{absent}"))
    snapshot.outcome("dkim-of-a-missing-identity", lambda: v1.set_identity_dkim_enabled(Identity=absent, DkimEnabled=True))
    snapshot.outcome("notifications-of-a-missing-identity", lambda: v1.set_identity_headers_in_notifications_enabled(
        Identity=absent, NotificationType="Bounce", Enabled=True))
    snapshot.error("topic-that-is-not-an-arn", lambda: v1.set_identity_notification_topic(
        Identity=domain, NotificationType="Bounce", SnsTopic="not-an-arn"))
    snapshot.error("too-many-identities-in-a-lookup", lambda: v1.get_identity_dkim_attributes(Identities=[f"a{i}.example.com" for i in range(101)]))
    snapshot.error("list-with-a-bad-type", lambda: v1.list_identities(IdentityType="Carrier"))
    snapshot.error("list-with-a-bad-page-size", lambda: v1.list_identities(MaxItems=1001))


def test_v1_templates_that_are_refused(client, names, cleanup, snapshot):
    v1 = client("ses")
    name = names("tpl")
    v1.create_template(Template={"TemplateName": name, "SubjectPart": "Hi", "TextPart": "x"})
    cleanup(v1.delete_template, TemplateName=name)
    snapshot.error("create-twice", lambda: v1.create_template(Template={"TemplateName": name, "SubjectPart": "Hi", "TextPart": "x"}))
    snapshot.error("no-subject", lambda: v1.create_template(Template={"TemplateName": names("tpl2"), "TextPart": "x"}))
    snapshot.error("no-body", lambda: v1.create_template(Template={"TemplateName": names("tpl3"), "SubjectPart": "Hi"}))
    snapshot.error("name-with-a-space", lambda: v1.create_template(Template={"TemplateName": "doze-rec-with space", "SubjectPart": "Hi", "TextPart": "x"}))
    snapshot.error("name-too-long", lambda: v1.create_template(Template={"TemplateName": "doze-rec-" + "x" * 60, "SubjectPart": "Hi", "TextPart": "x"}))
    snapshot.error("unclosed-tag", lambda: v1.create_template(Template={"TemplateName": names("tpl4"), "SubjectPart": "Hi {{name", "TextPart": "x"}))
    snapshot.error("update-missing", lambda: v1.update_template(Template={"TemplateName": names("none"), "SubjectPart": "Hi", "TextPart": "x"}))
    snapshot.outcome("delete-missing", lambda: v1.delete_template(TemplateName=names("none")))
    snapshot.error("render-with-data-that-is-not-json", lambda: v1.test_render_template(TemplateName=name, TemplateData="not json"))
    snapshot.match("render", v1.test_render_template(TemplateName=name, TemplateData="{}"))
    snapshot.match("listed", {"TemplatesMetadata": [t["Name"] for t in v1.list_templates()["TemplatesMetadata"] if name in t["Name"]]})
    snapshot.outcome("list-with-a-bad-page-size", lambda: v1.list_templates(MaxItems=0))


def test_what_v1_says_about_the_account(client, snapshot):
    """Reads. The numbers are the account's own (a new account starts in the sandbox: 200 a day, one a second)."""
    v1 = client("ses")
    snapshot.outcome("quota", lambda: v1.get_send_quota())
    snapshot.outcome("statistics", lambda: v1.get_send_statistics(), drop=("SendDataPoints",))
    snapshot.outcome("sending-enabled", lambda: v1.get_account_sending_enabled())
    snapshot.outcome("receipt-rule-sets", lambda: v1.list_receipt_rule_sets())
    snapshot.outcome("active-rule-set", lambda: v1.describe_active_receipt_rule_set())
    snapshot.outcome("receipt-filters", lambda: v1.list_receipt_filters())
