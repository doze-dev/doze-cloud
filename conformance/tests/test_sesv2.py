"""SES v2 (`sesv2`) through boto3: identities, configuration sets, contact lists, templates and tags. test_ses.py has the scenarios
that go through both APIs (the store is shared) and the v1-only ones.

COSTS NOTHING AND SENDS NOTHING: no message is sent (the recorder may not), and no identity is an address (SES mails a verification
message to an address identity). Identities are domains under example.com, which stay pending until someone proves them with DNS.

NOT YET RECORDED: until someone records them (`bun tools/aws-rec/record.ts sesv2`), every compared label is UNVERIFIED.
doze-cloud verifies a domain the moment it is made (docs/aws/COMPATIBILITY.md); AWS answers PENDING.

A new AWS account may have one contact list; the contact-list scenarios need the account to have none.
"""

import json

import pytest

# The keys of an identity's DKIM and verification that SES makes up.
TOKENS = ("Tokens",)


@pytest.fixture
def domain(client, names, cleanup):
    """A domain identity, deleted when the test ends. Returns (name, create response)."""
    ses = client("sesv2")

    def make(label="dom", **kw):
        name = f"{names(label)}.example.com"
        made = ses.create_email_identity(EmailIdentity=name, **kw)
        cleanup(ses.delete_email_identity, EmailIdentity=name)
        return name, made

    return make


def test_a_domain_identity(client, names, cleanup, snapshot):
    ses = client("sesv2")
    name = f"{names('dom')}.example.com"
    snapshot.match("create", ses.create_email_identity(EmailIdentity=name), opaque=TOKENS)
    cleanup(ses.delete_email_identity, EmailIdentity=name)
    snapshot.match("get", ses.get_email_identity(EmailIdentity=name), opaque=TOKENS)
    snapshot.match("listed", {"EmailIdentities": [i for i in ses.list_email_identities()["EmailIdentities"] if name in i["IdentityName"]]})
    snapshot.error("create-again", lambda: ses.create_email_identity(EmailIdentity=name))
    snapshot.match("dkim-off", ses.put_email_identity_dkim_attributes(EmailIdentity=name, SigningEnabled=False))
    snapshot.match("feedback-off", ses.put_email_identity_feedback_attributes(EmailIdentity=name, EmailForwardingEnabled=False))
    snapshot.match("mail-from", ses.put_email_identity_mail_from_attributes(
        EmailIdentity=name, MailFromDomain=f"mail.{name}", BehaviorOnMxFailure="REJECT_MESSAGE"))
    snapshot.match("dkim-key-length", ses.put_email_identity_dkim_signing_attributes(
        EmailIdentity=name, SigningAttributesOrigin="AWS_SES", SigningAttributes={"NextSigningKeyLength": "RSA_1024_BIT"}),
        opaque=TOKENS)
    snapshot.match("after-the-changes", ses.get_email_identity(EmailIdentity=name), opaque=TOKENS)
    snapshot.match("delete", ses.delete_email_identity(EmailIdentity=name))
    snapshot.error("get-deleted", lambda: ses.get_email_identity(EmailIdentity=name))
    snapshot.error("delete-again", lambda: ses.delete_email_identity(EmailIdentity=name))


def test_a_domain_made_with_options(client, names, cleanup, snapshot):
    ses = client("sesv2")
    setname = names("set")
    ses.create_configuration_set(ConfigurationSetName=setname)
    cleanup(ses.delete_configuration_set, ConfigurationSetName=setname)
    name = f"{names('dom')}.example.com"
    snapshot.match("create", ses.create_email_identity(
        EmailIdentity=name, ConfigurationSetName=setname,
        DkimSigningAttributes={"NextSigningKeyLength": "RSA_1024_BIT"}, Tags=[{"Key": "team", "Value": "red"}]), opaque=TOKENS)
    cleanup(ses.delete_email_identity, EmailIdentity=name)
    snapshot.match("get", ses.get_email_identity(EmailIdentity=name), opaque=TOKENS, unordered=("Tags",))
    snapshot.match("detach-the-set", ses.put_email_identity_configuration_set_attributes(EmailIdentity=name))
    snapshot.match("attach-it-again", ses.put_email_identity_configuration_set_attributes(
        EmailIdentity=name, ConfigurationSetName=setname))
    snapshot.error("attach-a-missing-set", lambda: ses.put_email_identity_configuration_set_attributes(
        EmailIdentity=name, ConfigurationSetName=names("none")))
    snapshot.error("create-with-a-missing-set", lambda: ses.create_email_identity(
        EmailIdentity=f"{names('dom2')}.example.com", ConfigurationSetName=names("none")))


