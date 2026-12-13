//! The Lab's forced events, against the real services on the bus through the console's endpoints: the index, the guide and the
//! refusals; an in-flight message that comes back, a schedule that fires, the time-to-live sweep, a cold start; and resting a
//! service, which answers its next call and is shown as resting.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing,
    clippy::too_many_lines
)]

mod support;
#[path = "lab_once/world.rs"]
mod world;

use aws_peers::Mode;
use doze_runtime::Clock as _;
use serde_json::{Value, json};
use support::{keys, ts_keys};
use world::{ONCE, lab, lab_in, queue, sent, write};

const R: &str = "us-east-1";

fn choice<'a>(form: &'a Value, value: &str) -> &'a Value {
    form["choices"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["value"] == value)
        .unwrap_or_else(|| panic!("{value} is not offered: {form}"))
}

#[tokio::test]
async fn an_in_flight_message_comes_back_with_its_receive_count_and_a_second_try_says_there_is_none()
 {
    let l = lab("sqs", &[]);
    l.app(R, "sqs", "CreateQueue", &queue("orders")).await;
    l.app(R, "sqs", "CreateQueue", &queue("idle")).await;
    let url = "http://127.0.0.1:4566/000000000000/orders";
    l.app(
        R,
        "sqs",
        "SendMessage",
        &json!({"QueueUrl": url, "MessageBody": "one"}),
    )
    .await;
    let got = l
        .app(R, "sqs", "ReceiveMessage", &json!({"QueueUrl": url}))
        .await;
    let handle = got["Messages"][0]["ReceiptHandle"]
        .as_str()
        .unwrap()
        .to_owned();

    // The form offers the queue that has something in flight first, and says how much.
    let (status, form) = l.get(&format!("{ONCE}/expire-visibility/form")).await;
    assert_eq!(status, 200, "{form}");
    assert_eq!(keys(&form), ts_keys("LabOnceForm"));
    assert_eq!(form["choices"][0]["value"], "orders");
    assert_eq!(form["choices"][0]["detail"], "1 in flight, 0 available.");
    assert_eq!(
        choice(&form, "idle")["detail"],
        "Nothing in flight; 0 available."
    );
    assert!(
        form["preview"]
            .as_str()
            .unwrap()
            .starts_with("Bring back the messages in flight in orders now")
    );
    assert_eq!(form["resting"], false);

    let (status, done) = l
        .force("expire-visibility", &json!({"choice": "orders"}))
        .await;
    assert_eq!(status, 200, "{done}");
    assert_eq!(
        (done["ok"].clone(), done["subject"].clone()),
        (json!(true), json!("orders"))
    );
    assert!(
        sent(&done["sentence"]).starts_with("Brought back 1 message that was in flight in orders"),
        "{done}"
    );
    assert_eq!(done["link"], "/resources/sqs/queues/orders");
    // It is receivable again at once, a second time received, and the first handle still names it.
    let again = l
        .app(
            R,
            "sqs",
            "ReceiveMessage",
            &json!({"QueueUrl": url, "AttributeNames": ["All"]}),
        )
        .await;
    assert_eq!(again["Messages"][0]["Body"], "one");
    assert_eq!(
        again["Messages"][0]["Attributes"]["ApproximateReceiveCount"],
        "2"
    );
    l.app(
        R,
        "sqs",
        "DeleteMessage",
        &json!({"QueueUrl": url, "ReceiptHandle": handle}),
    )
    .await;

    // With nothing in flight the Lab says so, and what the queue holds instead.
    let (_, none) = l
        .force("expire-visibility", &json!({"choice": "orders"}))
        .await;
    assert_eq!(none["ok"], false);
    assert!(
        sent(&none["sentence"]).starts_with("orders has no message in flight"),
        "{none}"
    );
    let (_, missing) = l
        .force("expire-visibility", &json!({"choice": "nope"}))
        .await;
    assert_eq!(missing["ok"], false);
    assert!(
        sent(&missing["sentence"]).starts_with("QueueDoesNotExist: "),
        "{missing}"
    );
    let (_, index) = l.get(ONCE).await;
    assert_eq!(index["history"].as_array().unwrap().len(), 3);
}

