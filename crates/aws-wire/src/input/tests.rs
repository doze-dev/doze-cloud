#![allow(clippy::unwrap_used)]

use aws_schema::arena::Arena;
use aws_schema::json::decode;
use aws_schema::patterns::Patterns;
use aws_schema::tables::Tables;
use serde_json::json;

use super::In;
use crate::RequestId;
use crate::service::{Call, Caller};

fn call(tables: &'static Tables, op: &str, body: &str) -> Call {
    let op = tables.find_op(op).unwrap();
    let shape = tables.op(op).unwrap().input.unwrap();
    let mut arena = Arena::new();
    let root = decode(tables, &Patterns::new(tables), shape, body, &mut arena).unwrap();
    Call {
        op,
        id: RequestId::new(),
        caller: Caller {
            access_key_id: "test".into(),
            account_id: "000000000000".into(),
            region: "us-east-1".into(),
            endpoint: String::new(),
            service: None,
            session_token: None,
        },
        body: body.to_owned(),
        arena,
        root,
    }
}

/// The decoder refuses a repeated member; a tree that holds one anyway (the lenient reader keeps both) reads as the handler's view
/// reads it, the last one, so authorization never judges a value the handler does not act on.
#[test]
fn a_name_held_twice_reads_as_the_view_reads_it() {
    use aws_model_sqs::keys::SendMessageRequest as S;
    use aws_schema::view::View;
    let tables = &aws_model_sqs::tables::TABLES;
    let body = r#"{"QueueUrl":"allowed","QueueUrl":"secret","MessageBody":"x","MessageAttributes":{"a":{"DataType":"String","StringValue":"1"},"a":{"DataType":"String","StringValue":"2"}}}"#;
    let op = tables.find_op("SendMessage").unwrap();
    let shape = tables.op(op).unwrap().input.unwrap();
    let pats = Patterns::new(tables);
    let mut arena = Arena::new();
    assert!(matches!(
        decode(tables, &pats, shape, body, &mut arena),
        Err(aws_schema::json::Violation::Repeated { .. })
    ));
    arena.clear();
    let root = aws_schema::json::decode_lenient(tables, &pats, shape, body, &mut arena).unwrap();
    let mut c = call(
        tables,
        "SendMessage",
        r#"{"QueueUrl":"u","MessageBody":"x"}"#,
    );
    (c.body, c.arena, c.root) = (body.to_owned(), arena, root);
    let input = In::of(tables, &c);
    let view = View::<S>::root(&c.arena, &c.body, c.root).unwrap();
    assert_eq!(input.opt("QueueUrl"), view.get(S::QUEUE_URL));
    assert_eq!(input.opt("QueueUrl"), Some("secret"));
    let attr = input.get("MessageAttributes").unwrap().get("a").unwrap();
    assert_eq!(attr.opt("StringValue"), Some("2"));
}

#[test]
fn members_lists_maps_and_pointers_read_as_the_body_says() {
    let tables = &aws_model_sfn::tables::TABLES;
    let c = call(
        tables,
        "CreateStateMachineAlias",
        r#"{"name":"live","routingConfiguration":[{"stateMachineVersionArn":"arn:sm:m:1","weight":100}]}"#,
    );
    let input = In::of(tables, &c);
    assert_eq!(input.opt("name"), Some("live"));
    assert_eq!(input.s("description"), "");
    assert!(input.get("description").is_none());
    assert!(
        input
            .get("routingConfiguration")
            .unwrap()
            .is_nonempty_list()
    );
    assert_eq!(
        input
            .pointer("/routingConfiguration/0/stateMachineVersionArn")
            .and_then(|v| v.as_str()),
        Some("arn:sm:m:1")
    );
    assert_eq!(
        input.list("routingConfiguration")[0].int("weight"),
        Some(100)
    );
    assert_eq!(input.account(), "000000000000");
    assert_eq!(input.region(), "us-east-1");

    let tables = &aws_model_dynamodb::tables::TABLES;
    let c = call(
        tables,
        "BatchGetItem",
        r#"{"RequestItems":{"orders":{"Keys":[{"id":{"S":"a"}}]},"carts":{"Keys":[{"id":{"S":"b"}}],"ConsistentRead":true}}}"#,
    );
    let items = In::of(tables, &c).get("RequestItems").unwrap();
    assert!(items.is_map());
    assert_eq!(items.keys().collect::<Vec<_>>(), ["orders", "carts"]);
    let keys = items.get("orders").unwrap().get("Keys").unwrap();
    assert_eq!(keys.items().len(), 1);
    let carts = items.get("carts").unwrap();
    assert_eq!(carts.flag("ConsistentRead"), Some(true));
    // Only a list is a list.
    assert!(!carts.get("ConsistentRead").unwrap().is_nonempty_list());
    assert!(carts.get("ConsistentRead").unwrap().as_array().is_none());
}

