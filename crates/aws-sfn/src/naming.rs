//! What Step Functions takes as a name, and its refusal of one it does not (`Invalid Name: '<name>'`, recorded).

use aws_wire::ApiError;

/// Whether `name` is a name Step Functions accepts: 1 to 80 characters, none of whitespace, `< > { } [ ] ? *`, `" # % \ ^ | ~ `
/// $ & , ; : /`, or control characters.
pub(crate) fn valid_name(name: &str) -> bool {
    let count = name.chars().count();
    (1..=80).contains(&count)
        && !name.chars().any(|c| {
            c.is_whitespace()
                || c.is_control()
                || "<>{}[]?*\"#%\\^|~`$&,;:/".contains(c)
                || ('\u{7f}'..='\u{9f}').contains(&c)
        })
}

/// `InvalidName`, worded as recorded.
pub(crate) fn invalid_name(name: &str) -> ApiError {
    ApiError::modeled("InvalidName", format!("Invalid Name: '{name}'"))
}