#[tokio::test]
async fn under_enforce_the_console_is_the_accounts_root_and_may_force_what_the_call_would_allow() {
    let l = lab_in("enforce", &[], Mode::Enforce);
    l.app(R, "sqs", "CreateQueue", &queue("orders")).await;
    let url = "http://127.0.0.1:4566/000000000000/orders";
    l.app(
        R,
        "sqs",
        "SendMessage",
        &json!({"QueueUrl": url, "MessageBody": "one"}),
    )
    .await;
    l.app(R, "sqs", "ReceiveMessage", &json!({"QueueUrl": url}))
        .await;
    // The same right the call `sqs:ChangeMessageVisibility` needs is asked, and the root holds it.
    let (status, done) = l
        .force("expire-visibility", &json!({"choice": "orders"}))
        .await;
    assert_eq!(status, 200, "{done}");
    assert_eq!(done["ok"], true, "{done}");
}

#[tokio::test]
async fn a_resting_service_is_described_as_resting_and_read_only_when_asked_to_be() {
    let l = lab("sqs-resting", &[]);
    l.app(R, "sqs", "CreateQueue", &queue("orders")).await;
    assert_eq!(
        l.tasks.rests().rest("sqs", R).await,
        doze_runtime::Rested::Closed
    );
    let before = l.live().len();
    let (_, form) = l.get(&format!("{ONCE}/expire-visibility/form")).await;
    assert_eq!(form["resting"], true, "{form}");
    assert_eq!(form["choices"], json!([]));
    assert!(
        form["note"]
            .as_str()
            .unwrap()
            .starts_with("SQS is resting in us-east-1")
    );
    assert_eq!(l.live().len(), before, "it was not called to draw the form");
    assert_eq!(l.runs("sqs", R), Some(false));
    // Asked to look anyway, it is read (which starts it), and the queue is there.
    let (_, form) = l
        .get(&format!("{ONCE}/expire-visibility/form?look=yes"))
        .await;
    assert_eq!(form["resting"], false);
    assert_eq!(form["choices"][0]["value"], "orders");
    assert_eq!(l.runs("sqs", R), Some(true));
    // Another region has no queue: it says so.
    let (_, form) = l
        .get(&format!(
            "{ONCE}/expire-visibility/form?region=eu-west-1&look=yes"
        ))
        .await;
    assert_eq!(form["empty"], "There is no queue in eu-west-1.");
}

