//! Identities, configuration sets, event destinations, contacts and tags as real SES answered them (recorded 2026-12-17): what
//! each refuses, in which words, and the members an answer has and leaves out.

use aws_schema::arena::Arena;
use aws_schema::json::decode;
use aws_schema::patterns::Patterns;
use aws_wire::service::BoxFuture;
use serde_json::{Value, json};

use super::World;
use crate::api::Api;
use crate::settings::{Pools, Settings};

fn refused(w: &mut World, api: Api, op: &str, request: Value) -> (String, String) {
    w.err(api, op, &request)
}

fn bad(words: &str) -> (String, String) {
    ("BadRequestException".to_owned(), words.to_owned())
}

fn gone(words: &str) -> (String, String) {
    ("NotFoundException".to_owned(), words.to_owned())
}

fn with_domain() -> World {
    let mut w = World::new();
    w.v2(
        "CreateEmailIdentity",
        &json!({"EmailIdentity": "shop.example"}),
    );
    w
}

#[test]
fn a_mail_from_domain_is_below_its_identity() {
    let mut w = with_domain();
    let outside =
        json!({"EmailIdentity": "shop.example", "MailFromDomain": "elsewhere.example.org"});
    assert_eq!(
        refused(
            &mut w,
            Api::V2,
            "PutEmailIdentityMailFromAttributes",
            outside
        ),
        bad(
            "Provided MAIL-FROM domain <elsewhere.example.org> is not subdomain of the domain of the identity <shop.example>."
        )
    );
    let v1 = json!({"Identity": "shop.example", "MailFromDomain": "notshop.example"});
    assert_eq!(
        refused(&mut w, Api::V1, "SetIdentityMailFromDomain", v1).0,
        "InvalidParameterValue"
    );
    w.v2(
        "PutEmailIdentityMailFromAttributes",
        &json!({"EmailIdentity": "shop.example", "MailFromDomain": "Mail.shop.example"}),
    );
    // No domain at all clears it.
    w.v2(
        "PutEmailIdentityMailFromAttributes",
        &json!({"EmailIdentity": "shop.example"}),
    );
    let got = w.v2(
        "GetEmailIdentity",
        &json!({"EmailIdentity": "shop.example"}),
    );
    assert_eq!(
        got["MailFromAttributes"],
        json!({"BehaviorOnMxFailure": "USE_DEFAULT_VALUE"})
    );
}

#[test]
fn unset_notification_topics_and_mail_from_members_are_left_out() {
    let mut w = with_domain();
    let ask = json!({"Identities": ["shop.example"]});
    let n = w.v1("GetIdentityNotificationAttributes", &ask);
    let n = &n["NotificationAttributes"]["shop.example"];
    assert!(
        n.get("BounceTopic").is_none() && n.get("DeliveryTopic").is_none(),
        "{n}"
    );
    let m = w.v1("GetIdentityMailFromDomainAttributes", &ask);
    assert_eq!(
        m["MailFromDomainAttributes"]["shop.example"],
        json!({"BehaviorOnMXFailure": "UseDefaultValue"})
    );
    let topic =
        json!({"Identity": "shop.example", "NotificationType": "Bounce", "SnsTopic": "not-an-arn"});
    assert_eq!(
        refused(&mut w, Api::V1, "SetIdentityNotificationTopic", topic).1,
        "SNS topic not-an-arn is invalid."
    );
}

#[test]
fn a_hundred_identities_are_asked_about_at_most() {
    let mut w = World::new();
    let names: Vec<String> = (0..101).map(|n| format!("d{n}.example")).collect();
    for op in [
        "GetIdentityDkimAttributes",
        "GetIdentityVerificationAttributes",
        "GetIdentityNotificationAttributes",
        "GetIdentityMailFromDomainAttributes",
    ] {
        let got = refused(&mut w, Api::V1, op, json!({"Identities": names}));
        assert_eq!(got.0, "InvalidParameterValue", "{op}");
        assert!(
            got.1.contains("up to 100 identities at a time"),
            "{op}: {}",
            got.1
        );
    }
    w.v1(
        "GetIdentityDkimAttributes",
        &json!({"Identities": names[..100]}),
    );
}

