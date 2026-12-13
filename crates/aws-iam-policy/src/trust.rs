//! Whether a role's trust policy lets an AWS service assume it. A trust policy is the role's resource policy: the service's request
//! is `sts:AssumeRole` by its service principal, evaluated as any request against a resource policy (IAM's
//! reference_policies_evaluation-logic): an explicit `Deny` ends it, and otherwise a statement must `Allow` the action (or match
//! its `NotAction`) for a `Principal` that covers the service, with every condition met.
//!
//! A service assuming a role for a resource tells STS whose resource it is: AWS supplies `aws:SourceAccount` and `aws:SourceArn`
//! (and the organization keys), which a trust policy often names in a condition (the confused-deputy guard). The account is
//! supplied here, and the resource when the caller knows it. A condition of an `Allow` on a source key the caller cannot supply
//! is passed over: a role is not refused locally for a fact this emulator does not have.

use crate::document::{Document, Effect};
use crate::eval::{Context, Policies, Request, Subject, Verdict, evaluate};

/// The keys AWS supplies when a service assumes a role for a resource.
const SOURCE_KEYS: &[&str] = &[
    "aws:SourceAccount",
    "aws:SourceArn",
    "aws:SourceOrgID",
    "aws:SourceOrgPaths",
];

/// The service asking to assume a role.
#[derive(Clone, Copy, Debug)]
pub struct Assumer<'a> {
    /// The service principals that name it: the global one (`states.amazonaws.com`), and a regional one
    /// (`states.eu-west-1.amazonaws.com`) where AWS accepts that too.
    pub principals: &'a [&'a str],
    /// The account the resource is in (`aws:SourceAccount`); empty when not known.
    pub account: &'a str,
    /// The resource the service acts for (`aws:SourceArn`), when known.
    pub source_arn: Option<&'a str>,
}

/// Whether the trust policy `document` lets `who` assume the role. The document is JSON, or the URL-encoded text IAM answers a wire
/// client with; one that does not parse trusts nobody.
#[must_use]
pub fn trusts(document: &str, who: &Assumer<'_>) -> bool {
    let decoded = aws_core::uri::decode_str(document)
        .map_or_else(|| document.to_owned(), std::borrow::Cow::into_owned);
    let Some(Ok(mut doc)) = crate::parse(&decoded) else {
        return false;
    };
    let mut context = Context::new();
    if !who.account.is_empty() {
        context.set("aws:SourceAccount", who.account);
    }
    if let Some(arn) = who.source_arn {
        context.set("aws:SourceArn", arn);
    }
    for statement in &mut doc.statements {
        if statement.effect == Effect::Allow {
            statement.conditions.retain(|c| {
                context.get(&c.key).is_some()
                    || !SOURCE_KEYS.iter().any(|k| k.eq_ignore_ascii_case(&c.key))
            });
        }
    }
    who.principals
        .iter()
        .any(|principal| allows(&doc, principal, &context))
}

/// Whether `doc` allows `principal` to assume the role.
fn allows(doc: &Document, principal: &str, context: &Context) -> bool {
    let subject = Subject {
        arns: Vec::new(),
        account: String::new(),
        service: Some(principal.to_owned()),
    };
    let docs = [doc];
    let policies = Policies {
        resource: Some(docs.as_slice()),
        ..Policies::default()
    };
    let request = Request {
        action: "sts:AssumeRole",
        resource: "*",
        context,
        subject: &subject,
    };
    evaluate(&policies, &request).verdict == Verdict::Allow
}

#[cfg(test)]
mod tests {
    use super::*;

    const LAMBDA: &[&str] = &["lambda.amazonaws.com"];