#[tokio::test]
async fn a_schedule_due_in_a_day_fires_now_its_target_gets_the_message_once_and_the_plan_stays() {
    let l = lab("schedule", &[]);
    l.app(R, "sqs", "CreateQueue", &queue("email-outbox")).await;
    let target = |name: &str, state: &str| {
        json!({
            "Name": name, "ScheduleExpression": "cron(0 3 * * ? 2099)", "State": state,
            "FlexibleTimeWindow": {"Mode": "OFF"},
            "Target": {"Arn": "arn:aws:sqs:us-east-1:000000000000:email-outbox",
                "RoleArn": "arn:aws:iam::000000000000:role/scheduler", "Input": "the report"},
        })
    };
    l.app(
        R,
        "scheduler",
        "CreateSchedule",
        &target("nightly-report", "ENABLED"),
    )
    .await;
    l.app(
        R,
        "scheduler",
        "CreateSchedule",
        &target("paused", "DISABLED"),
    )
    .await;

    let (status, form) = l
        .get(&format!(
            "{ONCE}/fire-schedule/form?choice=default%2Fnightly-report"
        ))
        .await;
    assert_eq!(status, 200, "{form}");
    assert_eq!(
        choice(&form, "default/nightly-report")["detail"],
        "ENABLED; target email-outbox"
    );
    assert_eq!(
        choice(&form, "default/paused")["detail"],
        "DISABLED; target email-outbox"
    );
    assert!(
        form["preview"]
            .as_str()
            .unwrap()
            .starts_with("Invoke default/nightly-report's target now")
    );

    let (status, done) = l
        .force(
            "fire-schedule",
            &json!({"choice": "default/nightly-report"}),
        )
        .await;
    assert_eq!(status, 200, "{done}");
    assert_eq!(done["ok"], true, "{done}");
    assert_eq!(
        sent(&done["sentence"]),
        "Fired nightly-report now: it sent a message to email-outbox. Its next scheduled fire is unchanged: 2099-01-01 03:00 UTC."
    );
    assert_eq!(
        done["link"],
        "/resources/scheduler/schedules/default%2Fnightly-report"
    );
    let url = "http://127.0.0.1:4566/000000000000/email-outbox";
    let got = l
        .app(
            R,
            "sqs",
            "ReceiveMessage",
            &json!({"QueueUrl": url, "MaxNumberOfMessages": 10}),
        )
        .await;
    assert_eq!(got["Messages"].as_array().unwrap().len(), 1, "exactly once");
    assert_eq!(got["Messages"][0]["Body"], "the report");
    // Live shows the target's call as the schedule's.
    assert!(
        l.live()
            .iter()
            .any(|c| c.starts_with("sqs SendMessage via ") && c.contains("nightly-report")),
        "{:?}",
        l.live()
    );

    let (_, off) = l
        .force("fire-schedule", &json!({"choice": "default/paused"}))
        .await;
    assert_eq!(off["ok"], false);
    assert!(
        sent(&off["sentence"]).starts_with("paused is disabled"),
        "{off}"
    );
    let (_, gone) = l
        .force("fire-schedule", &json!({"choice": "default/nope"}))
        .await;
    assert_eq!(gone["ok"], false);
    assert!(
        sent(&gone["sentence"]).starts_with("ResourceNotFoundException: "),
        "{gone}"
    );
    let again = l
        .app(R, "sqs", "ReceiveMessage", &json!({"QueueUrl": url}))
        .await;
    assert_eq!(again, json!({}), "the refusals fired nothing");
}

fn table(name: &str) -> Value {
    json!({"TableName": name, "BillingMode": "PAY_PER_REQUEST",
        "KeySchema": [{"AttributeName": "pk", "KeyType": "HASH"}],
        "AttributeDefinitions": [{"AttributeName": "pk", "AttributeType": "S"}]})
}