#[test]
fn v1_takes_a_domain_of_one_label_and_it_vouches_for_nothing_below_it() {
    let mut w = World::new();
    w.v1("VerifyDomainIdentity", &json!({"Domain": "com"}));
    assert!(w.core.verified("us-east-1", "ann@com"));
    assert!(!w.core.verified("us-east-1", "ann@shop.com"));
    assert_eq!(
        refused(
            &mut w,
            Api::V1,
            "VerifyDomainIdentity",
            json!({"Domain": "with space.example"})
        )
        .1,
        "Invalid domain name with space.example."
    );
    assert_eq!(
        refused(
            &mut w,
            Api::V2,
            "CreateEmailIdentity",
            json!({"EmailIdentity": "with space.example"})
        ),
        bad("Identity with space.example is invalid. Must be a valid email address or domain.")
    );
}

#[test]
fn an_identity_that_is_not_there_is_named_as_each_call_names_it() {
    let mut w = World::new();
    let id = json!({"EmailIdentity": "none.example"});
    assert_eq!(
        refused(&mut w, Api::V2, "GetEmailIdentity", id.clone()),
        gone("Email identity <none.example> does not exist.")
    );
    assert_eq!(
        refused(&mut w, Api::V2, "DeleteEmailIdentity", id),
        gone("Email identity none.example does not exist.")
    );
    let dkim = json!({"EmailIdentity": "none.example", "SigningEnabled": true});
    assert_eq!(
        refused(&mut w, Api::V2, "PutEmailIdentityDkimAttributes", dkim),
        bad("Domain none.example is not verified for DKIM signing.")
    );
}

#[test]
fn a_key_length_asked_for_later_is_the_next_one_and_the_tokens_stay() {
    let mut w = World::new();
    let made = w.v2(
        "CreateEmailIdentity",
        &json!({"EmailIdentity": "shop.example"}),
    );
    let tokens = made["DkimAttributes"]["Tokens"].clone();
    assert_eq!(
        made["DkimAttributes"]["SigningHostedZone"],
        json!("dkim.amazonses.com")
    );
    let put = w.v2(
        "PutEmailIdentityDkimSigningAttributes",
        &json!({"EmailIdentity": "shop.example", "SigningAttributesOrigin": "AWS_SES",
            "SigningAttributes": {"NextSigningKeyLength": "RSA_1024_BIT"}}),
    );
    assert_eq!(put["DkimTokens"], tokens);
    let got = w.v2(
        "GetEmailIdentity",
        &json!({"EmailIdentity": "shop.example"}),
    );
    assert_eq!(
        got["DkimAttributes"]["CurrentSigningKeyLength"],
        json!("RSA_2048_BIT")
    );
    assert_eq!(
        got["DkimAttributes"]["NextSigningKeyLength"],
        json!("RSA_1024_BIT")
    );

    // Made again after it is deleted, it has none of the old one's.
    w.v2(
        "DeleteEmailIdentity",
        &json!({"EmailIdentity": "shop.example"}),
    );
    let again = w.v2(
        "CreateEmailIdentity",
        &json!({"EmailIdentity": "shop.example"}),
    );
    assert_eq!(
        again["DkimAttributes"]["NextSigningKeyLength"],
        json!("RSA_2048_BIT")
    );
}

