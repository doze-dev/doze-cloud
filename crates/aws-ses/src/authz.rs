//! What a request asks to do, for the authorizer: `ses:<Operation>` (both APIs share the action names), on the identity a send
//! comes from, or on the account's SES resources.

use aws_peers::Need;
use aws_wire::input::In;
use aws_wire::service::Call;

use crate::api::Api;

/// The one thing `call` asks to do.
pub(crate) fn need(call: &Call, api: Api) -> Vec<Need> {
    let name = match api {
        Api::V1 => aws_model_ses::Operation::from_index(call.op).map(|o| format!("{o:?}")),
        Api::V2 => aws_model_sesv2::Operation::from_index(call.op).map(|o| format!("{o:?}")),
    };
    let Some(name) = name else {
        return Vec::new();
    };
    let (region, account) = (&call.caller.region, &call.caller.account_id);
    let tables = match api {
        Api::V1 => &aws_model_ses::tables::TABLES,
        Api::V2 => &aws_model_sesv2::tables::TABLES,
    };
    let body = In::of(tables, call);
    let from = ["FromEmailAddress", "Source"]
        .iter()
        .find_map(|k| body.opt(k))
        .map(crate::address::bare);
    let resource = match from {
        Some(addr) if name.starts_with("Send") => {
            crate::ids::identity_arn(region, account, &addr.to_ascii_lowercase())
        }
        _ => format!("arn:aws:ses:{region}:{account}:*"),
    };
    vec![Need::new(format!("ses:{name}"), resource)]
}
