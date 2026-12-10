//! `GET /api/v1/held`: the resources operations no service builds were given, accepted and stored, not active locally. The
//! Resources pages list them apart from live ones, so a developer sees what a Terraform apply made that nothing runs.

use axum::extract::State;
use axum::http::StatusCode;
use axum::response::Response;

use super::json;
use crate::model::{HeldResources, HeldRow};
use crate::state::Shared;

/// `GET /api/v1/held`, for the region the request names (else the default).
pub async fn held(State(s): State<Shared>) -> Response {
    let region = crate::regions::current(&s.facts.region);
    let kept = match &s.facts.held {
        Some(h) => match h.kept().await {
            Ok(k) => k,
            Err(e) => {
                return super::error(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "HELD_UNREADABLE",
                    &format!("The held resources could not be read: {e}"),
                );
            }
        },
        None => Vec::new(),
    };
    let rows = kept
        .into_iter()
        .filter(|k| k.account == s.facts.account && k.region == region)
        .map(|k| HeldRow {
            service: s
                .facts
                .services
                .iter()
                .find(|svc| svc.apis.iter().any(|a| a.meta().sdk_id == k.api))
                .map_or_else(|| k.api.to_ascii_lowercase(), |svc| svc.name.to_owned()),
            kind: words(&k.family),
            api: k.api,
            name: k.name,
            arn: k.arn,
            id: k.id,
            made_by: k.made_by,
            created_ms: u64::try_from(k.created_ms).unwrap_or(0),
            updated_ms: u64::try_from(k.updated_ms).unwrap_or(0),
        })
        .collect();
    json(StatusCode::OK, &HeldResources { region, rows })
}

/// `MaintenanceWindow` as `Maintenance window`: an operation's noun in words, initialisms kept (`VPCEndpoint`, `Endpoint`).
fn words(family: &str) -> String {
    let chars: Vec<char> = family.chars().collect();
    let mut out = String::new();
    for (i, c) in chars.iter().enumerate() {
        let prev = i.checked_sub(1).and_then(|j| chars.get(j));
        let next = chars.get(i + 1);
        let starts = c.is_uppercase()
            && prev.is_some_and(|p| {
                p.is_lowercase() || (p.is_uppercase() && next.is_some_and(|n| n.is_lowercase()))
            });
        if starts {
            out.push(' ');
        }
        let upper_run = c.is_uppercase()
            && (next.is_some_and(|n| n.is_uppercase())
                || (prev.is_some_and(|p| p.is_uppercase())
                    && !next.is_some_and(|n| n.is_lowercase())));
        if i == 0 || upper_run {
            out.push(*c);
        } else {
            out.extend(c.to_lowercase());
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::words;

    #[test]
    fn a_family_reads_as_words() {
        assert_eq!(words("MaintenanceWindow"), "Maintenance window");
        assert_eq!(words("DeliverySource"), "Delivery source");
        assert_eq!(words("VPCEndpoint"), "VPC endpoint");
        assert_eq!(words("Association"), "Association");
    }
}