#[test]
fn policies_come_back_without_the_space_between_their_tokens() {
    let mut w = with_domain();
    let policy = "{ \"b\": \"two  words \\\" here\",\n  \"a\": [1, 2] }";
    let ask = json!({"EmailIdentity": "shop.example", "PolicyName": "send", "Policy": policy});
    w.v2("CreateEmailIdentityPolicy", &ask);
    let got = w.v2(
        "GetEmailIdentityPolicies",
        &json!({"EmailIdentity": "shop.example"}),
    );
    assert_eq!(
        got["Policies"]["send"],
        json!("{\"b\":\"two  words \\\" here\",\"a\":[1,2]}")
    );
    assert_eq!(
        refused(&mut w, Api::V2, "CreateEmailIdentityPolicy", ask),
        (
            "AlreadyExistsException".to_owned(),
            "Policy <send> already exists".to_owned()
        )
    );
    let none = json!({"EmailIdentity": "shop.example", "PolicyName": "none"});
    assert_eq!(
        refused(&mut w, Api::V2, "DeleteEmailIdentityPolicy", none),
        gone("Policy <none> does not exist")
    );
    let text = json!({"EmailIdentity": "shop.example", "PolicyName": "x", "Policy": "not json"});
    assert_eq!(
        refused(&mut w, Api::V2, "CreateEmailIdentityPolicy", text),
        bad("Unable to parse policy.")
    );
}

#[test]
fn each_list_words_its_own_page_size_and_token() {
    let mut w = World::new();
    assert_eq!(
        refused(
            &mut w,
            Api::V2,
            "ListEmailIdentities",
            json!({"PageSize": 1001})
        ),
        bad("Value 1001 for parameter PageSize is invalid. PageSize must be between 1 and 1000.")
    );
    assert_eq!(
        refused(
            &mut w,
            Api::V2,
            "ListEmailIdentities",
            json!({"NextToken": "nope"})
        ),
        bad("Invalid NextToken <nope>.")
    );
    assert_eq!(
        refused(
            &mut w,
            Api::V2,
            "ListConfigurationSets",
            json!({"PageSize": 1001})
        ),
        bad("The page size must be between 1 and 1000")
    );
    assert_eq!(
        refused(
            &mut w,
            Api::V2,
            "ListConfigurationSets",
            json!({"NextToken": "nope"})
        ),
        bad("invalid nextToken")
    );
    assert_eq!(
        refused(&mut w, Api::V1, "ListIdentities", json!({"MaxItems": 1001})).1,
        "Value 1001 for parameter MaxItems is invalid. MaxItems must be between 1 and 1000."
    );
}

#[test]
fn a_configuration_set_says_what_it_defaults_to() {
    let mut w = World::new();
    let name = json!({"ConfigurationSetName": "app"});
    w.v2("CreateConfigurationSet", &name);
    let got = w.v2("GetConfigurationSet", &name);
    assert_eq!(got["DeliveryOptions"], json!({}));
    assert_eq!(
        got["ReputationOptions"],
        json!({"ReputationMetricsEnabled": true})
    );
    w.clock.advance(5_000);
    w.v2(
        "PutConfigurationSetReputationOptions",
        &json!({"ConfigurationSetName": "app", "ReputationMetricsEnabled": false}),
    );
    let after = w.v2("GetConfigurationSet", &name);
    assert_eq!(
        after["ReputationOptions"]["ReputationMetricsEnabled"],
        json!(false)
    );
    assert!(
        after["ReputationOptions"]["LastFreshStart"].is_number(),
        "{after}"
    );
}

#[test]
fn a_configuration_set_name_is_letters_digits_and_64_at_most() {
    let mut w = World::new();
    assert_eq!(
        refused(
            &mut w,
            Api::V2,
            "CreateConfigurationSet",
            json!({"ConfigurationSetName": "set name"})
        ),
        bad(
            "Invalid configuration set name <set name>: only alphanumeric ASCII characters, '_', and '-' are allowed."
        )
    );
    assert_eq!(
        refused(
            &mut w,
            Api::V2,
            "CreateConfigurationSet",
            json!({"ConfigurationSetName": "x".repeat(65)})
        ),
        bad("Configuration set name cannot exceed 64 characters.")
    );
}