def test_identities_that_are_refused(client, names, snapshot, domain):
    ses = client("sesv2")
    name, _ = domain()
    absent = f"{names('none')}.example.com"
    snapshot.error("a-space", lambda: ses.create_email_identity(EmailIdentity="doze-rec-with space.example.com"))
    snapshot.error("a-label-that-is-too-long", lambda: ses.create_email_identity(EmailIdentity=f"doze-rec-{'x' * 70}.example.com"))
    snapshot.error("bad-key-length", lambda: ses.create_email_identity(
        EmailIdentity=f"{names('dom')}.example.com", DkimSigningAttributes={"NextSigningKeyLength": "RSA_512_BIT"}))
    snapshot.error("get-missing", lambda: ses.get_email_identity(EmailIdentity=absent))
    snapshot.error("delete-missing", lambda: ses.delete_email_identity(EmailIdentity=absent))
    snapshot.error("dkim-of-a-missing-identity", lambda: ses.put_email_identity_dkim_attributes(EmailIdentity=absent, SigningEnabled=True))
    snapshot.error("mail-from-outside-the-domain", lambda: ses.put_email_identity_mail_from_attributes(
        EmailIdentity=name, MailFromDomain="elsewhere.example.org"))
    snapshot.error("bad-mx-behaviour", lambda: ses.put_email_identity_mail_from_attributes(
        EmailIdentity=name, MailFromDomain=f"mail.{name}", BehaviorOnMxFailure="SHRUG"))
    snapshot.error("bad-page-size", lambda: ses.list_email_identities(PageSize=1001))
    snapshot.error("bad-token", lambda: ses.list_email_identities(NextToken="not-a-token"))


def test_identity_policies(client, names, snapshot, domain, target):
    ses = client("sesv2")
    name, _ = domain()
    doc = json.dumps({"Version": "2012-10-17", "Statement": [{
        "Sid": "send", "Effect": "Allow", "Principal": {"AWS": f"arn:aws:iam::{target.account}:root"},
        "Action": "ses:SendEmail", "Resource": f"arn:aws:ses:{target.region}:{target.account}:identity/{name}"}]})
    snapshot.match("none-yet", ses.get_email_identity_policies(EmailIdentity=name))
    snapshot.match("create", ses.create_email_identity_policy(EmailIdentity=name, PolicyName="send", Policy=doc))
    snapshot.error("create-again", lambda: ses.create_email_identity_policy(EmailIdentity=name, PolicyName="send", Policy=doc))
    snapshot.match("get", ses.get_email_identity_policies(EmailIdentity=name))
    snapshot.match("update", ses.update_email_identity_policy(EmailIdentity=name, PolicyName="send", Policy=doc.replace("send", "send2")))
    snapshot.error("update-missing", lambda: ses.update_email_identity_policy(EmailIdentity=name, PolicyName="none", Policy=doc))
    snapshot.error("not-json", lambda: ses.create_email_identity_policy(EmailIdentity=name, PolicyName="bad", Policy="not json"))
    snapshot.error("on-a-missing-identity", lambda: ses.create_email_identity_policy(
        EmailIdentity=f"{names('none')}.example.com", PolicyName="send", Policy=doc))
    snapshot.match("delete", ses.delete_email_identity_policy(EmailIdentity=name, PolicyName="send"))
    snapshot.error("delete-missing", lambda: ses.delete_email_identity_policy(EmailIdentity=name, PolicyName="send"))


