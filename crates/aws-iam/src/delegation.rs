//! Delegation requests: a product provider (the requestor) asks an account for temporary access; someone in the account takes the
//! request (`AssociateDelegationRequest`), may forward it for approval (`UpdateDelegationRequest`), accepts or rejects it, and
//! releases the exchange token (`SendDelegationToken`), which the provider trades for credentials with STS's
//! `GetDelegatedAccessToken` (`delegated`).
//!
//! The states and how long a request stays in each are the user guide's ("Request States", temporary-delegation-building-
//! integration): Unassigned expires after a day, every other state after seven days without action. A request is not rewritten when
//! it expires: its state is read as `EXPIRED` once its time has passed.
//!
//! Locally there are no partner onboarding and no registered policy templates: any template ARN is accepted and kept, no
//! `PermissionPolicy` is resolved from it, and the delegated session has the permissions of the identity that accepted. The
//! notifications AWS sends to the request's SNS topic (`StateChange`, and `ExchangeToken` with the token) are published to that topic
//! on the local SNS, and logged.

use aws_wire::ApiError;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::core::Core;
use crate::errors::invalid_input;
use crate::req::{Req, page, secs};

const DAY_MS: i64 = 24 * 60 * 60 * 1000;

/// A delegation request. Its key is its id.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct Delegation {
    pub(crate) id: String,
    pub(crate) requestor: String,
    /// The account it is for: named at creation, or the account of whoever took it.
    pub(crate) owner_account: Option<String>,
    /// The ARN of the identity that took it.
    pub(crate) owner: Option<String>,
    /// The ARN of the identity that accepted or rejected it: the identity the delegated credentials stand for.
    pub(crate) approver: Option<String>,
    pub(crate) description: String,
    /// The `Permissions` member as the request gave it (JSON).
    pub(crate) permissions: String,
    pub(crate) message: Option<String>,
    pub(crate) workflow: String,
    pub(crate) redirect: Option<String>,
    pub(crate) topic: String,
    pub(crate) session_secs: i64,
    pub(crate) only_owner_sends: bool,
    pub(crate) state: State,
    pub(crate) notes: Option<String>,
    pub(crate) rejection: Option<String>,
    pub(crate) created_ms: i64,
    pub(crate) updated_ms: i64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum State {
    Unassigned,
    Assigned,
    PendingApproval,
    Accepted,
    Rejected,
    Finalized,
}

impl State {
    fn word(self) -> &'static str {
        match self {
            Self::Unassigned => "UNASSIGNED",
            Self::Assigned => "ASSIGNED",
            Self::PendingApproval => "PENDING_APPROVAL",
            Self::Accepted => "ACCEPTED",
            Self::Rejected => "REJECTED",
            Self::Finalized => "FINALIZED",
        }
    }

    /// How long a request may stay in this state without action (the user guide's table).
    fn lifetime_ms(self) -> i64 {
        if self == Self::Unassigned {
            DAY_MS
        } else {
            7 * DAY_MS
        }
    }
}

impl Delegation {
    pub(crate) fn expires_ms(&self) -> i64 {
        self.updated_ms + self.state.lifetime_ms()
    }

    /// The state as it reads at `now`.
    pub(crate) fn state_at(&self, now: i64) -> &'static str {
        if now >= self.expires_ms() {
            "EXPIRED"
        } else {
            self.state.word()
        }
    }

    fn view(&self, now: i64) -> Value {
        let permissions: Value = serde_json::from_str(&self.permissions).unwrap_or(Value::Null);
        json!({
            "DelegationRequestId": self.id, "OwnerAccountId": self.owner_account, "Description": self.description,
            "RequestMessage": self.message, "Permissions": permissions, "OwnerId": self.owner, "ApproverId": self.approver,
            "State": self.state_at(now), "ExpirationTime": secs(self.expires_ms()), "RequestorId": self.requestor,
            "CreateDate": secs(self.created_ms), "SessionDuration": self.session_secs, "RedirectUrl": self.redirect,
            "Notes": self.notes, "RejectionReason": self.rejection, "OnlySendByOwner": self.only_owner_sends,
            "UpdatedTime": secs(self.updated_ms),
        })
    }
}

fn no_such(id: &str) -> ApiError {
    ApiError::modeled(
        "NoSuchEntityException",
        format!("The delegation request with id {id} cannot be found."),
    )
}

fn wrong_state(id: &str, state: &str, op: &str) -> ApiError {
    invalid_input(format!(
        "The delegation request {id} is {state}: {op} cannot be called on it."
    ))
}