#[test]
fn an_event_destination_says_where_and_what() {
    let mut w = World::new();
    w.v2(
        "CreateConfigurationSet",
        &json!({"ConfigurationSetName": "app"}),
    );
    let set = json!({"ConfigurationSetName": "app"});
    assert_eq!(
        w.v2("GetConfigurationSetEventDestinations", &set),
        json!({})
    );
    let cloudwatch = json!({"DimensionConfigurations": [{"DimensionName": "c",
        "DimensionValueSource": "MESSAGE_TAG", "DefaultDimensionValue": "none"}]});
    let dest = |name: &str, definition: Value| json!({"ConfigurationSetName": "app", "EventDestinationName": name, "EventDestination": definition});
    let op = "CreateConfigurationSetEventDestination";
    let nowhere = dest(
        "a",
        json!({"Enabled": true, "MatchingEventTypes": ["SEND"]}),
    );
    assert_eq!(
        refused(&mut w, Api::V2, op, nowhere),
        bad("Event destination is not provided.")
    );
    let nothing = dest(
        "a",
        json!({"Enabled": true, "MatchingEventTypes": [], "CloudWatchDestination": cloudwatch}),
    );
    assert_eq!(
        refused(&mut w, Api::V2, op, nothing),
        bad("At least one event type must be specified.")
    );

    let gone_from_empty = json!({"ConfigurationSetName": "app", "EventDestinationName": "m"});
    assert_eq!(
        refused(
            &mut w,
            Api::V2,
            "DeleteConfigurationSetEventDestination",
            gone_from_empty
        ),
        gone("No EventDestination found for app")
    );
    let whole = dest(
        "m",
        json!({"Enabled": true, "MatchingEventTypes": ["SEND", "BOUNCE"], "CloudWatchDestination": cloudwatch}),
    );
    w.v2(op, &whole);
    let listed = w.v2("GetConfigurationSetEventDestinations", &set);
    assert_eq!(
        listed["EventDestinations"][0]["MatchingEventTypes"],
        json!(["BOUNCE", "SEND"])
    );
    assert_eq!(
        refused(&mut w, Api::V2, op, whole),
        (
            "AlreadyExistsException".to_owned(),
            "An event destination with name <m> already exists for configuration set <app>."
                .to_owned()
        )
    );
    let other = json!({"ConfigurationSetName": "app", "EventDestinationName": "none"});
    assert_eq!(
        refused(
            &mut w,
            Api::V2,
            "DeleteConfigurationSetEventDestination",
            other
        ),
        gone("An event destination with name <none> does not exist for configuration set <app>.")
    );
}

/// What the lookup before a call says about `op`.
fn looked_up(w: &World, op: &str, request: &Value) -> Option<String> {
    let call = w.v2.call(w.v2.op(op), request).unwrap();
    let refusal = w.rt.block_on(w.core.unknown_reference(&call, Api::V2));
    refusal.map(|e| e.message)
}

#[test]
fn an_event_destination_for_a_topic_that_is_not_there_is_refused() {
    let mut w = World::new();
    w.v2(
        "CreateConfigurationSet",
        &json!({"ConfigurationSetName": "app"}),
    );
    let dest = |topic: &str| {
        json!({"ConfigurationSetName": "app", "EventDestinationName": "sns", "EventDestination":
            {"Enabled": true, "MatchingEventTypes": ["SEND"], "SnsDestination": {"TopicArn": topic}}})
    };
    let op = "CreateConfigurationSetEventDestination";
    let none = format!("arn:aws:sns:us-east-1:{}:none", super::ACCOUNT);
    assert_eq!(
        looked_up(&w, op, &dest(&none)),
        Some(format!("No account can be found for SNS topic <{none}>."))
    );
    let there = w.peer("sns", "CreateTopic", &json!({"Name": "events"}))["TopicArn"].clone();
    assert_eq!(looked_up(&w, op, &dest(there.as_str().unwrap())), None);
}

