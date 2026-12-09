//! The SMS sandbox: the destination numbers an account has added and verified, and its origination numbers.
//!
//! On AWS a new account is in the SMS sandbox and may text only numbers it has verified: `CreateSMSSandboxPhoneNumber` texts the number
//! a one-time password, and `VerifySMSSandboxPhoneNumber` checks it. No SMS is sent locally (decision D1), so the password is written
//! to doze-aws's log and served at `GET /_doze/sns/DozeSmsSandbox?Region=<region>` (doze only, not AWS), where a test or a person
//! reads it and verifies the number as the phone's owner would. `GetSMSSandboxAccountStatus` says the account is in the sandbox, as a
//! new AWS account is; publishing a text is not held to verified numbers, since nothing is sent.
//!
//! AWS's limits (memory, from the developer guide): ten numbers in the sandbox, and a six-digit password. The words of the refusals
//! are doze's (memory: not recorded). There are no origination numbers locally: `ListOriginationNumbers` lists none.

use aws_wire::ApiError;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::core::Core;
use crate::req::{Req, invalid};

/// The most numbers an account may have in the sandbox (memory: the developer guide's ten).
const MOST: usize = 10;

/// A number in the sandbox. Its key is the number.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct Number {
    pub(crate) otp: String,
    pub(crate) verified: bool,
    pub(crate) language: String,
    pub(crate) created_ms: i64,
}

fn not_found(number: &str) -> ApiError {
    ApiError::modeled(
        "ResourceNotFoundException",
        format!("The phone number {number} is not in the SMS sandbox."),
    )
}

/// A six-digit password.
fn new_otp() -> Result<String, ApiError> {
    let n = aws_seal::random_below(1_000_000).ok_or_else(|| ApiError::internal("no randomness"))?;
    Ok(format!("{n:06}"))
}

impl Core {
    /// `CreateSMSSandboxPhoneNumber`: the number is added as pending and given a new password, written to the log. Adding a pending
    /// number again sends a new password.
    pub(crate) fn create_sandbox_number(&mut self, r: &Req<'_>) -> Result<Value, ApiError> {
        let number = r.s("PhoneNumber");
        if !crate::sms::is_phone_number(number) {
            return Err(invalid("PhoneNumber"));
        }
        if self.sandbox.get(number).is_some_and(|n| n.verified) {
            return Err(ApiError::modeled(
                "UserErrorException",
                format!("The phone number {number} is already verified."),
            ));
        }
        if self.sandbox.get(number).is_none() && self.sandbox.iter().count() >= MOST {
            return Err(ApiError::modeled(
                "UserErrorException",
                format!("The SMS sandbox holds at most {MOST} phone numbers."),
            ));
        }
        let otp = new_otp()?;
        tracing::info!(
            "sns: no SMS is sent; the one-time password for {number} in the SMS sandbox is {otp} (also at /_doze/sns/DozeSmsSandbox)"
        );
        self.sandbox.insert(
            number.to_owned(),
            Number {
                otp,
                verified: false,
                language: r.opt("LanguageCode").unwrap_or("en-US").to_owned(),
                created_ms: self.now_ms(),
            },
        );
        Ok(Value::Null)
    }

    /// `VerifySMSSandboxPhoneNumber`.
    pub(crate) fn verify_sandbox_number(&mut self, r: &Req<'_>) -> Result<Value, ApiError> {
        let number = r.s("PhoneNumber");
        let n = self
            .sandbox
            .get_mut(number)
            .ok_or_else(|| not_found(number))?;
        if !n.verified && n.otp != r.s("OneTimePassword") {
            return Err(ApiError::modeled(
                "VerificationException",
                "Invalid one-time password.",
            ));
        }
        n.verified = true;
        Ok(Value::Null)
    }

    /// `DeleteSMSSandboxPhoneNumber`.
    pub(crate) fn delete_sandbox_number(&mut self, r: &Req<'_>) -> Result<Value, ApiError> {
        let number = r.s("PhoneNumber");
        self.sandbox
            .remove(number)
            .ok_or_else(|| not_found(number))?;
        Ok(Value::Null)
    }

    /// `ListSMSSandboxPhoneNumbers`, in the order of the numbers.
    pub(crate) fn list_sandbox_numbers(&self, r: &Req<'_>) -> Result<Value, ApiError> {
        let all: Vec<Value> = self
            .sandbox
            .iter()
            .map(|(number, n)| {
                json!({"PhoneNumber": number, "Status": if n.verified { "Verified" } else { "Pending" }})
            })
            .collect();
        let start = match r.opt("NextToken") {
            None => 0,
            Some(t) => t.parse::<usize>().map_err(|_| invalid("NextToken"))?,
        };
        let most = r
            .int("MaxResults")
            .and_then(|m| usize::try_from(m).ok())
            .unwrap_or(100);
        let shown: Vec<&Value> = all.iter().skip(start).take(most).collect();
        let next = (all.len() > start + most).then(|| (start + most).to_string());
        Ok(json!({"PhoneNumbers": shown, "NextToken": next}))
    }

    /// The numbers with their passwords, for `/_doze/sns/DozeSmsSandbox`.
    pub(crate) fn sandbox_view(&self) -> Value {
        let numbers: Vec<Value> = self
            .sandbox
            .iter()
            .map(|(number, n)| {
                json!({"PhoneNumber": number, "Status": if n.verified { "Verified" } else { "Pending" },
                    "OneTimePassword": n.otp, "LanguageCode": n.language})
            })
            .collect();
        json!({"PhoneNumbers": numbers})
    }
}
