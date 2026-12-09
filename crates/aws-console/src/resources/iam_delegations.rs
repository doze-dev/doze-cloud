//! IAM: delegation requests, the temporary access a product provider asks of the account. ListDelegationRequests lists only the
//! requests someone in the account has taken: a new one (Unassigned) is reached by the link its provider was given
//! (`ConsoleDeepLink`), which opens its page here. The page's actions are the owner's: take it, send it for approval, accept,
//! reject, and release the exchange token. The console makes none: the provider does (`CreateDelegationRequest`).

use super::Format::{Mono, Seconds, Text as Plain, Time};
use super::{Calm, Id, Kind, List, Op, Step, Text, col, field, ops::free, state};

/// The request's own operations, each naming the request in its input, and the summary IAM writes of it.
const DELEGATION_OPS: &[Op] = &[
    free("GetDelegationRequest"),
    free("GetHumanReadableSummary"),
    free("AssociateDelegationRequest"),
    free("UpdateDelegationRequest"),
    free("AcceptDelegationRequest"),
    free("RejectDelegationRequest"),
    free("SendDelegationToken"),
    free("ListDelegationRequests"),
];

pub(super) const DELEGATIONS: Kind = Kind {
    id: "delegation-requests",
    title: "Delegation requests",
    one: "delegation request",
    about: "Temporary access a product provider asks of this account. Someone here takes the request, accepts or rejects it, and releases the token the provider trades for credentials.",
    members: &["DelegationRequestId"],
    list: List {
        step: Step::new(
            "ListDelegationRequests",
            r#"{"MaxItems":100,"Marker":"{token}"}"#,
        ),
        items: "DelegationRequests",
        item_as: "DelegationRequestId",
        token_out: "Marker",
        id: "DelegationRequestId",
        name: Text::at("DelegationRequestId"),
        label: None,
        split: None,
    },
    elsewhere: "The product provider that asks for access makes the request (CreateDelegationRequest) and gives you its link; the account it asks does not make one.",
    each: &[],
    columns: &[
        state("State", "State", Plain),
        col("Requestor", "RequestorId", Mono),
        col("Description", "Description", Plain),
        col("Created", "CreateDate", Time),
    ],
    id_of: Id::Name,
    detail: &[Step::new(
        "GetDelegationRequest",
        r#"{"DelegationRequestId":"{id}"}"#,
    )],
    fields: &[
        field("State", "DelegationRequest.State", Plain),
        field("Requestor", "DelegationRequest.RequestorId", Mono),
        field("Owner account", "DelegationRequest.OwnerAccountId", Mono),
        field("Owner", "DelegationRequest.OwnerId", Mono),
        field("Approver", "DelegationRequest.ApproverId", Mono),
        field("Description", "DelegationRequest.Description", Plain),
        field("Session", "DelegationRequest.SessionDuration", Seconds),
        field("Created", "DelegationRequest.CreateDate", Time),
        field("Updated", "DelegationRequest.UpdatedTime", Time),
        field("Expires", "DelegationRequest.ExpirationTime", Time),
    ],
    ops: DELEGATION_OPS,
    ..Kind::BARE
};

/// The account's refusals that only say "nothing yet": outbound federation never enabled reads as no issuer.
pub(super) const ACCOUNT_CALM: &[Calm] = &[Calm {
    op: "GetOutboundWebIdentityFederationInfo",
    code: "FeatureDisabled",
    says: "not enabled",
    answer: "{}",
}];