    fn by(principals: &'static [&'static str]) -> Assumer<'static> {
        Assumer {
            principals,
            account: "111122223333",
            source_arn: None,
        }
    }

    fn doc(statements: &str) -> String {
        format!(r#"{{"Version":"2012-10-17","Statement":[{statements}]}}"#)
    }

    #[test]
    fn an_allow_naming_the_service_and_the_action_trusts_it() {
        let d = doc(
            r#"{"Effect":"Allow","Principal":{"Service":"lambda.amazonaws.com"},"Action":"sts:AssumeRole"}"#,
        );
        assert!(trusts(&d, &by(LAMBDA)));
        assert!(!trusts(&d, &by(&["ec2.amazonaws.com"])));
        assert!(trusts(
            &aws_core::uri::encode(d.as_bytes(), false),
            &by(LAMBDA)
        ));
        // One statement, not a list; a list of services; anyone.
        assert!(trusts(
            r#"{"Statement":{"Effect":"Allow","Principal":{"Service":["sns.amazonaws.com","lambda.amazonaws.com"]},"Action":"sts:AssumeRole"}}"#,
            &by(LAMBDA)
        ));
        assert!(trusts(
            &doc(r#"{"Effect":"Allow","Principal":"*","Action":"sts:AssumeRole"}"#),
            &by(LAMBDA)
        ));
        assert!(trusts(
            &doc(r#"{"Effect":"Allow","Principal":{"AWS":"*"},"Action":"sts:*"}"#),
            &by(LAMBDA)
        ));
        assert!(!trusts("not json", &by(LAMBDA)));
        assert!(!trusts("{}", &by(LAMBDA)));
    }

    #[test]
    fn a_deny_another_action_or_an_account_principal_trusts_nobody() {
        let allow = r#"{"Effect":"Allow","Principal":{"Service":"lambda.amazonaws.com"},"Action":"sts:AssumeRole"}"#;
        let deny = r#"{"Effect":"Deny","Principal":{"Service":"lambda.amazonaws.com"},"Action":"sts:AssumeRole"}"#;
        assert!(!trusts(&doc(&format!("{allow},{deny}")), &by(LAMBDA)));
        assert!(!trusts(
            &doc(
                r#"{"Effect":"Allow","Principal":{"Service":"lambda.amazonaws.com"},"Action":"sts:TagSession"}"#
            ),
            &by(LAMBDA)
        ));
        assert!(!trusts(
            &doc(
                r#"{"Effect":"Allow","Principal":{"Service":"lambda.amazonaws.com"},"NotAction":"sts:AssumeRole"}"#
            ),
            &by(LAMBDA)
        ));
        assert!(trusts(
            &doc(
                r#"{"Effect":"Allow","Principal":{"Service":"lambda.amazonaws.com"},"NotAction":"sts:TagSession"}"#
            ),
            &by(LAMBDA)
        ));
        assert!(!trusts(
            &doc(
                r#"{"Effect":"Allow","Principal":{"AWS":"arn:aws:iam::111122223333:root"},"Action":"sts:AssumeRole"}"#
            ),
            &by(LAMBDA)
        ));
    }

    #[test]
    fn a_regional_principal_counts_where_the_service_names_it() {
        let d = doc(
            r#"{"Effect":"Allow","Principal":{"Service":"states.eu-west-1.amazonaws.com"},"Action":"sts:AssumeRole"}"#,
        );
        assert!(trusts(
            &d,
            &by(&["states.amazonaws.com", "states.eu-west-1.amazonaws.com"])
        ));
        assert!(!trusts(
            &d,
            &by(&["states.amazonaws.com", "states.us-east-1.amazonaws.com"])
        ));
    }

    #[test]
    fn source_conditions_are_met_or_given_the_benefit_of_the_doubt() {
        let on = |key: &str, value: &str| {
            doc(&format!(
                r#"{{"Effect":"Allow","Principal":{{"Service":"lambda.amazonaws.com"}},"Action":"sts:AssumeRole","Condition":{{"StringEquals":{{"{key}":"{value}"}}}}}}"#
            ))
        };
        assert!(trusts(
            &on("aws:SourceAccount", "111122223333"),
            &by(LAMBDA)
        ));
        assert!(!trusts(
            &on("aws:SourceAccount", "444455556666"),
            &by(LAMBDA)
        ));
        // The resource is not known to the caller: AWS would supply it, so the role is not refused for it.
        assert!(trusts(
            &on(
                "aws:SourceArn",
                "arn:aws:lambda:us-east-1:111122223333:function:f"
            ),
            &by(LAMBDA)
        ));
        let known = Assumer {
            source_arn: Some("arn:aws:lambda:us-east-1:111122223333:function:g"),
            ..by(LAMBDA)
        };
        assert!(!trusts(
            &on(
                "aws:SourceArn",
                "arn:aws:lambda:us-east-1:111122223333:function:f"
            ),
            &known
        ));
        // A Deny on an unknown resource denies nothing, and allows nothing either.
        assert!(!trusts(
            &doc(
                r#"{"Effect":"Deny","Principal":{"Service":"lambda.amazonaws.com"},"Action":"sts:AssumeRole","Condition":{"StringEquals":{"aws:SourceArn":"x"}}}"#
            ),
            &by(LAMBDA)
        ));
        // A key no service supplies is not met.
        assert!(!trusts(&on("sts:ExternalId", "x"), &by(LAMBDA)));
    }
}