#[test]
fn a_sending_pool_is_looked_up_where_pools_are_kept() {
    let pools = Pools::new(|_, _, name| -> BoxFuture<'static, bool> {
        Box::pin(async move { name == "kept" })
    });
    let w = World::with(Settings {
        pools: Some(pools),
        ..Settings::default()
    });
    let with = |pool: &str| json!({"ConfigurationSetName": "app", "DeliveryOptions": {"SendingPoolName": pool}});
    assert_eq!(
        looked_up(&w, "CreateConfigurationSet", &with("absent")).as_deref(),
        Some("SendingPool <absent> doesn't exist")
    );
    assert_eq!(looked_up(&w, "CreateConfigurationSet", &with("kept")), None);
    // Where nobody keeps pools, any name is taken.
    assert_eq!(
        looked_up(&World::new(), "CreateConfigurationSet", &with("absent")),
        None
    );
}

#[test]
fn a_contact_list_has_a_plain_name_and_topics_of_different_names() {
    let mut w = World::new();
    assert_eq!(
        refused(
            &mut w,
            Api::V2,
            "CreateContactList",
            json!({"ContactListName": "the list"})
        ),
        bad(
            "ContactListName can contain up to 64 characters. Only alphanumeric characters, underscores(_) and hyphens(-) are allowed."
        )
    );
    let topic =
        json!({"TopicName": "news", "DisplayName": "News", "DefaultSubscriptionStatus": "OPT_OUT"});
    let twice = json!([topic.clone(), topic.clone()]);
    assert_eq!(
        refused(
            &mut w,
            Api::V2,
            "CreateContactList",
            json!({"ContactListName": "a", "Topics": twice})
        ),
        bad("Duplicate topic names are not allowed within a List.")
    );
    w.v2(
        "CreateContactList",
        &json!({"ContactListName": "a", "Topics": [topic]}),
    );
    assert_eq!(
        refused(
            &mut w,
            Api::V2,
            "UpdateContactList",
            json!({"ContactListName": "a", "Topics": twice})
        ),
        bad("Duplicate topic names are not allowed within a List.")
    );
    assert_eq!(
        refused(
            &mut w,
            Api::V2,
            "CreateContactList",
            json!({"ContactListName": "a"})
        ),
        bad("A maximum of 1 Lists allowed per account.")
    );
    assert_eq!(
        refused(
            &mut w,
            Api::V2,
            "GetContactList",
            json!({"ContactListName": "b"})
        ),
        gone("List with name: b doesn't exist.")
    );
}

#[test]
fn a_contact_keeps_its_topics_through_an_update_and_shows_defaults_for_the_rest() {
    let mut w = World::new();
    let topic = |name: &str| json!({"TopicName": name, "DisplayName": name, "DefaultSubscriptionStatus": "OPT_OUT"});
    w.v2(
        "CreateContactList",
        &json!({"ContactListName": "a", "Topics": [topic("news"), topic("tips")]}),
    );
    let ann = json!({"ContactListName": "a", "EmailAddress": "ann@example.com"});
    w.v2(
        "CreateContact",
        &json!({"ContactListName": "a", "EmailAddress": "ann@example.com", "AttributesData": "{\"plan\": 1}",
            "TopicPreferences": [{"TopicName": "news", "SubscriptionStatus": "OPT_IN"}]}),
    );
    let got = w.v2("GetContact", &ann);
    assert_eq!(
        got["TopicDefaultPreferences"],
        json!([{"TopicName": "tips", "SubscriptionStatus": "OPT_OUT"}])
    );

    w.v2(
        "UpdateContact",
        &json!({"ContactListName": "a", "EmailAddress": "ann@example.com", "UnsubscribeAll": true}),
    );
    let got = w.v2("GetContact", &ann);
    assert_eq!(
        got["TopicPreferences"],
        json!([{"TopicName": "news", "SubscriptionStatus": "OPT_IN"}])
    );
    assert!(got.get("AttributesData").is_none(), "{got}");

    // Out of everything, whatever the topic says.
    let opted_in = json!({"ContactListName": "a", "Filter": {"FilteredStatus": "OPT_IN", "TopicFilter": {"TopicName": "news"}}});
    assert_eq!(w.v2("ListContacts", &opted_in)["Contacts"], json!([]));

    w.v2(
        "CreateContact",
        &json!({"ContactListName": "a", "EmailAddress": "bob@example.com"}),
    );
    let all = w.v2(
        "ListContacts",
        &json!({"ContactListName": "a", "PageSize": 1}),
    );
    assert_eq!(all["Contacts"].as_array().unwrap().len(), 2);
    assert!(
        all["Contacts"][1].get("TopicPreferences").is_none(),
        "{all}"
    );
}

