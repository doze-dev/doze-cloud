//! `GET /api/v1/sns/sms-sandbox`: the SMS sandbox's numbers with their one-time passwords.
//!
//! On AWS the password is texted to the number, and no operation returns it. doze-cloud sends no SMS, so SNS serves the
//! passwords at its doze-only address `/_doze/sns/DozeSmsSandbox` (`crates/aws-sns/src/sandbox.rs`), and the console asks that
//! address in this process, as it asks IAM's (`crate::iam`): a read of the console's region, not an AWS call, so it does not show
//! in Live. The browser never reaches the gateway: the console is an origin of its own.

use axum::extract::State;
use axum::http::StatusCode;
use axum::response::Response;
use serde_json::Value;

use super::resources::find;
use super::{at, error, json};
use crate::model::{SandboxNumber, SmsSandbox};
use crate::state::Shared;

/// SNS's doze-only address of the sandbox's passwords.
const ADDRESS: &str = "/_doze/sns/DozeSmsSandbox";

/// `GET /api/v1/sns/sms-sandbox`.
pub async fn sandbox(State(s): State<Shared>) -> Response {
    let (bus, d, _) = match find(&s, "sns", "sms-sandbox") {
        Ok(found) => found,
        Err(res) => return *res,
    };
    let address = format!("{ADDRESS}?Region={}", bus.region());
    let Some(reply) = bus.web_get(d.target, &address).await else {
        return error(
            StatusCode::BAD_GATEWAY,
            "NOT_SERVED",
            "SNS is not serving its SMS sandbox view.",
        );
    };
    let Some(view) = (reply.status == 200)
        .then(|| serde_json::from_slice::<Value>(&reply.body).ok())
        .flatten()
    else {
        return error(
            StatusCode::BAD_GATEWAY,
            "NOT_READ",
            "SNS did not answer its SMS sandbox view.",
        );
    };
    json(StatusCode::OK, &read(&view, address))
}

/// The view SNS answered (`{"PhoneNumbers":[{"PhoneNumber","Status","OneTimePassword","LanguageCode"}]}`), as the console's.
fn read(view: &Value, address: String) -> SmsSandbox {
    let text = |n: &Value, k: &str| at(n, k).as_str().unwrap_or_default().to_owned();
    SmsSandbox {
        numbers: at(view, "PhoneNumbers")
            .as_array()
            .into_iter()
            .flatten()
            .map(|n| SandboxNumber {
                phone_number: text(n, "PhoneNumber"),
                status: text(n, "Status"),
                code: text(n, "OneTimePassword"),
                language: text(n, "LanguageCode"),
            })
            .collect(),
        address,
    }
}

#[cfg(test)]
mod tests {
    use super::read;
    use serde_json::json;

    #[test]
    fn the_view_is_read_number_by_number_and_a_missing_member_is_empty() {
        let got = read(
            &json!({"PhoneNumbers": [
                {"PhoneNumber": "+14255550100", "Status": "Pending", "OneTimePassword": "042917", "LanguageCode": "en-GB"},
                {"PhoneNumber": "+14255550101", "Status": "Verified"}
            ]}),
            "/x".to_owned(),
        );
        assert_eq!(got.numbers.len(), 2);
        assert_eq!(got.numbers[0].code, "042917");
        assert_eq!(got.numbers[0].language, "en-GB");
        assert_eq!(got.numbers[1].status, "Verified");
        assert_eq!(got.numbers[1].code, "");
        assert!(read(&json!({}), "/x".to_owned()).numbers.is_empty());
    }
}