#[tokio::test]
async fn the_sweep_removes_what_has_expired_and_not_what_has_not() {
    let l = lab("ttl", &[]);
    for name in ["sessions", "plain"] {
        l.app(R, "dynamodb", "CreateTable", &table(name)).await;
    }
    l.app(
        R,
        "dynamodb",
        "UpdateTimeToLive",
        &json!({"TableName": "sessions", "TimeToLiveSpecification": {"Enabled": true, "AttributeName": "exp"}}),
    )
    .await;
    let secs = l.clock.now_ms() / 1000;
    for (pk, s) in [("old", 60), ("new", 7_200)] {
        l.app(
            R,
            "dynamodb",
            "PutItem",
            &json!({"TableName": "sessions", "Item": {"pk": {"S": pk}, "exp": {"N": (secs + s).to_string()}}}),
        )
        .await;
    }
    // Only a table that has time to live is offered.
    let (status, form) = l.get(&format!("{ONCE}/sweep-ttl/form")).await;
    assert_eq!(status, 200, "{form}");
    assert_eq!(form["choices"].as_array().unwrap().len(), 1, "{form}");
    assert_eq!(form["choices"][0]["detail"], "Expiry in the attribute exp.");

    let (_, none) = l.force("sweep-ttl", &json!({"choice": "sessions"})).await;
    assert_eq!(none["ok"], false, "{none}");
    assert!(
        sent(&none["sentence"]).starts_with("No item of sessions has passed its time to live"),
        "{none}"
    );
    assert!(
        sent(&none["sentence"]).contains("The next item expires at 2023-11-14 22:14:20 UTC."),
        "{none}"
    );

    // A minute passes and the timer has not run yet (it sleeps on the real clock): the sweep does what the timer would.
    l.clock.set((secs + 61) * 1000);
    let (_, done) = l.force("sweep-ttl", &json!({"choice": "sessions"})).await;
    assert_eq!(done["ok"], true, "{done}");
    assert!(
        sent(&done["sentence"])
            .starts_with("Ran the time-to-live sweep: removed 1 expired item of sessions."),
        "{done}"
    );
    assert_eq!(done["link"], "/resources/dynamodb/tables/sessions");
    let left = l
        .app(R, "dynamodb", "Scan", &json!({"TableName": "sessions"}))
        .await;
    assert_eq!(left["Count"], 1);
    assert_eq!(left["Items"][0]["pk"]["S"], "new");
    let (_, off) = l.force("sweep-ttl", &json!({"choice": "plain"})).await;
    assert!(
        sent(&off["sentence"]).starts_with("Time to live is off on plain"),
        "{off}"
    );
}

#[tokio::test]
async fn a_function_with_no_process_is_already_cold_and_a_missing_one_is_said() {
    if !world::have_zip() {
        eprintln!("skipped: zip is not installed");
        return;
    }
    let l = lab("cold", &[]);
    l.app(
        R,
        "lambda",
        "CreateFunction",
        &json!({"FunctionName": "report", "Runtime": "provided.al2023", "Handler": "x",
            "Role": "arn:aws:iam::000000000000:role/r", "Code": {"ZipFile": world::function_zip()}}),
    )
    .await;
    let (status, form) = l.get(&format!("{ONCE}/cold-start/form?look=yes")).await;
    assert_eq!(status, 200, "{form}");
    assert_eq!(form["choices"][0]["value"], "report");
    assert_eq!(form["choices"][0]["detail"], "provided.al2023");
    let (_, done) = l.force("cold-start", &json!({"choice": "report"})).await;
    assert_eq!(done["ok"], false, "{done}");
    assert!(
        sent(&done["sentence"]).starts_with("report has no process running in us-east-1"),
        "{done}"
    );
    assert!(
        sent(&done["sentence"]).contains("its next invocation is already a cold one"),
        "{done}"
    );
    let (_, missing) = l.force("cold-start", &json!({"choice": "nope"})).await;
    assert!(
        sent(&missing["sentence"]).starts_with("ResourceNotFoundException: "),
        "{missing}"
    );
}

#[tokio::test]
async fn the_index_lists_the_five_kinds_and_says_why_one_cannot_be_carried_out() {
    let l = lab("index", &["sqs", "scheduler", "dynamodb", "kms"]);
    let (status, index) = l.get(ONCE).await;
    assert_eq!(status, 200, "{index}");
    assert_eq!(keys(&index), ts_keys("LabOnceIndex"));
    let kinds = index["kinds"].as_array().unwrap();
    let ids: Vec<&str> = kinds.iter().map(|k| k["id"].as_str().unwrap()).collect();
    assert_eq!(
        ids,
        [
            "rest-service",
            "fire-schedule",
            "expire-visibility",
            "sweep-ttl",
            "cold-start"
        ]
    );
    assert_eq!(keys(&kinds[0]), ts_keys("LabOnceKind"));
    let available: Vec<bool> = kinds.iter().map(|k| k["available"] == true).collect();
    assert_eq!(available, [true, true, true, true, false]);
    assert_eq!(
        kinds[4]["why_not"],
        "Lambda is not served in this run (--services), so there is nothing of it to force."
    );
    assert_eq!(kinds[0]["why_not"], Value::Null);
    assert_eq!(index["history"], json!([]));
    // A kind that cannot be carried out says so in words and does nothing.
    let (status, done) = l.force("cold-start", &json!({"choice": "f"})).await;
    assert_eq!(status, 200, "{done}");
    assert_eq!(done["ok"], false);
    assert!(sent(&done["sentence"]).starts_with("Lambda is not served in this run"));
}

