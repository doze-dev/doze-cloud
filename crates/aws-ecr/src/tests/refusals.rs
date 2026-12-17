//! What ECR refuses, and in which words: the model's checks as ECR answers them, and the rules that are ECR's own. The words are
//! those recorded from AWS (`conformance/snapshots/test_ecr.json`).

use serde_json::{Value, json};

use super::{ACCOUNT, World};

async fn refused(w: &World, op: &str, request: Value) -> (String, String) {
    let e = w
        .run(op, &request)
        .await
        .err()
        .unwrap_or_else(|| panic!("{op} answered"));
    (e.code.to_string(), e.message)
}

fn invalid(at: &str, must: &str) -> (String, String) {
    (
        "InvalidParameterException".to_owned(),
        format!("Invalid parameter at '{at}' failed to satisfy constraint: '{must}'"),
    )
}

#[tokio::test]
async fn a_name_that_fails_the_model_is_named_with_the_rule_it_broke() {
    let w = World::new();
    let pattern = r"must satisfy regular expression '[a-z0-9]+((\.|_|__|-+)[a-z0-9]+)*(/[a-z0-9]+((\.|_|__|-+)[a-z0-9]+)*)*'";
    for name in ["Upper", "/app", "app/", "a//b", "a b"] {
        assert_eq!(
            refused(&w, "CreateRepository", json!({"repositoryName": name})).await,
            invalid("repositoryName", pattern),
            "{name}"
        );
    }
    let long = "x".repeat(257);
    assert_eq!(
        refused(&w, "CreateRepository", json!({"repositoryName": long})).await,
        invalid(
            "repositoryName",
            "must have length less than or equal to 256"
        )
    );
}

#[tokio::test]
async fn an_enum_value_is_answered_with_the_set_as_ecr_prints_it() {
    let w = World::new();
    assert_eq!(
        refused(
            &w,
            "PutImageTagMutability",
            json!({"repositoryName": "app", "imageTagMutability": "SOMETIMES"})
        )
        .await,
        invalid(
            "imageTagMutability",
            "Member must satisfy enum value set: [IMMUTABLE, MUTABLE, MUTABLE_WITH_EXCLUSION, IMMUTABLE_WITH_EXCLUSION]"
        )
    );
}