impl Core {
    /// `CreateDelegationRequest`.
    pub(crate) fn create_delegation(&mut self, r: &Req<'_>) -> Result<Value, ApiError> {
        let workflow = r.s("RequestorWorkflowId");
        if self
            .held
            .delegations
            .iter()
            .any(|(_, d)| d.workflow == workflow)
        {
            return Err(ApiError::modeled(
                "EntityAlreadyExistsException",
                format!("A delegation request with RequestorWorkflowId {workflow} already exists."),
            ));
        }
        let uuid = aws_seal::uuid_v4().ok_or_else(|| ApiError::internal("no randomness"))?;
        let id = format!("dr-{}", uuid.replace('-', ""));
        let now = self.now_ms();
        let d = Delegation {
            id: id.clone(),
            requestor: r.account().to_owned(),
            owner_account: r.opt("OwnerAccountId").map(str::to_owned),
            owner: None,
            approver: None,
            description: r.s("Description").to_owned(),
            permissions: r
                .v
                .get("Permissions")
                .map_or_else(String::new, Value::to_string),
            message: r.opt("RequestMessage").map(str::to_owned),
            workflow: workflow.to_owned(),
            redirect: r.opt("RedirectUrl").map(str::to_owned),
            topic: r.s("NotificationChannel").to_owned(),
            session_secs: r.int("SessionDuration").unwrap_or(3600),
            only_owner_sends: r.flag("OnlySendByOwner").unwrap_or(false),
            state: State::Unassigned,
            notes: None,
            rejection: None,
            created_ms: now,
            updated_ms: now,
        };
        self.held.delegations.insert(id.clone(), d);
        let link = format!(
            "{}/_doze/iam/DozeDelegationRequest?DelegationRequestId={id}",
            r.call.caller.endpoint.trim_end_matches('/')
        );
        Ok(json!({"ConsoleDeepLink": link, "DelegationRequestId": id}))
    }

    pub(crate) fn delegation(&self, id: &str) -> Result<&Delegation, ApiError> {
        self.held.delegations.get(id).ok_or_else(|| no_such(id))
    }

    /// The request as `GetDelegationRequest` shows it, for the doze-only address that `ConsoleDeepLink` names.
    pub(crate) fn delegation_view(&self, id: &str) -> Option<Value> {
        let d = self.held.delegations.get(id)?;
        Some(json!({"DelegationRequest": d.view(self.now_ms())}))
    }

    /// `GetDelegationRequest`. A permission check finishes at once and is `UNSURE`: no policy template is resolved locally.
    pub(crate) fn get_delegation(&self, r: &Req<'_>) -> Result<Value, ApiError> {
        let d = self.delegation(r.s("DelegationRequestId"))?;
        let mut out = json!({"DelegationRequest": d.view(self.now_ms())});
        if r.flag("DelegationPermissionCheck") == Some(true)
            && let Some(o) = out.as_object_mut()
        {
            o.insert("PermissionCheckStatus".into(), json!("COMPLETE"));
            o.insert("PermissionCheckResult".into(), json!("UNSURE"));
        }
        Ok(out)
    }

    /// `ListDelegationRequests`: the requests the account has taken ("If a delegation request has no owner, even if it is assigned
    /// to a specific account, it will not be part of the ListDelegationRequests output"), oldest first.
    pub(crate) fn list_delegations(&self, r: &Req<'_>) -> Result<Value, ApiError> {
        let now = self.now_ms();
        let owner = r.opt("OwnerId");
        let mut found: Vec<&Delegation> = self
            .held
            .delegations
            .iter()
            .map(|(_, d)| d)
            .filter(|d| d.owner.is_some() && d.owner_account.as_deref() == Some(r.account()))
            .filter(|d| owner.is_none_or(|o| d.owner.as_deref() == Some(o)))
            .collect();
        found.sort_by_key(|d| (d.created_ms, d.id.clone()));
        let items = found.iter().map(|d| d.view(now)).collect();
        let mut out = page(r, items, "DelegationRequests")?;
        // The model spells this member `isTruncated`.
        if let Some(o) = out.as_object_mut()
            && let Some(t) = o.remove("IsTruncated")
        {
            o.insert("isTruncated".into(), t);
        }
        Ok(out)
    }

    /// Changes request `id` with `change` when its state (read at now) is one of `from`; the notification of its new state is queued.
    fn move_delegation(
        &mut self,
        r: &Req<'_>,
        op: &str,
        from: &[State],
        change: impl FnOnce(&mut Delegation),
    ) -> Result<Value, ApiError> {
        let now = self.now_ms();
        let id = r.s("DelegationRequestId");
        let d = self
            .held
            .delegations
            .get_mut(id)
            .ok_or_else(|| no_such(id))?;
        let state = d.state_at(now);
        if state == "EXPIRED" || !from.contains(&d.state) {
            return Err(wrong_state(id, state, op));
        }
        change(d);
        d.updated_ms = now;
        let d = d.clone();
        self.notify(&d, None);
        Ok(Value::Null)
    }