#[tokio::test]
async fn an_unknown_kind_a_missing_choice_and_a_region_that_is_not_aws_s_are_refused() {
    let l = lab("refused", &[]);
    let (status, e) = l.get(&format!("{ONCE}/dance/form")).await;
    assert_eq!((status, e["code"].as_str()), (404, Some("NOT_FOUND")));
    let (status, e) = l.force("dance", &json!({"choice": "x"})).await;
    assert_eq!((status, e["code"].as_str()), (404, Some("NOT_FOUND")));
    let (status, e) = l.force("expire-visibility", &json!({})).await;
    assert_eq!((status, e["code"].as_str()), (400, Some("BAD_REQUEST")));
    assert_eq!(e["message"], "Choose a queue.");
    let (status, e) = l
        .force(
            "expire-visibility",
            &json!({"choice": "q", "region": "not-a-region-9"}),
        )
        .await;
    assert_eq!((status, e["code"].as_str()), (400, Some("UNKNOWN_REGION")));
    let (status, e) = l
        .get(&format!("{ONCE}/rest-service/form?region=moon-1"))
        .await;
    assert_eq!((status, e["code"].as_str()), (400, Some("UNKNOWN_REGION")));
    // A refusal of a request that is not one is not an attempt: nothing is kept.
    let (_, index) = l.get(ONCE).await;
    assert_eq!(index["history"], json!([]));
}

#[tokio::test]
async fn the_guide_teaches_each_kind_once_in_the_order_of_the_cards() {
    let l = lab("guide", &[]);
    let (status, guide) = l.get(&format!("{ONCE}/guide")).await;
    assert_eq!(status, 200, "{guide}");
    assert_eq!(keys(&guide), ts_keys("LabOnceGuide"));
    let kinds = guide["kinds"].as_array().unwrap();
    assert_eq!(keys(&kinds[0]), ts_keys("LabOnceTeach"));
    assert_eq!(keys(&kinds[2]["settings"][0]), ts_keys("LabOnceSetting"));
    let taught: Vec<&str> = kinds.iter().map(|k| k["kind"].as_str().unwrap()).collect();
    let (_, index) = l.get(ONCE).await;
    let ids: Vec<&str> = index["kinds"]
        .as_array()
        .unwrap()
        .iter()
        .map(|k| k["id"].as_str().unwrap())
        .collect();
    assert_eq!(taught, ids);
}

#[tokio::test]
async fn the_rest_form_says_which_services_run_without_calling_any() {
    let l = lab("rest-form", &[]);
    l.app(
        "us-east-1",
        "sqs",
        "CreateQueue",
        &json!({"QueueName": "q"}),
    )
    .await;
    let before = l.live().len();
    let (status, form) = l.get(&format!("{ONCE}/rest-service/form")).await;
    assert_eq!(status, 200, "{form}");
    assert_eq!(keys(&form), ts_keys("LabOnceForm"));
    assert_eq!(keys(&form["choices"][0]), ts_keys("LabOnceChoice"));
    assert_eq!(keys(&form["option"]), ts_keys("LabOnceOption"));
    let state = |name: &str| {
        form["choices"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["value"] == name)
            .map(|c| (c["state"].clone(), c["detail"].clone()))
            .unwrap_or_else(|| panic!("{name} is not offered: {form}"))
    };
    assert_eq!(state("sqs").0, "running");
    assert_eq!(
        state("kms"),
        (
            json!("resting"),
            json!("Not opened in us-east-1 in this run.")
        )
    );
    assert_eq!(form["choices"][0]["value"], "sqs", "the running ones first");
    assert_eq!(l.live().len(), before, "drawing the list called nothing");
    assert!(
        form["preview"]
            .as_str()
            .unwrap()
            .starts_with("Close SQS in us-east-1 now")
    );
    // The same form for another region: nothing runs there.
    let (_, ireland) = l
        .get(&format!(
            "{ONCE}/rest-service/form?region=eu-west-1&choice=sqs"
        ))
        .await;
    assert_eq!(ireland["region"], "eu-west-1");
    assert!(
        ireland["choices"]
            .as_array()
            .unwrap()
            .iter()
            .all(|c| c["state"] == "resting")
    );
    assert!(
        ireland["preview"]
            .as_str()
            .unwrap()
            .starts_with("SQS is already resting in eu-west-1")
    );
}

