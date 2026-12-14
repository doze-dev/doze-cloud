//! A request as the operations read it: the decoded input (`aws_wire::input::In`), with the shorthands CloudFormation's members
//! need (`Tags`, `Parameters`). The gateway turned the Query form into the model's input before a handler sees it.

use aws_model_cloudformation::tables::TABLES;
use aws_wire::input::In;
use aws_wire::service::Call;

use crate::tmpl::params::Given;

/// A decoded request.
#[derive(Debug)]
pub(crate) struct Req<'a> {
    pub(crate) call: &'a Call,
    input: In<'a>,
}

impl<'a> Req<'a> {
    pub(crate) fn new(call: &'a Call) -> Self {
        Self {
            call,
            input: In::of(&TABLES, call),
        }
    }

    /// The decoded input, for a member these shorthands do not cover.
    pub(crate) fn input(&self) -> In<'a> {
        self.input
    }

    /// Whether member `name` was sent (an empty list was).
    pub(crate) fn has(&self, name: &str) -> bool {
        self.input.get(name).is_some()
    }

    pub(crate) fn opt(&self, name: &str) -> Option<&'a str> {
        self.input.opt(name)
    }

    pub(crate) fn s(&self, name: &str) -> &'a str {
        self.input.s(name)
    }

    pub(crate) fn flag(&self, name: &str) -> Option<bool> {
        self.input.flag(name)
    }

    pub(crate) fn int(&self, name: &str) -> Option<i64> {
        self.input.int(name)
    }

    pub(crate) fn strings(&self, name: &str) -> Vec<String> {
        self.input.strings(name)
    }

    /// `Tags` as pairs, in the order given; `None` when not sent.
    pub(crate) fn tags(&self) -> Option<Vec<(String, String)>> {
        self.has("Tags")
            .then(|| self.input.key_values("Tags", "Key", "Value"))
    }

    /// `Parameters` as given.
    pub(crate) fn params(&self) -> Vec<Given> {
        self.input
            .list("Parameters")
            .iter()
            .map(|p| Given {
                key: p.s("ParameterKey").to_owned(),
                value: p.opt("ParameterValue").map(str::to_owned),
                use_previous: p.flag("UsePreviousValue") == Some(true),
            })
            .collect()
    }

    pub(crate) fn account(&self) -> &str {
        &self.call.caller.account_id
    }

    pub(crate) fn region(&self) -> &str {
        &self.call.caller.region
    }
}