#[test]
fn a_member_is_named_by_its_way_down_the_request() {
    use aws_model_ecr::tables::TABLES;
    use aws_schema::arena::Arena;
    use aws_schema::json::decode;
    use aws_schema::patterns::Patterns;

    let ask = |op: &str, body: &str| {
        let op = TABLES.find_op(op).unwrap();
        let shape = TABLES.op(op).unwrap().input.unwrap();
        let v = decode(
            &TABLES,
            &Patterns::new(&TABLES),
            shape,
            body,
            &mut Arena::new(),
        )
        .unwrap_err();
        crate::invalid::answer(&v, body).message
    };
    assert_eq!(
        ask(
            "CreateRepository",
            r#"{"repositoryName":"app","encryptionConfiguration":{"encryptionType":"ROT13"}}"#
        ),
        invalid(
            "encryptionConfiguration.encryptionType",
            "Member must satisfy enum value set: [AES256, KMS_DSSE, KMS]"
        )
        .1
    );
    assert_eq!(
        ask("GetAuthorizationToken", r#"{"registryIds":["abc"]}"#),
        invalid(
            "registryIds",
            "Member must satisfy constraint: [Member must satisfy regular expression pattern: [0-9]{12}]"
        )
        .1
    );
}

#[tokio::test]
async fn names_and_a_page_size_cannot_be_asked_for_together() {
    let w = World::new();
    assert_eq!(
        refused(
            &w,
            "DescribeRepositories",
            json!({"repositoryNames": ["app"], "maxResults": 5})
        )
        .await,
        invalid(
            "MaxResults",
            "Cannot provide MaxResults if providing RepositoryNames"
        )
    );
    assert_eq!(
        refused(
            &w,
            "DescribeRepositories",
            json!({"nextToken": "not-a-token"})
        )
        .await,
        invalid("NextToken", "Invalid next token provided")
    );
}

#[tokio::test]
async fn tags_name_a_repository_that_is_there_and_keys_a_caller_may_set() {
    let w = World::new();
    w.create("app").await;
    let arn = format!("arn:aws:ecr:us-east-1:{ACCOUNT}:repository/app");
    let gone = format!("arn:aws:ecr:us-east-1:{ACCOUNT}:repository/gone");
    let missing = (
        "RepositoryNotFoundException".to_owned(),
        format!(
            "The repository with name 'gone' does not exist in the registry with id '{ACCOUNT}'"
        ),
    );
    assert_eq!(
        refused(&w, "ListTagsForResource", json!({"resourceArn": gone})).await,
        missing
    );
    assert_eq!(
        refused(
            &w,
            "UntagResource",
            json!({"resourceArn": gone, "tagKeys": ["a"]})
        )
        .await,
        missing
    );
    assert_eq!(
        refused(
            &w,
            "ListTagsForResource",
            json!({"resourceArn": "not-an-arn"})
        )
        .await,
        invalid("resourceArn", "Invalid ARN")
    );
    let tag = |key: &str| json!({"resourceArn": arn, "tags": [{"Key": key, "Value": "x"}]});
    assert_eq!(
        refused(&w, "TagResource", tag("aws:mine")).await,
        (
            "InvalidTagParameterException".to_owned(),
            "Caller is an end user and not allowed to mutate system tags".to_owned()
        )
    );
    assert_eq!(
        refused(&w, "TagResource", tag("")).await,
        (
            "InvalidTagParameterException".to_owned(),
            "Tag parameters are invalid".to_owned()
        )
    );
    assert_eq!(
        w.ok("ListTagsForResource", json!({"resourceArn": arn}))
            .await["tags"],
        json!([])
    );
}

#[tokio::test]
async fn a_repository_policy_needs_a_principal() {
    let w = World::new();
    w.create("app").await;
    for text in [
        "not json",
        r#"{"Statement":[{"Effect":"Allow","Action":["ecr:BatchGetImage"]}]}"#,
    ] {
        assert_eq!(
            refused(
                &w,
                "SetRepositoryPolicy",
                json!({"repositoryName": "app", "policyText": text})
            )
            .await,
            invalid("PolicyText", "Invalid repository policy provided")
        );
    }
}

#[tokio::test]
async fn a_lifecycle_policy_is_refused_in_the_words_of_the_rule_it_breaks() {
    let w = World::new();
    w.create("app").await;
    let rule = json!({"rulePriority": 1, "selection": {"tagStatus": "untagged", "countType": "imageCountMoreThan", "countNumber": 1},
                      "action": {"type": "expire"}});
    let with = |pointer: &str, value: Value| {
        let mut r = rule.clone();
        let (parent, key) = pointer.rsplit_once('/').unwrap();
        r.pointer_mut(parent).unwrap()[key] = value;
        r
    };
    let any = with("/selection/tagStatus", json!("any"));
    let mut second_any = any.clone();
    second_any["rulePriority"] = json!(2);
    let cases: Vec<(Value, &str)> = vec![
        (
            json!([]),
            "array is too short: must have at least 1 elements but instance has 0 elements\n",
        ),
        (
            json!([{"rulePriority": 1, "action": {"type": "expire"}}]),
            "object has missing required properties ([\"selection\"])\n",
        ),
        (json!([rule, rule]), "Duplicate priority in multiple rules"),
        (
            json!([with("/selection/tagPrefixList", json!(["x"]))]),
            "Cannot specify tagPrefixList when tagStatus=UNTAGGED",
        ),
        (
            json!([with("/selection/tagStatus", json!("tagged"))]),
            "Must specify tagPrefixList or tagPatternList when tagStatus=TAGGED.",
        ),
        (
            json!([with("/selection/countNumber", json!(0))]),
            "numeric instance is lower than the required minimum (minimum: 1, found: 0)\n",
        ),
        (
            json!([with("/selection/countType", json!("whenever"))]),
            "instance failed to match exactly one schema (matched 0 out of 4)\n",
        ),
        (
            json!([with("/action/type", json!("archive"))]),
            "instance failed to match exactly one schema (matched 0 out of 2)\n",
        ),
        (
            json!([any, second_any]),
            "Only one rule can specify 'ANY' tags per storage class.",
        ),
    ];
    for (rules, why) in cases {
        // The model wants 100 characters; trailing blanks are still JSON.
        let text = format!("{:100}", json!({ "rules": rules }).to_string());
        assert_eq!(
            refused(
                &w,
                "PutLifecyclePolicy",
                json!({"repositoryName": "app", "lifecyclePolicyText": text})
            )
            .await,
            invalid(
                "LifecyclePolicyText",
                &format!("Lifecycle policy validation failure: {why}")
            ),
            "{text}"
        );
    }
    let unreadable = format!("{:100}", "not json");
    assert_eq!(
        refused(
            &w,
            "PutLifecyclePolicy",
            json!({"repositoryName": "app", "lifecyclePolicyText": unreadable})
        )
        .await,
        invalid(
            "LifecyclePolicyText",
            "Lifecycle policy parsing failure: Could not map policyString into LifecyclePolicy."
        )
    );
}

#[tokio::test]
async fn a_lifecycle_policy_is_answered_without_its_spacing_and_in_its_order() {
    let w = World::new();
    w.create("app").await;
    let spaced = r#"{ "rules": [ { "rulePriority": 1, "selection": { "tagStatus": "untagged", "countType": "imageCountMoreThan", "countNumber": 1 }, "action": { "type": "expire" } } ] }"#;
    let put = w
        .ok(
            "PutLifecyclePolicy",
            json!({"repositoryName": "app", "lifecyclePolicyText": spaced}),
        )
        .await;
    assert_eq!(
        put["lifecyclePolicyText"],
        r#"{"rules":[{"rulePriority":1,"selection":{"tagStatus":"untagged","countType":"imageCountMoreThan","countNumber":1},"action":{"type":"expire"}}]}"#
    );
}

#[tokio::test]
async fn a_preview_needs_a_policy_and_none_has_run_before_one_is_started() {
    let w = World::new();
    w.create("app").await;
    assert_eq!(
        refused(
            &w,
            "StartLifecyclePolicyPreview",
            json!({"repositoryName": "app"})
        )
        .await
        .0,
        "LifecyclePolicyNotFoundException"
    );
    assert_eq!(
        refused(
            &w,
            "GetLifecyclePolicyPreview",
            json!({"repositoryName": "app"})
        )
        .await,
        (
            "LifecyclePolicyPreviewNotFoundException".to_owned(),
            format!(
                "Lifecycle policy preview does not exist for the repository with name 'app' in the registry with id '{ACCOUNT}'"
            )
        )
    );
}