def test_tags(client, names, cleanup, snapshot, domain, target):
    ses = client("sesv2")
    name, _ = domain(Tags=[{"Key": "team", "Value": "red"}])
    arn = f"arn:aws:ses:{target.region}:{target.account}:identity/{name}"
    snapshot.match("list", ses.list_tags_for_resource(ResourceArn=arn), unordered=("Tags",))
    snapshot.match("tag", ses.tag_resource(ResourceArn=arn, Tags=[{"Key": "team", "Value": "blue"}, {"Key": "env", "Value": "dev"}]))
    snapshot.match("list-after-tag", ses.list_tags_for_resource(ResourceArn=arn), unordered=("Tags",))
    snapshot.match("untag", ses.untag_resource(ResourceArn=arn, TagKeys=["env", "never-there"]))
    snapshot.match("list-after-untag", ses.list_tags_for_resource(ResourceArn=arn), unordered=("Tags",))
    missing = f"arn:aws:ses:{target.region}:{target.account}:identity/{names('none')}.example.com"
    snapshot.error("tag-missing", lambda: ses.tag_resource(ResourceArn=missing, Tags=[{"Key": "a", "Value": "b"}]))
    snapshot.error("list-missing", lambda: ses.list_tags_for_resource(ResourceArn=missing))
    snapshot.error("not-an-arn", lambda: ses.list_tags_for_resource(ResourceArn="not-an-arn"))
    snapshot.error("key-with-aws-prefix", lambda: ses.tag_resource(ResourceArn=arn, Tags=[{"Key": "aws:mine", "Value": "x"}]))
    snapshot.error("duplicate-keys", lambda: ses.tag_resource(ResourceArn=arn, Tags=[{"Key": "k", "Value": "1"}, {"Key": "k", "Value": "2"}]))
    snapshot.error("untag-nothing", lambda: ses.untag_resource(ResourceArn=arn, TagKeys=[]))


def test_configuration_set_options(client, names, cleanup, snapshot):
    ses = client("sesv2")
    name = names("set")
    snapshot.match("create", ses.create_configuration_set(
        ConfigurationSetName=name, DeliveryOptions={"TlsPolicy": "REQUIRE"},
        ReputationOptions={"ReputationMetricsEnabled": True}, SendingOptions={"SendingEnabled": False},
        SuppressionOptions={"SuppressedReasons": ["BOUNCE", "COMPLAINT"]}, Tags=[{"Key": "team", "Value": "red"}]))
    cleanup(ses.delete_configuration_set, ConfigurationSetName=name)
    snapshot.match("get", ses.get_configuration_set(ConfigurationSetName=name), unordered=("Tags",))
    snapshot.match("listed", {"ConfigurationSets": [c for c in ses.list_configuration_sets()["ConfigurationSets"] if name in c]})
    snapshot.match("sending-on", ses.put_configuration_set_sending_options(ConfigurationSetName=name, SendingEnabled=True))
    snapshot.match("reputation-off", ses.put_configuration_set_reputation_options(ConfigurationSetName=name, ReputationMetricsEnabled=False))
    snapshot.match("tls-optional", ses.put_configuration_set_delivery_options(ConfigurationSetName=name, TlsPolicy="OPTIONAL"))
    snapshot.match("suppression", ses.put_configuration_set_suppression_options(
        ConfigurationSetName=name, SuppressedReasons=["COMPLAINT"]))
    snapshot.match("after", ses.get_configuration_set(ConfigurationSetName=name), unordered=("Tags",))
    snapshot.match("delete", ses.delete_configuration_set(ConfigurationSetName=name))
    snapshot.error("get-deleted", lambda: ses.get_configuration_set(ConfigurationSetName=name))


def test_configuration_sets_that_are_refused(client, names, cleanup, snapshot):
    ses = client("sesv2")
    name = names("set")
    ses.create_configuration_set(ConfigurationSetName=name)
    cleanup(ses.delete_configuration_set, ConfigurationSetName=name)
    # One name per refusal: names("set") answers the same name every time it is asked in a test.
    snapshot.error("create-twice", lambda: ses.create_configuration_set(ConfigurationSetName=name))
    snapshot.error("a-space", lambda: ses.create_configuration_set(ConfigurationSetName="doze-rec-set name"))
    snapshot.error("too-long", lambda: ses.create_configuration_set(ConfigurationSetName="doze-rec-" + "x" * 70))
    snapshot.error("bad-tls-policy", lambda: ses.create_configuration_set(ConfigurationSetName=names("set2"), DeliveryOptions={"TlsPolicy": "SOMETIMES"}))
    snapshot.error("a-pool-that-is-not-there", lambda: ses.create_configuration_set(
        ConfigurationSetName=names("set3"), DeliveryOptions={"SendingPoolName": names("none")}))
    snapshot.error("bad-suppression-reason", lambda: ses.put_configuration_set_suppression_options(
        ConfigurationSetName=name, SuppressedReasons=["BOREDOM"]))
    snapshot.error("get-missing", lambda: ses.get_configuration_set(ConfigurationSetName=names("none")))
    snapshot.error("delete-missing", lambda: ses.delete_configuration_set(ConfigurationSetName=names("none")))
    snapshot.error("sending-of-a-missing-set", lambda: ses.put_configuration_set_sending_options(
        ConfigurationSetName=names("none"), SendingEnabled=True))
    snapshot.error("bad-page-size", lambda: ses.list_configuration_sets(PageSize=1001))
    snapshot.error("bad-token", lambda: ses.list_configuration_sets(NextToken="not-a-token"))


