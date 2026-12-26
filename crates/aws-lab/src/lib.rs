//! The Lab's fault engine: the table the gateway asks about each request ([`aws_gateway::Faults`]) and everything it is made of.
//!
//! A rule makes the calls clients send to the doze-cloud port slow, fail the way AWS fails, or drop. The console (`aws-console`) is
//! the only way to make one, and teaches the Lab in its own words (`lab_teach`). Rules live in memory, and a restart clears
//! them. Design: `docs/port/aws/lab.md`; behaviours: `docs/port/behaviours/aws-lab.md`.
//!
//! - [`rule`]: what a rule is and every bound of the Lab, with the typed refusal for going past it.
//! - [`glob`]: the pattern language of a rule's resource list.
//! - [`names`]: the names what a call acts on goes by, which a pattern is tried on.
//! - [`codes`]: the error each service answers each kind of failure with, with where each comes from.
//! - [`listed`]: the errors AWS's model lists for an operation, which a rule that fails with "an error I choose" answers with.
//! - [`table`]: the table: bounded, in memory, with lazy expiry, precedence, and what a rule remembers.
//! - [`words`]: the sentences.

pub mod codes;
pub mod glob;
pub mod listed;
pub mod names;
pub mod record;
pub mod rule;
pub mod table;
#[cfg(test)]
mod testing;
pub mod words;

pub use record::{Ended, EndedWhy, First, Found, Rule};
pub use rule::{
    AddError, Effect, Fail, Field, Kind, LONGEST_CODE, LONGEST_DELAY_MS, LONGEST_NAME,
    LONGEST_PATTERN, LONGEST_RULE, MOST_CALLERS, MOST_ENDED, MOST_KEPT_CALLERS, MOST_OPERATIONS,
    MOST_REGIONS, MOST_RESOURCES, MOST_RULES, MOST_SERVICES, Matcher, NTH, PERCENT, Pattern,
    SHORTEST_RULE, Share, Spec,
};
pub use table::{Clock, LabTable, SystemClock};
