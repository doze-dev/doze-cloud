//! Taking over what an older build held. The whole way, from a book 0.3.13 wrote, is in doze-cloud's `tests/ecs_takeover.rs`.

use serde_json::{Value, json};

use super::World;
use crate::Older;

fn older(family: &str, fields: Value) -> Older {
    let Value::Object(fields) = fields else {
        panic!("fields are an object");
    };
    Older {
        account: "000000000000".into(),
        family: family.into(),
        fields,
        tags: Vec::new(),
        created_ms: 1,
        updated_ms: 1,
    }
}

#[tokio::test]
async fn a_record_that_cannot_be_read_is_not_taken_and_the_others_are() {
    let w = World::new();
    let held = vec![
        older("CapacityProvider", json!({"name": 7})),
        older("CapacityProvider", json!({"name": "mine"})),
        older(
            "TaskSet",
            json!({"id": "a1", "service": "ext", "taskDefinition": "no-revision"}),
        ),
        older(
            "TaskSet",
            json!({"service": "ext", "taskDefinition": "web:1"}),
        ),
    ];
    let taken = w.ecs.take_over("us-east-1", held).await.unwrap();
    assert_eq!(taken, [false, true, false, false]);
    let out = w
        .ok(
            "DescribeCapacityProviders",
            json!({"capacityProviders": ["mine"]}),
        )
        .await;
    assert_eq!(out["capacityProviders"][0]["name"], "mine");
}
