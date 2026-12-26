//! What a resource's page counts among its recent calls where a call names it with what it is in: a schedule with its group.

use serde_json::json;

use aws_peers::Mode;

use crate::world::world;

#[tokio::test]
async fn a_schedule_and_its_group_each_show_the_calls_that_acted_on_the_schedule() {
    let w = world("calls-by-name", Mode::Soft, &[]);
    let at = json!({"GroupName": "nightly", "Name": "bread"});
    w.app(
        "scheduler",
        "CreateScheduleGroup",
        &json!({"Name": "nightly"}),
    )
    .await;
    w.app(
        "scheduler",
        "CreateSchedule",
        &json!({
            "GroupName": "nightly", "Name": "bread", "ScheduleExpression": "rate(1 day)",
            "FlexibleTimeWindow": {"Mode": "OFF"},
            "Target": {"Arn": "arn:aws:sqs:us-east-1:000000000000:q", "RoleArn": "arn:aws:iam::000000000000:role/r"},
        }),
    )
    .await;
    w.app("scheduler", "GetSchedule", &at).await;
    for (kind, name, want) in [
        (
            "schedules",
            "nightly%2Fbread",
            vec!["GetSchedule", "CreateSchedule"],
        ),
        (
            "groups",
            "nightly",
            vec!["GetSchedule", "CreateSchedule", "CreateScheduleGroup"],
        ),
    ] {
        let (status, page) = w
            .get(&format!("/api/v1/resources/scheduler/{kind}/{name}"))
            .await;
        assert_eq!(status, 200, "{page}");
        let acted: Vec<&str> = page["calls"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|c| c["caller"] == "app")
            .map(|c| c["action"].as_str().unwrap())
            .collect();
        assert_eq!(acted, want, "{kind}: {page}");
    }
}
