//! Message move tasks report what they moved.

use super::*;

fn arn(w: &mut World, url: &str) -> String {
    w.ok(
        Operation::GetQueueAttributes,
        &json!({"QueueUrl": url, "AttributeNames": ["QueueArn"]}),
    )["Attributes"]["QueueArn"]
        .as_str()
        .unwrap()
        .to_owned()
}

#[test]
fn a_finished_task_counts_what_it_moved() {
    let mut w = World::new();
    let dlq = w.queue("dlq");
    let dlq_arn = arn(&mut w, &dlq);
    let src = w.ok(
        Operation::CreateQueue,
        &json!({"QueueName": "src", "Attributes": {"RedrivePolicy": format!("{{\"deadLetterTargetArn\":\"{dlq_arn}\",\"maxReceiveCount\":\"1\"}}")}}),
    )["QueueUrl"]
        .as_str()
        .unwrap()
        .to_owned();
    let src_arn = arn(&mut w, &src);
    w.ok(
        Operation::SendMessage,
        &json!({"QueueUrl": dlq, "MessageBody": "poison"}),
    );
    w.ok(
        Operation::StartMessageMoveTask,
        &json!({"SourceArn": dlq_arn, "DestinationArn": src_arn}),
    );
    let listed = w.ok(
        Operation::ListMessageMoveTasks,
        &json!({"SourceArn": dlq_arn}),
    );
    let task = &listed["Results"][0];
    // Recorded 2026-11-15: 1 moved, at once. (The 2026-11-09 recording showed 0: AWS's counter catching up.)
    assert_eq!(
        (
            task["Status"].as_str(),
            task["ApproximateNumberOfMessagesMoved"].as_i64()
        ),
        (Some("COMPLETED"), Some(1))
    );
}

/// A source queue whose dead-letter queue is `dlq`, and the dead-letter queue's ARN.
fn dead_letters(w: &mut World, dlq: &str) -> (String, String) {
    let dlq_arn = arn(w, dlq);
    let src = w.ok(
        Operation::CreateQueue,
        &json!({"QueueName": "src", "Attributes": {"RedrivePolicy": format!("{{\"deadLetterTargetArn\":\"{dlq_arn}\",\"maxReceiveCount\":\"1\"}}")}}),
    )["QueueUrl"]
        .as_str()
        .unwrap()
        .to_owned();
    (src, dlq_arn)
}

fn last_task(w: &mut World, dlq_arn: &str) -> serde_json::Value {
    w.ok(
        Operation::ListMessageMoveTasks,
        &json!({"SourceArn": dlq_arn}),
    )["Results"][0]
        .clone()
}

/// Model `ListMessageMoveTasksResultEntry.FailureReason`: "only included if the task status is FAILED"; the value is the one
/// the SQS Developer Guide names for a message that was sent straight to the dead-letter queue.
#[test]
fn a_message_sent_straight_to_the_dead_letter_queue_fails_the_task() {
    let mut w = World::new();
    let dlq = w.queue("dlq");
    let (_src, dlq_arn) = dead_letters(&mut w, &dlq);
    w.ok(
        Operation::SendMessage,
        &json!({"QueueUrl": dlq, "MessageBody": "sent by hand"}),
    );
    w.ok(
        Operation::StartMessageMoveTask,
        &json!({"SourceArn": dlq_arn}),
    );
    let task = last_task(&mut w, &dlq_arn);
    assert_eq!(task["Status"], "FAILED");
    assert_eq!(task["FailureReason"], "CouldNotDetermineMessageSource");
    assert_eq!(task["ApproximateNumberOfMessagesMoved"], 0);
    assert_eq!(task["ApproximateNumberOfMessagesToMove"], 1);
    assert!(
        task.get("TaskHandle").is_none(),
        "only a running task has one"
    );
    // The message is still where it was, and a failed task no longer blocks the next.
    let attrs = w.ok(
        Operation::GetQueueAttributes,
        &json!({"QueueUrl": dlq, "AttributeNames": ["ApproximateNumberOfMessages"]}),
    );
    assert_eq!(attrs["Attributes"]["ApproximateNumberOfMessages"], "1");
    w.ok(
        Operation::StartMessageMoveTask,
        &json!({"SourceArn": dlq_arn}),
    );
}