#[test]
fn a_contact_is_refused_in_the_lists_words() {
    let mut w = World::new();
    w.v2("CreateContactList", &json!({"ContactListName": "a"}));
    let contact = |address: &str, extra: Value| {
        let mut v = json!({"ContactListName": "a", "EmailAddress": address});
        for (k, x) in extra.as_object().unwrap() {
            v[k] = x.clone();
        }
        v
    };
    let op = "CreateContact";
    assert_eq!(
        refused(&mut w, Api::V2, op, contact("not an address", json!({}))),
        bad("EmailAddress <not an address> is invalid")
    );
    let ghost =
        json!({"TopicPreferences": [{"TopicName": "ghost", "SubscriptionStatus": "OPT_IN"}]});
    assert_eq!(
        refused(&mut w, Api::V2, op, contact("cy@example.com", ghost)),
        bad("List: a doesn't contain Topic: ghost")
    );
    let text = json!({"AttributesData": "not json"});
    assert_eq!(
        refused(&mut w, Api::V2, op, contact("di@example.com", text)),
        bad("Attributes must be valid JSON and it can contain up to 1000 characters.")
    );
    w.v2(op, &contact("ann@example.com", json!({})));
    assert_eq!(
        refused(&mut w, Api::V2, op, contact("ann@example.com", json!({}))),
        (
            "AlreadyExistsException".to_owned(),
            "ann@example.com already exists in List.".to_owned()
        )
    );
    assert_eq!(
        refused(
            &mut w,
            Api::V2,
            "GetContact",
            contact("nobody@example.com", json!({}))
        ),
        gone("nobody@example.com doesn't exist in List.")
    );
}

#[test]
fn tags_are_refused_in_sess_words() {
    let mut w = with_domain();
    let arn = |name: &str| format!("arn:aws:ses:us-east-1:{}:identity/{name}", super::ACCOUNT);
    let tag = |arn: String, tags: Value| json!({"ResourceArn": arn, "Tags": tags});
    let one = json!([{"Key": "k", "Value": "v"}]);
    assert_eq!(
        refused(
            &mut w,
            Api::V2,
            "TagResource",
            tag(arn("none.example"), one.clone())
        ),
        gone("No EmailIdentity present with name: none.example")
    );
    assert_eq!(
        refused(&mut w, Api::V2, "TagResource", tag("nope".to_owned(), one)),
        bad("ResourceArn is not the expected format")
    );
    let twice = json!([{"Key": "k", "Value": "v"}, {"Key": "k", "Value": "w"}]);
    assert_eq!(
        refused(
            &mut w,
            Api::V2,
            "TagResource",
            tag(arn("shop.example"), twice)
        ),
        bad("Cannot provide multiple tags with the same key")
    );
    let reserved = json!([{"Key": "aws:mine", "Value": "v"}]);
    assert_eq!(
        refused(
            &mut w,
            Api::V2,
            "TagResource",
            tag(arn("shop.example"), reserved)
        ),
        bad("Failed to tag resource")
    );
}

/// How v2 answers `body`, a request for `op` that its model refuses.
fn model_v2(op: &str, body: &Value) -> (String, String) {
    let tables = &aws_model_sesv2::tables::TABLES;
    let patterns = Patterns::new(tables);
    let shape = tables
        .op(tables.find_op(op).unwrap())
        .unwrap()
        .input
        .unwrap();
    let text = body.to_string();
    let violation = decode(tables, &patterns, shape, &text, &mut Arena::new()).unwrap_err();
    let e = crate::validation::v2(&patterns, &violation, Some(&text));
    (e.code.to_string(), e.message)
}