CLOUDWATCH = {"DimensionConfigurations": [{
    "DimensionName": "campaign", "DimensionValueSource": "MESSAGE_TAG", "DefaultDimensionValue": "none"}]}


def test_event_destinations(client, names, cleanup, snapshot):
    ses = client("sesv2")
    name = names("set")
    ses.create_configuration_set(ConfigurationSetName=name)
    cleanup(ses.delete_configuration_set, ConfigurationSetName=name)
    snapshot.match("none-yet", ses.get_configuration_set_event_destinations(ConfigurationSetName=name))
    snapshot.match("create", ses.create_configuration_set_event_destination(
        ConfigurationSetName=name, EventDestinationName="metrics", EventDestination={
            "Enabled": True, "MatchingEventTypes": ["SEND", "BOUNCE"], "CloudWatchDestination": CLOUDWATCH}))
    snapshot.match("list", ses.get_configuration_set_event_destinations(ConfigurationSetName=name))
    snapshot.match("update", ses.update_configuration_set_event_destination(
        ConfigurationSetName=name, EventDestinationName="metrics", EventDestination={
            "Enabled": False, "MatchingEventTypes": ["COMPLAINT"], "CloudWatchDestination": CLOUDWATCH}))
    snapshot.match("list-after", ses.get_configuration_set_event_destinations(ConfigurationSetName=name))
    snapshot.error("create-twice", lambda: ses.create_configuration_set_event_destination(
        ConfigurationSetName=name, EventDestinationName="metrics", EventDestination={
            "Enabled": True, "MatchingEventTypes": ["SEND"], "CloudWatchDestination": CLOUDWATCH}))
    snapshot.error("no-destination-given", lambda: ses.create_configuration_set_event_destination(
        ConfigurationSetName=name, EventDestinationName="empty", EventDestination={"Enabled": True, "MatchingEventTypes": ["SEND"]}))
    snapshot.error("no-event-types", lambda: ses.create_configuration_set_event_destination(
        ConfigurationSetName=name, EventDestinationName="none", EventDestination={
            "Enabled": True, "MatchingEventTypes": [], "CloudWatchDestination": CLOUDWATCH}))
    snapshot.error("unknown-event-type", lambda: ses.create_configuration_set_event_destination(
        ConfigurationSetName=name, EventDestinationName="odd", EventDestination={
            "Enabled": True, "MatchingEventTypes": ["TELEPATHY"], "CloudWatchDestination": CLOUDWATCH}))
    snapshot.error("bad-dimension-source", lambda: ses.create_configuration_set_event_destination(
        ConfigurationSetName=name, EventDestinationName="odd", EventDestination={
            "Enabled": True, "MatchingEventTypes": ["SEND"], "CloudWatchDestination": {"DimensionConfigurations": [{
                "DimensionName": "x", "DimensionValueSource": "GUESS", "DefaultDimensionValue": "none"}]}}))
    snapshot.error("a-topic-that-is-not-there", lambda: ses.create_configuration_set_event_destination(
        ConfigurationSetName=name, EventDestinationName="sns", EventDestination={
            "Enabled": True, "MatchingEventTypes": ["SEND"],
            "SnsDestination": {"TopicArn": f"arn:aws:sns:us-east-1:000000000000:{names('none')}"}}))
    snapshot.error("update-missing", lambda: ses.update_configuration_set_event_destination(
        ConfigurationSetName=name, EventDestinationName="none", EventDestination={
            "Enabled": True, "MatchingEventTypes": ["SEND"], "CloudWatchDestination": CLOUDWATCH}))
    snapshot.error("create-on-a-missing-set", lambda: ses.create_configuration_set_event_destination(
        ConfigurationSetName=names("none"), EventDestinationName="metrics", EventDestination={
            "Enabled": True, "MatchingEventTypes": ["SEND"], "CloudWatchDestination": CLOUDWATCH}))
    snapshot.match("delete", ses.delete_configuration_set_event_destination(ConfigurationSetName=name, EventDestinationName="metrics"))
    snapshot.error("delete-again", lambda: ses.delete_configuration_set_event_destination(
        ConfigurationSetName=name, EventDestinationName="metrics"))


