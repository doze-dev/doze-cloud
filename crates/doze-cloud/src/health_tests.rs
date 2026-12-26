#![allow(clippy::unwrap_used)]

use super::*;
use doze_module::health::Level;
use doze_module::proto::msg::health::{MAX_DETAIL, MAX_TITLE, id_ok};

const WHY: &str = "there is no trusted root (the OS trust store is empty or unreadable, and no --ca-file is given)";

#[test]
fn tls_that_built_is_no_condition() {
    assert_eq!(condition(None), None);
}

#[test]
fn tls_that_failed_is_one_bad_condition_with_its_cause_and_a_restart() {
    let c = condition(Some(WHY)).unwrap();
    assert_eq!(c.id, OUTBOUND_TLS);
    assert_eq!(c.level, Some(Level::Bad));
    assert_eq!(c.title, "Calls out over https fail");
    assert!(
        c.detail.starts_with(
            "SNS https subscriptions, API destinations, API Gateway HTTP integrations, JWT key fetches and the SES relay fail \
             until doze-cloud restarts"
        ),
        "{}",
        c.detail
    );
    assert!(
        c.detail.ends_with(&format!("The cause: {WHY}")),
        "{}",
        c.detail
    );
    assert_eq!(c.fix, Some(Fix::Restart));
    assert_eq!(c.doc.as_deref(), Some(DOC));
}

#[test]
fn the_words_fit_the_hosts_limits() {
    let c = condition(Some(WHY)).unwrap();
    assert!(id_ok(&c.id));
    assert!(c.title.chars().count() <= MAX_TITLE);
    assert!(c.detail.chars().count() <= MAX_DETAIL, "{}", c.detail.len());
    // The words before the cause fit on their own, so a long cause is what the host cuts.
    let long = "x".repeat(2 * MAX_DETAIL);
    let cut = condition(Some(&long)).unwrap();
    assert!(cut.detail.find("The cause: ").unwrap() < MAX_DETAIL);
}

/// Every pair of what was said and what is wanted, and the one change (or none) each gives.
#[test]
fn said_state_table() {
    let a = condition(Some(WHY));
    let b = condition(Some("another cause"));
    let cases: [(Option<Condition>, Option<Condition>, Option<Change>); 7] = [
        (None, None, None),
        (None, a.clone(), Some(Change::Raise(a.clone().unwrap()))),
        (a.clone(), a.clone(), None),
        (
            a.clone(),
            b.clone(),
            Some(Change::Raise(b.clone().unwrap())),
        ),
        (a.clone(), None, Some(Change::Clear)),
        (
            b.clone(),
            a.clone(),
            Some(Change::Raise(a.clone().unwrap())),
        ),
        (b.clone(), None, Some(Change::Clear)),
    ];
    for (was, wanted, change) in cases {
        let mut said = Said::default();
        said.next(was.clone());
        assert_eq!(said.next(wanted.clone()), change, "{was:?} -> {wanted:?}");
    }
}

#[test]
fn the_same_condition_twice_is_one_raise_and_a_clear_after_it_is_one_clear() {
    let a = condition(Some(WHY));
    let mut said = Said::default();
    let changes: Vec<Change> = [a.clone(), a.clone(), None, None, a.clone(), a.clone()]
        .into_iter()
        .filter_map(|w| said.next(w))
        .collect();
    let raise = Change::Raise(a.unwrap());
    assert_eq!(changes, [raise.clone(), Change::Clear, raise]);
}

/// Run by hand (no channel from doze), nothing is started.
#[tokio::test(flavor = "current_thread")]
async fn without_a_channel_nothing_is_started() {
    let tasks = Tasks::new();
    report(Reporter::none(), &tasks);
    assert!(tasks.is_empty());
}