#[test]
fn a_task_with_a_destination_does_not_need_a_source_and_other_states_name_no_reason() {
    let mut w = World::new();
    let dlq = w.queue("dlq");
    let (src, dlq_arn) = dead_letters(&mut w, &dlq);
    let src_arn = arn(&mut w, &src);
    w.ok(
        Operation::SendMessage,
        &json!({"QueueUrl": dlq, "MessageBody": "sent by hand"}),
    );
    w.ok(
        Operation::StartMessageMoveTask,
        &json!({"SourceArn": dlq_arn, "DestinationArn": src_arn}),
    );
    let task = last_task(&mut w, &dlq_arn);
    assert_eq!(task["Status"], "COMPLETED");
    assert!(task.get("FailureReason").is_none());
    assert_eq!(task["ApproximateNumberOfMessagesMoved"], 1);
}

#[test]
fn messages_before_the_sourceless_one_still_move() {
    let mut w = World::new();
    let dlq = w.queue("dlq");
    let (src, dlq_arn) = dead_letters(&mut w, &dlq);
    // One dead-lettered the real way (it carries its source), then one sent by hand.
    w.ok(
        Operation::SendMessage,
        &json!({"QueueUrl": src, "MessageBody": "poison"}),
    );
    w.ok(Operation::ReceiveMessage, &json!({"QueueUrl": src}));
    w.clock.advance(31_000);
    w.ok(Operation::ReceiveMessage, &json!({"QueueUrl": src}));
    w.ok(
        Operation::SendMessage,
        &json!({"QueueUrl": dlq, "MessageBody": "by hand"}),
    );
    w.ok(
        Operation::StartMessageMoveTask,
        &json!({"SourceArn": dlq_arn}),
    );
    w.clock.advance(1_000);
    let task = last_task(&mut w, &dlq_arn);
    assert_eq!(task["Status"], "FAILED");
    assert_eq!(task["ApproximateNumberOfMessagesMoved"], 1);
    assert_eq!(task["ApproximateNumberOfMessagesToMove"], 2);
}

const DAY: i64 = 86_400_000;