def test_email_templates(client, names, cleanup, snapshot):
    ses = client("sesv2")
    name = names("tpl")
    body = {"Subject": "Hi {{name}}", "Text": "Dear {{name}}, {{#if vip}}welcome back{{else}}welcome{{/if}}.",
            "Html": "<p>{{#each items}}<b>{{this}}</b>{{/each}}</p>"}
    snapshot.match("create", ses.create_email_template(TemplateName=name, TemplateContent=body))
    cleanup(ses.delete_email_template, TemplateName=name)
    snapshot.match("get", ses.get_email_template(TemplateName=name))
    snapshot.match("listed", {"TemplatesMetadata": [t["TemplateName"] for t in ses.list_email_templates()["TemplatesMetadata"] if name in t["TemplateName"]]})
    snapshot.match("render", ses.test_render_email_template(
        TemplateName=name, TemplateData=json.dumps({"name": "Ann", "vip": True, "items": ["a", "b"]})))
    snapshot.outcome("render-without-the-data", lambda: ses.test_render_email_template(TemplateName=name, TemplateData="{}"))
    snapshot.error("render-with-data-that-is-not-json", lambda: ses.test_render_email_template(TemplateName=name, TemplateData="not json"))
    snapshot.error("render-missing", lambda: ses.test_render_email_template(TemplateName=names("none"), TemplateData="{}"))
    snapshot.match("update", ses.update_email_template(TemplateName=name, TemplateContent={"Subject": "Hello", "Text": "x"}))
    snapshot.match("get-after", ses.get_email_template(TemplateName=name))
    snapshot.error("create-twice", lambda: ses.create_email_template(TemplateName=name, TemplateContent=body))
    snapshot.error("no-subject", lambda: ses.create_email_template(TemplateName=names("tpl2"), TemplateContent={"Text": "x"}))
    snapshot.error("no-body", lambda: ses.create_email_template(TemplateName=names("tpl3"), TemplateContent={"Subject": "x"}))
    snapshot.error("name-with-a-space", lambda: ses.create_email_template(TemplateName="doze-rec-with space", TemplateContent=body))
    snapshot.error("name-too-long", lambda: ses.create_email_template(TemplateName="doze-rec-" + "x" * 60, TemplateContent=body))
    snapshot.error("unclosed-tag", lambda: ses.create_email_template(
        TemplateName=names("tpl4"), TemplateContent={"Subject": "{{name", "Text": "x"}))
    snapshot.error("update-missing", lambda: ses.update_email_template(TemplateName=names("none"), TemplateContent=body))
    snapshot.error("get-missing", lambda: ses.get_email_template(TemplateName=names("none")))
    snapshot.match("delete", ses.delete_email_template(TemplateName=name))
    snapshot.error("delete-again", lambda: ses.delete_email_template(TemplateName=name))
    snapshot.error("bad-page-size", lambda: ses.list_email_templates(PageSize=1001))


def test_a_contact_list(client, names, cleanup, snapshot):
    ses = client("sesv2")
    name = names("list")
    snapshot.match("create", ses.create_contact_list(
        ContactListName=name, Description="the recorder's", Topics=[
            {"TopicName": "news", "DisplayName": "News", "Description": "monthly", "DefaultSubscriptionStatus": "OPT_OUT"},
            {"TopicName": "offers", "DisplayName": "Offers", "DefaultSubscriptionStatus": "OPT_IN"}],
        Tags=[{"Key": "team", "Value": "red"}]))
    cleanup(ses.delete_contact_list, ContactListName=name)
    snapshot.match("get", ses.get_contact_list(ContactListName=name), unordered=("Topics",))
    snapshot.match("listed", {"ContactLists": [c for c in ses.list_contact_lists()["ContactLists"] if name in c["ContactListName"]]})
    snapshot.match("update", ses.update_contact_list(ContactListName=name, Description="changed", Topics=[
        {"TopicName": "news", "DisplayName": "News!", "Description": "weekly", "DefaultSubscriptionStatus": "OPT_IN"}]))
    snapshot.match("get-after", ses.get_contact_list(ContactListName=name))
    snapshot.error("create-again", lambda: ses.create_contact_list(ContactListName=name))
    snapshot.error("get-missing", lambda: ses.get_contact_list(ContactListName=names("none")))
    snapshot.error("name-with-a-space", lambda: ses.create_contact_list(ContactListName="doze-rec-list name"))
    snapshot.error("bad-subscription-status", lambda: ses.update_contact_list(ContactListName=name, Topics=[
        {"TopicName": "t", "DisplayName": "T", "DefaultSubscriptionStatus": "MAYBE"}]))
    snapshot.error("duplicate-topic-names", lambda: ses.update_contact_list(ContactListName=name, Topics=[
        {"TopicName": "t", "DisplayName": "T", "DefaultSubscriptionStatus": "OPT_IN"},
        {"TopicName": "t", "DisplayName": "U", "DefaultSubscriptionStatus": "OPT_IN"}]))
    snapshot.match("delete", ses.delete_contact_list(ContactListName=name))
    snapshot.error("delete-again", lambda: ses.delete_contact_list(ContactListName=name))