#[tokio::test]
async fn a_rested_service_answers_its_next_call_keeps_its_data_and_is_shown_as_resting() {
    let l = lab("rest-act", &[]);
    l.app(
        "us-east-1",
        "sqs",
        "CreateQueue",
        &json!({"QueueName": "kept"}),
    )
    .await;
    assert_eq!(l.runs("sqs", "us-east-1"), Some(true));

    let (status, done) = l.force("rest-service", &json!({"choice": "sqs"})).await;
    assert_eq!(status, 200, "{done}");
    assert_eq!(keys(&done), ts_keys("LabOnceDone"));
    assert_eq!(done["ok"], true, "{done}");
    assert!(sent(&done["sentence"]).starts_with(
        "Rested SQS in us-east-1: it closed as it does after 5 minutes without a call"
    ));
    assert_eq!(done["link"], "/live?console=shown&service=sqs");
    assert_eq!(l.runs("sqs", "us-east-1"), Some(false));
    // Home and the Resources index say it rests, not that it runs because it was called a moment ago.
    let (_, index) = l.get("/api/v1/resources?counts=awake").await;
    let sqs = index["services"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["name"] == "sqs")
        .unwrap();
    assert_eq!(sqs["asleep"], true, "{sqs}");

    // Its next call opens it again, with its data.
    let listed = l.app("us-east-1", "sqs", "ListQueues", &json!({})).await;
    assert_eq!(
        listed["QueueUrls"][0],
        "http://127.0.0.1:4566/000000000000/kept"
    );
    assert_eq!(l.runs("sqs", "us-east-1"), Some(true));
    let (_, index) = l.get("/api/v1/resources?counts=awake").await;
    let sqs = index["services"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["name"] == "sqs")
        .unwrap();
    assert_eq!(sqs["asleep"], false, "a call after the rest woke it");

    // Resting what rests does nothing, and says so.
    l.force("rest-service", &json!({"choice": "sqs"})).await;
    let (_, again) = l.force("rest-service", &json!({"choice": "sqs"})).await;
    assert_eq!(again["ok"], false);
    assert!(
        sent(&again["sentence"]).starts_with(
            "SQS is already resting in us-east-1: it holds no memory and no open files."
        )
    );
    // Every attempt is kept, newest first.
    let (_, index) = l.get(ONCE).await;
    let history = index["history"].as_array().unwrap();
    assert_eq!(history.len(), 3);
    assert_eq!(keys(&history[0]), ts_keys("LabOnce"));
    assert_eq!(
        (history[0]["ok"].clone(), history[1]["ok"].clone()),
        (json!(false), json!(true))
    );
    assert_eq!(history[0]["kind"], "rest-service");
    assert_eq!(history[0]["subject"], "sqs");
    assert_eq!(history[0]["region"], "us-east-1");
}