#[test]
fn shorthands_read_strings_pairs_numbers_and_times() {
    let tables = &aws_model_sqs::tables::TABLES;
    let c = call(
        tables,
        "CreateQueue",
        r#"{"QueueName":"qA","Attributes":{"DelaySeconds":"5","VisibilityTimeout":"30"},"tags":{"b":"2","a":"1"}}"#,
    );
    let input = In::of(tables, &c);
    // An escaped string reads decoded.
    assert_eq!(input.s("QueueName"), "qA");
    assert_eq!(
        input.string_pairs("tags"),
        [("b".into(), "2".into()), ("a".into(), "1".into())]
    );
    assert_eq!(input.string_pairs("Absent"), []);
    assert_eq!(input.strings("Absent"), Vec::<String>::new());

    let tables = &aws_model_sqs::tables::TABLES;
    let c = call(
        tables,
        "ReceiveMessage",
        r#"{"QueueUrl":"u","MaxNumberOfMessages":3,"MessageAttributeNames":["a","b"]}"#,
    );
    let input = In::of(tables, &c);
    assert_eq!(input.int("MaxNumberOfMessages"), Some(3));
    assert_eq!(input.num("MaxNumberOfMessages"), Some(3.0));
    assert_eq!(input.strings("MessageAttributeNames"), ["a", "b"]);

    let tables = &aws_model_sfn::tables::TABLES;
    let c = call(
        tables,
        "CreateStateMachine",
        r#"{"name":"m","definition":"{}","roleArn":"arn:aws:iam::000000000000:role/r","tags":[{"key":"k","value":"v"},{"key":"x"}]}"#,
    );
    assert_eq!(
        In::of(tables, &c).key_values("tags", "key", "value"),
        [("k".into(), "v".into()), ("x".into(), String::new())]
    );
}

#[test]
fn a_blob_reads_as_its_bytes_and_as_base64_in_json() {
    let tables = &aws_model_lambda::tables::TABLES;
    let c = call(
        tables,
        "CreateFunction",
        r#"{"FunctionName":"f","Role":"arn:aws:iam::000000000000:role/r","Code":{"ZipFile":"aGVsbG8="},"Timeout":3,"Publish":true}"#,
    );
    let input = In::of(tables, &c);
    let code = input.get("Code").unwrap();
    assert_eq!(code.bytes("ZipFile"), Some(&b"hello"[..]));
    assert_eq!(
        input.to_json(),
        json!({"FunctionName":"f","Role":"arn:aws:iam::000000000000:role/r","Code":{"ZipFile":"aGVsbG8="},"Timeout":3,"Publish":true})
    );
    assert_eq!(input.json("Code"), Some(json!({"ZipFile":"aGVsbG8="})));
    assert_eq!(
        input.members().map(|(k, _)| k).collect::<Vec<_>>(),
        ["FunctionName", "Role", "Code", "Timeout", "Publish"]
    );
}

#[test]
fn a_call_with_no_input_reads_as_an_empty_structure() {
    let tables = &aws_model_sqs::tables::TABLES;
    let mut c = call(tables, "ListQueues", "{}");
    c.root = aws_schema::arena::NIL;
    let input = In::of(tables, &c);
    assert_eq!(input.to_json(), json!({}));
    assert!(input.get("QueueNamePrefix").is_none());
    assert_eq!(input.members().count(), 0);
}
