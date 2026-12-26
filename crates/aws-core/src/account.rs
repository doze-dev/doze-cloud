//! The account doze-cloud serves when none is configured (`--account`).

/// The account every request is for unless the server is told another (`doze-cloud`'s `account` setting): what a record that
/// does not say its account is for, where no account is configured.
pub const DEFAULT: &str = "000000000000";