    /// `AssociateDelegationRequest`: the caller becomes the owner, and its account the owner account.
    pub(crate) fn associate_delegation(&mut self, r: &Req<'_>) -> Result<Value, ApiError> {
        let who = self.identify(r);
        let d = self.delegation(r.s("DelegationRequestId"))?;
        if d.owner_account.as_deref().is_some_and(|a| a != who.account) {
            return Err(invalid_input(format!(
                "The delegation request {} is for another account.",
                d.id
            )));
        }
        self.move_delegation(r, "AssociateDelegationRequest", &[State::Unassigned], |d| {
            d.owner = Some(who.arn);
            d.owner_account = Some(who.account);
            d.state = State::Assigned;
        })
    }

    /// `UpdateDelegationRequest`: notes for whoever approves; the request waits for approval.
    pub(crate) fn update_delegation(&mut self, r: &Req<'_>) -> Result<Value, ApiError> {
        let notes = r.opt("Notes").map(str::to_owned);
        let from = [State::Assigned, State::PendingApproval];
        self.move_delegation(r, "UpdateDelegationRequest", &from, |d| {
            if notes.is_some() {
                d.notes = notes;
            }
            d.state = State::PendingApproval;
        })
    }

    /// `AcceptDelegationRequest`: the caller is recorded as the identity the delegated credentials stand for.
    pub(crate) fn accept_delegation(&mut self, r: &Req<'_>) -> Result<Value, ApiError> {
        let who = self.identify(r).arn;
        let from = [State::Assigned, State::PendingApproval];
        self.move_delegation(r, "AcceptDelegationRequest", &from, |d| {
            d.approver = Some(who);
            d.state = State::Accepted;
        })
    }

    /// `RejectDelegationRequest`: from any state before the token is released.
    pub(crate) fn reject_delegation(&mut self, r: &Req<'_>) -> Result<Value, ApiError> {
        let who = self.identify(r).arn;
        let notes = r.opt("Notes").map(str::to_owned);
        let from = [State::Assigned, State::PendingApproval, State::Accepted];
        self.move_delegation(r, "RejectDelegationRequest", &from, |d| {
            d.approver = Some(who);
            d.rejection = notes;
            d.state = State::Rejected;
        })
    }

    /// `SendDelegationToken`: the request is finalized and its exchange token sent to the requestor's topic.
    pub(crate) fn send_delegation_token(&mut self, r: &Req<'_>) -> Result<Value, ApiError> {
        let who = self.identify(r).arn;
        let d = self.delegation(r.s("DelegationRequestId"))?;
        if d.only_owner_sends && d.owner.as_deref() != Some(who.as_str()) {
            return Err(invalid_input(format!(
                "Only the owner of the delegation request {} may send its token.",
                d.id
            )));
        }
        self.move_delegation(r, "SendDelegationToken", &[State::Accepted], |d| {
            d.state = State::Finalized;
        })?;
        let d = self.delegation(r.s("DelegationRequestId"))?.clone();
        let token = self.trade_in_token(&d);
        self.notify(&d, Some(&token));
        Ok(Value::Null)
    }

    /// Queues a notification to the request's topic: a `StateChange`, or with `token` an `ExchangeToken` (the user guide's fields).
    fn notify(&mut self, d: &Delegation, token: Option<&str>) {
        let now = self.now_ms();
        let mut message = json!({
            "Type": if token.is_some() { "ExchangeToken" } else { "StateChange" },
            "RequestId": d.id, "RequestorWorkflowId": d.workflow, "State": d.state_at(now),
            "OwnerAccountId": d.owner_account, "UpdatedAt": aws_core::time::format_iso8601(d.updated_ms / 1000),
        });
        if let Some(token) = token
            && let Some(m) = message.as_object_mut()
        {
            m.insert("ExchangeToken".into(), json!(token));
            let ends = d.updated_ms / 1000 + d.session_secs;
            m.insert(
                "ExpiresAt".into(),
                json!(aws_core::time::format_iso8601(ends)),
            );
            tracing::info!(
                "iam: delegation request {} finalized; its exchange token (for sts:GetDelegatedAccessToken) is sent to {}: {token}",
                d.id,
                d.topic
            );
        }
        self.outbox.push((d.topic.clone(), message.to_string()));
    }
}
