//! SNS: topics, subscriptions and the SMS sandbox's phone numbers.

mod sandbox;
mod subscriptions;
mod topics;

use super::Descriptor;

pub(super) static SNS: Descriptor = Descriptor {
    service: "sns",
    target: "sns",
    kinds: &[
        topics::TOPICS,
        subscriptions::SUBSCRIPTIONS,
        sandbox::SANDBOX,
    ],
};