#[tokio::test]
async fn the_wake_is_timed_when_asked_and_the_calls_are_on_live_as_the_consoles() {
    let l = lab("rest-time", &[]);
    l.app(
        "us-east-1",
        "sqs",
        "CreateQueue",
        &json!({"QueueName": "q"}),
    )
    .await;
    let (_, done) = l
        .force("rest-service", &json!({"choice": "sqs", "time_wake": true}))
        .await;
    assert_eq!(done["ok"], true, "{done}");
    let said = sent(&done["sentence"]);
    assert!(
        said.contains("The first call after it (ListQueues) took "),
        "{said}"
    );
    assert!(
        said.contains(", which included opening the service; the same call again took "),
        "{said}"
    );
    let live = l.live();
    let timed = live
        .iter()
        .filter(|c| c.as_str() == "sqs ListQueues")
        .count();
    assert_eq!(timed, 2, "{live:?}");
}

#[tokio::test]
async fn a_region_is_rested_alone() {
    let l = lab("rest-region", &[]);
    for region in ["us-east-1", "eu-west-1"] {
        l.app(region, "sqs", "CreateQueue", &json!({"QueueName": "q"}))
            .await;
    }
    // By the header, as the page's region switch sends it.
    let (status, done) = support::json(
        &l.app,
        write(
            &format!("{ONCE}/rest-service"),
            &json!({"choice": "sqs"}),
            Some("eu-west-1"),
        ),
    )
    .await;
    assert_eq!(status, 200, "{done}");
    assert_eq!(done["ok"], true, "{done}");
    assert!(sent(&done["sentence"]).starts_with("Rested SQS in eu-west-1"));
    assert_eq!(l.runs("sqs", "eu-west-1"), Some(false));
    assert_eq!(
        l.runs("sqs", "us-east-1"),
        Some(true),
        "the other region keeps running"
    );
    // By the body.
    let (_, done) = l
        .force(
            "rest-service",
            &json!({"choice": "sqs", "region": "us-east-1"}),
        )
        .await;
    assert!(sent(&done["sentence"]).starts_with("Rested SQS in us-east-1"));
    assert_eq!(l.runs("sqs", "us-east-1"), Some(false));
    let (_, index) = l.get(ONCE).await;
    let regions: Vec<&str> = index["history"]
        .as_array()
        .unwrap()
        .iter()
        .map(|h| h["region"].as_str().unwrap())
        .collect();
    assert_eq!(regions, ["us-east-1", "eu-west-1"]);
}

#[tokio::test]
async fn the_history_keeps_two_hundred_and_is_cleared_on_request() {
    let l = lab("history", &[]);
    for _ in 0..205 {
        l.state
            .once
            .add("rest-service", "x", true, "sqs", "us-east-1");
    }
    let (_, index) = l.get(ONCE).await;
    let history = index["history"].as_array().unwrap();
    assert_eq!(history.len(), 200);
    assert_eq!(history[0]["id"], 205, "newest first");
    assert_eq!(history[199]["id"], 6, "the five oldest are gone");
    let (status, cleared) = support::json(
        &l.app,
        write(&format!("{ONCE}/history/clear"), &json!({}), None),
    )
    .await;
    assert_eq!(status, 200, "{cleared}");
    assert_eq!(cleared["history"], json!([]));
    let (_, index) = l.get(ONCE).await;
    assert_eq!(index["history"], json!([]));
}

#[tokio::test]
async fn a_write_without_the_same_origin_proof_is_refused() {
    let l = lab("proof", &[]);
    let mut req = write(
        &format!("{ONCE}/rest-service"),
        &json!({"choice": "sqs"}),
        None,
    );
    req.headers_mut()
        .insert("origin", "http://evil.example".parse().unwrap());
    let (status, e) = support::json(&l.app, req).await;
    assert_eq!((status, e["code"].as_str()), (403, Some("FORBIDDEN")));
    assert_eq!(l.runs("sqs", "us-east-1"), None, "nothing was done");
}