def test_contacts(client, names, cleanup, snapshot):
    """Contacts are stored, never mailed: an address here is only a key."""
    ses = client("sesv2")
    name = names("list")
    ses.create_contact_list(ContactListName=name, Topics=[
        {"TopicName": "news", "DisplayName": "News", "DefaultSubscriptionStatus": "OPT_OUT"}])
    cleanup(ses.delete_contact_list, ContactListName=name)
    ann = "ann@example.com"
    snapshot.match("create", ses.create_contact(
        ContactListName=name, EmailAddress=ann, TopicPreferences=[{"TopicName": "news", "SubscriptionStatus": "OPT_IN"}],
        AttributesData=json.dumps({"plan": "free"})))
    snapshot.match("get", ses.get_contact(ContactListName=name, EmailAddress=ann))
    snapshot.match("update", ses.update_contact(ContactListName=name, EmailAddress=ann, UnsubscribeAll=True))
    snapshot.match("get-after", ses.get_contact(ContactListName=name, EmailAddress=ann))
    ses.create_contact(ContactListName=name, EmailAddress="bob@example.com")
    snapshot.match("list", ses.list_contacts(ContactListName=name), unordered=("Contacts",))
    snapshot.match("list-filtered", ses.list_contacts(
        ContactListName=name, Filter={"FilteredStatus": "OPT_IN", "TopicFilter": {"TopicName": "news"}}))
    page = snapshot.match("first-page", ses.list_contacts(ContactListName=name, PageSize=1))
    if "NextToken" in page:
        snapshot.match("second-page", ses.list_contacts(ContactListName=name, PageSize=1, NextToken=page["NextToken"]))
    snapshot.error("create-again", lambda: ses.create_contact(ContactListName=name, EmailAddress=ann))
    snapshot.error("not-an-address", lambda: ses.create_contact(ContactListName=name, EmailAddress="not an address"))
    snapshot.error("a-topic-the-list-does-not-have", lambda: ses.create_contact(
        ContactListName=name, EmailAddress="cy@example.com", TopicPreferences=[{"TopicName": "ghost", "SubscriptionStatus": "OPT_IN"}]))
    snapshot.error("attributes-that-are-not-json", lambda: ses.create_contact(
        ContactListName=name, EmailAddress="di@example.com", AttributesData="not json"))
    snapshot.error("in-a-missing-list", lambda: ses.create_contact(ContactListName=names("none"), EmailAddress=ann))
    snapshot.error("get-missing", lambda: ses.get_contact(ContactListName=name, EmailAddress="nobody@example.com"))
    snapshot.error("update-missing", lambda: ses.update_contact(ContactListName=name, EmailAddress="nobody@example.com"))
    snapshot.error("bad-filter-status", lambda: ses.list_contacts(ContactListName=name, Filter={"FilteredStatus": "MAYBE"}))
    snapshot.match("delete", ses.delete_contact(ContactListName=name, EmailAddress=ann))
    snapshot.error("delete-again", lambda: ses.delete_contact(ContactListName=name, EmailAddress=ann))


def test_what_v2_says_about_the_account(client, snapshot):
    """Reads. The account's own numbers: doze-cloud answers production access, AWS the account's real state."""
    ses = client("sesv2")
    snapshot.outcome("account", lambda: ses.get_account(), drop=("Details",))
    snapshot.outcome("dedicated-ip-pools", lambda: ses.list_dedicated_ip_pools())
    snapshot.outcome("import-jobs", lambda: ses.list_import_jobs(ImportDestinationType="SUPPRESSION_LIST"))