/// A queue that keeps four days whose dead-letter queue keeps fourteen, with one message that was received once and may be
/// received no more: (source, dead-letter queue, its ARN).
fn poisoned(w: &mut World, suffix: &str) -> (String, String, String) {
    let mut dead = json!({"MessageRetentionPeriod": "1209600"});
    let mut live = json!({"MessageRetentionPeriod": "345600"});
    if suffix == ".fifo" {
        dead["FifoQueue"] = json!("true");
        live["FifoQueue"] = json!("true");
    }
    let make = |w: &mut World, name: &str, attributes: &serde_json::Value| {
        w.ok(
            Operation::CreateQueue,
            &json!({"QueueName": format!("{name}{suffix}"), "Attributes": attributes}),
        )["QueueUrl"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    let dlq = make(w, "dlq", &dead);
    let dlq_arn = arn(w, &dlq);
    live["RedrivePolicy"] = json!(format!(
        "{{\"deadLetterTargetArn\":\"{dlq_arn}\",\"maxReceiveCount\":\"1\"}}"
    ));
    let src = make(w, "src", &live);
    let mut send = json!({"QueueUrl": src, "MessageBody": "poison"});
    if suffix == ".fifo" {
        send["MessageGroupId"] = json!("g");
        send["MessageDeduplicationId"] = json!("d");
    }
    w.ok(Operation::SendMessage, &send);
    w.ok(Operation::ReceiveMessage, &json!({"QueueUrl": src}));
    (src, dlq, dlq_arn)
}

fn received(w: &mut World, url: &str) -> Vec<serde_json::Value> {
    w.ok(
        Operation::ReceiveMessage,
        &json!({"QueueUrl": url, "MessageSystemAttributeNames": ["All"]}),
    )["Messages"]
        .as_array()
        .cloned()
        .unwrap_or_default()
}

/// SQS Developer Guide, "Dead-letter queue redrive": "The redrive task resets the retention period. All redriven messages are
/// considered new messages with a new messageID and enqueueTime". Before: the message kept its send time, so a queue that keeps
/// less than its dead-letter queue deleted it on arrival, and the task still said it had moved.
#[test]
fn a_redriven_message_is_a_new_one_to_the_queue_it_returns_to() {
    let mut w = World::new();
    let (src, dlq, dlq_arn) = poisoned(&mut w, "");
    w.clock.advance(31_000);
    assert!(received(&mut w, &src).is_empty(), "it is dead-lettered");
    let id = w.core.queues["dlq"].messages.first().unwrap().id.clone();
    w.clock.advance(5 * DAY);
    let moved_at = doze_runtime::Clock::now_ms(&*w.clock);
    w.ok(
        Operation::StartMessageMoveTask,
        &json!({"SourceArn": dlq_arn}),
    );
    let got = received(&mut w, &src);
    assert_eq!(got.len(), 1, "older than the source keeps, and there");
    assert_eq!(got[0]["Body"], "poison");
    assert_ne!(got[0]["MessageId"], id);
    assert_eq!(got[0]["Attributes"]["SentTimestamp"], moved_at.to_string());
    assert!(received(&mut w, &dlq).is_empty());
}

/// SQS Developer Guide, "Dead-letter queues": "For standard queues, the expiration of a message is always based on its original
/// enqueue timestamp. ... For FIFO queues, the enqueue timestamp resets when the message is moved to a dead-letter queue."
#[test]
fn only_a_fifo_dead_letter_starts_its_retention_again() {
    for (suffix, there) in [(".fifo", 1), ("", 0)] {
        let mut w = World::new();
        let (src, dlq, _) = poisoned(&mut w, suffix);
        w.clock.advance(3 * DAY);
        received(&mut w, &src);
        w.clock.advance(12 * DAY);
        assert_eq!(received(&mut w, &dlq).len(), there, "{suffix:?}");
    }
}

/// Before: the message forgot the queue it came from before that queue was looked for, so no later redrive could return it.
#[test]
fn a_message_whose_queue_is_gone_stays_as_it_was_and_the_task_fails() {
    let mut w = World::new();
    let (src, _, dlq_arn) = poisoned(&mut w, "");
    // Another queue keeps `dlq` a dead-letter queue when the source goes.
    w.ok(
        Operation::CreateQueue,
        &json!({"QueueName": "other", "Attributes": {"RedrivePolicy": format!("{{\"deadLetterTargetArn\":\"{dlq_arn}\",\"maxReceiveCount\":\"1\"}}")}}),
    );
    w.clock.advance(31_000);
    received(&mut w, &src);
    w.ok(Operation::DeleteQueue, &json!({"QueueUrl": src}));
    w.clock.advance(61_000);
    w.ok(
        Operation::StartMessageMoveTask,
        &json!({"SourceArn": dlq_arn}),
    );
    let task = last_task(&mut w, &dlq_arn);
    assert_eq!(task["Status"], "FAILED");
    assert_eq!(task["ApproximateNumberOfMessagesMoved"], 0);

    let src = w.queue("src");
    w.clock.advance(1_000);
    w.ok(
        Operation::StartMessageMoveTask,
        &json!({"SourceArn": dlq_arn}),
    );
    assert_eq!(last_task(&mut w, &dlq_arn)["Status"], "COMPLETED");
    assert_eq!(received(&mut w, &src).len(), 1);
}

/// The model: `ResourceNotFoundException`, "One or more specified resources don't exist." Before: the task was started, and failed.
#[test]
fn a_task_to_a_queue_that_is_not_there_is_refused() {
    let mut w = World::new();
    let (src, _, dlq_arn) = poisoned(&mut w, "");
    w.clock.advance(31_000);
    received(&mut w, &src);
    let (status, code, said) = w.err(
        Operation::StartMessageMoveTask,
        &json!({"SourceArn": dlq_arn, "DestinationArn": dlq_arn.replace("dlq", "nowhere")}),
    );
    assert_eq!((status, code.as_str()), (404, "ResourceNotFoundException"));
    assert!(said.contains("DestinationArn"), "{said}");
    let tasks = w.ok(
        Operation::ListMessageMoveTasks,
        &json!({"SourceArn": dlq_arn}),
    );
    assert!(tasks.get("Results").is_none(), "{tasks}");
}