#[test]
fn v2_names_a_refused_member_by_its_path() {
    let must = |path: &str, set: &str| {
        bad(&format!(
            "1 validation error detected: Value at '{path}' failed to satisfy constraint: Member must satisfy enum value set: [{set}]"
        ))
    };
    let tls = json!({"ConfigurationSetName": "a", "DeliveryOptions": {"TlsPolicy": "SOMETIMES"}});
    assert_eq!(
        model_v2("CreateConfigurationSet", &tls),
        must("deliveryOptions.tlsPolicy", "OPTIONAL, REQUIRE")
    );
    let length = json!({"EmailIdentity": "a.example", "DkimSigningAttributes": {"NextSigningKeyLength": "RSA_512_BIT"}});
    assert_eq!(
        model_v2("CreateEmailIdentity", &length),
        must(
            "dkimSigningAttributes.nextSigningKeyLength",
            "RSA_1024_BIT, RSA_2048_BIT"
        )
    );
    let topic = json!({"ContactListName": "a", "Topics": [{"TopicName": "t", "DisplayName": "T", "DefaultSubscriptionStatus": "MAYBE"}]});
    assert_eq!(
        model_v2("CreateContactList", &topic),
        must(
            "topics.1.member.defaultSubscriptionStatus",
            "OPT_OUT, OPT_IN"
        )
    );
    let mx = json!({"EmailIdentity": "a.example", "BehaviorOnMxFailure": "SHRUG"});
    assert_eq!(
        model_v2("PutEmailIdentityMailFromAttributes", &mx),
        must("behaviorOnMxFailure", "REJECT_MESSAGE, USE_DEFAULT_VALUE")
    );
}

#[test]
fn v2_has_words_of_its_own_for_a_few_members() {
    let dest = |types: &str, source: &str| {
        json!({"ConfigurationSetName": "a", "EventDestinationName": "d", "EventDestination": {"MatchingEventTypes": [types],
            "CloudWatchDestination": {"DimensionConfigurations": [{"DimensionName": "x", "DimensionValueSource": source, "DefaultDimensionValue": "n"}]}}})
    };
    let op = "CreateConfigurationSetEventDestination";
    assert_eq!(
        model_v2(op, &dest("TELEPATHY", "MESSAGE_TAG")),
        bad("The event destination contains an invalid event type.")
    );
    assert_eq!(
        model_v2(op, &dest("SEND", "GUESS")),
        bad("invalid CloudWatch dimension source")
    );
    let reason = json!({"ConfigurationSetName": "a", "SuppressedReasons": ["BOREDOM"]});
    assert_eq!(
        model_v2("PutConfigurationSetSuppressionOptions", &reason),
        bad("Reason BOREDOM is invalid, must be one of [BOUNCE, COMPLAINT].")
    );
    assert_eq!(
        model_v2(
            "UntagResource",
            &json!({"ResourceArn": "arn:aws:ses:us-east-1:1:identity/a"})
        ),
        ("ValidationException".to_owned(), String::new())
    );
}

#[test]
fn v1_answers_a_refused_enum_as_a_validation_error() {
    let tables = &aws_model_ses::tables::TABLES;
    let patterns = Patterns::new(tables);
    let shape = tables
        .op(tables.find_op("ListIdentities").unwrap())
        .unwrap()
        .input
        .unwrap();
    let body = json!({"IdentityType": "Pigeon"}).to_string();
    let violation = decode(tables, &patterns, shape, &body, &mut Arena::new()).unwrap_err();
    let e = crate::validation::v1(&violation);
    assert_eq!(e.code, "ValidationError");
    assert_eq!(
        e.message,
        "1 validation error detected: Value at 'identityType' failed to satisfy constraint: Member must satisfy enum value set: [Domain, EmailAddress]"
    );
}
