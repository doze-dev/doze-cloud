// What the delegation request pages know of a request: its states and how each is said, the actions its owner can take in each (the
// state machine of crates/aws-iam/src/delegation.rs, which is the IAM user guide's), the steps it goes through, and what comes next.
import { sessionWords } from "./model";

export type DelegationState = "UNASSIGNED" | "ASSIGNED" | "PENDING_APPROVAL" | "ACCEPTED" | "REJECTED" | "FINALIZED" | "EXPIRED";

export type PolicyParameter = { Name?: string; Values?: string[]; Type?: string };

/** A request as GetDelegationRequest and ListDelegationRequests give it (members IAM has no value for are null or absent). */
export type Delegation = {
  DelegationRequestId: string;
  OwnerAccountId?: string | null;
  Description?: string | null;
  RequestMessage?: string | null;
  Permissions?: { PolicyTemplateArn?: string; Parameters?: PolicyParameter[] } | null;
  OwnerId?: string | null;
  ApproverId?: string | null;
  State: DelegationState;
  ExpirationTime?: number | null;
  RequestorId?: string | null;
  CreateDate?: number | null;
  SessionDuration?: number | null;
  RedirectUrl?: string | null;
  Notes?: string | null;
  RejectionReason?: string | null;
  OnlySendByOwner?: boolean | null;
  UpdatedTime?: number | null;
};

export type StateTone = "good" | "warn" | "bad" | "info" | "neutral";

/** Each state as the pages say it, and its tone. */
export const STATES: Record<DelegationState, { label: string; tone: StateTone }> = {
  UNASSIGNED: { label: "Unassigned", tone: "warn" },
  ASSIGNED: { label: "Assigned", tone: "info" },
  PENDING_APPROVAL: { label: "Pending approval", tone: "warn" },
  ACCEPTED: { label: "Accepted", tone: "good" },
  REJECTED: { label: "Rejected", tone: "bad" },
  FINALIZED: { label: "Finalized", tone: "good" },
  EXPIRED: { label: "Expired", tone: "neutral" },
};

export const stateLabel = (s: string): string => STATES[s as DelegationState]?.label ?? s;
export const stateTone = (s: string): StateTone => STATES[s as DelegationState]?.tone ?? "neutral";

export type ActionId = "associate" | "update" | "accept" | "reject" | "send";

/** An action of the request's owner: the operation it makes, its words, and whether it takes notes. */
export type Action = { id: ActionId; operation: string; label: string; title: string; notes: "none" | "notes" | "reason"; danger?: boolean };

export const ACTIONS: Record<ActionId, Action> = {
  associate: { id: "associate", operation: "AssociateDelegationRequest", label: "Assign to me", title: "Assign the request to yourself", notes: "none" },
  update: { id: "update", operation: "UpdateDelegationRequest", label: "Send for approval", title: "Send the request for approval", notes: "notes" },
  accept: { id: "accept", operation: "AcceptDelegationRequest", label: "Accept", title: "Accept the request", notes: "none" },
  reject: { id: "reject", operation: "RejectDelegationRequest", label: "Reject", title: "Reject the request", notes: "reason", danger: true },
  send: { id: "send", operation: "SendDelegationToken", label: "Send token", title: "Send the exchange token", notes: "none" },
};

/** What the owner can do in each state, the main step first. A pending request's notes can be changed (`update` again). */
export function actionsFor(state: string): Action[] {
  const ids: ActionId[] = {
    UNASSIGNED: ["associate"],
    ASSIGNED: ["accept", "update", "reject"],
    PENDING_APPROVAL: ["accept", "update", "reject"],
    ACCEPTED: ["send", "reject"],
  }[state] as ActionId[] | undefined ?? [];
  return ids.map((id) => (id === "update" && state === "PENDING_APPROVAL" ? { ...ACTIONS.update, label: "Edit notes", title: "Edit the notes for the approver" } : ACTIONS[id]));
}

/** The steps a request goes through, for the stepper, and which one it is at. A rejected or expired request ends on that step. */
export function stepsOf(d: Pick<Delegation, "State" | "OwnerId" | "ApproverId" | "Notes">): { steps: { id: string; label: string; optional?: boolean }[]; current: number } {
  // Pending approval is a step only of a request sent for approval (it has notes), or of one that may still be.
  const approval = d.Notes != null || ["UNASSIGNED", "ASSIGNED", "PENDING_APPROVAL"].includes(d.State);
  const path = [
    { id: "UNASSIGNED", label: "Unassigned" },
    { id: "ASSIGNED", label: "Assigned" },
    ...(approval ? [{ id: "PENDING_APPROVAL", label: "Pending approval", optional: d.State !== "PENDING_APPROVAL" && d.Notes == null }] : []),
    { id: "ACCEPTED", label: "Accepted" },
    { id: "FINALIZED", label: "Finalized" },
  ];
  // Finalized is the end of the road: every step is done.
  if (d.State === "FINALIZED") return { steps: path, current: path.length };
  const at = path.findIndex((s) => s.id === d.State);
  if (at >= 0) return { steps: path, current: at };
  // Rejected or expired: after the last step reached, which the request's members tell (a rejecter is also recorded as approver, so a
  // rejected request is not taken to have been accepted).
  const last = d.State === "EXPIRED" && d.ApproverId ? "ACCEPTED" : d.Notes != null ? "PENDING_APPROVAL" : d.OwnerId ? "ASSIGNED" : "UNASSIGNED";
  const reached = path.findIndex((s) => s.id === last);
  const end = { id: d.State, label: stateLabel(d.State) };
  return { steps: [...path.slice(0, reached + 1), end], current: reached + 1 };
}

/** The time, in UTC, as the pages write it: `2026-12-09 14:05 UTC`. */
export const utc = (sec: number): string => `${new Date(sec * 1000).toISOString().slice(0, 16).replace("T", " ")} UTC`;

/** What the state means and what comes next, in a sentence or two. */
export function nextWords(d: Delegation): string {
  const by = d.ExpirationTime ? ` by ${utc(d.ExpirationTime)}` : "";
  switch (d.State) {
    case "UNASSIGNED":
      return `Nobody in the account has taken this request yet. Assign it to yourself to accept or reject it; it expires${by} if nobody does.`;
    case "ASSIGNED":
      return `The request is assigned and waits for a decision. Accept it, reject it, or send it for approval with notes for the approver; it expires${by} without one.`;
    case "PENDING_APPROVAL":
      return `The request waits for approval. Whoever accepts it becomes the identity the provider's credentials act as; it expires${by} without a decision.`;
    case "ACCEPTED":
      return `The request is accepted. Send the token to release it: IAM publishes an exchange token to the provider's topic, which the provider trades for credentials with STS GetDelegatedAccessToken. It expires${by} if the token is not sent.`;
    case "FINALIZED":
      return `The exchange token was sent to the provider's topic. The provider trades it for credentials that act as ${d.ApproverId ?? "the approver"} for ${sessionWords(d.SessionDuration ?? 3600)}.`;
    case "REJECTED":
      return `The request was rejected${d.ApproverId ? ` by ${d.ApproverId}` : ""}${d.RejectionReason ? `: “${d.RejectionReason}”` : ""}. The provider is told through its topic, and nothing more can be done with it.`;
    case "EXPIRED":
      return "The request expired without action: nothing more can be done with it. The provider can make a new one.";
    default:
      return "";
  }
}

/** The ARN GetHumanReadableSummary takes for a request. */
export const delegationArn = (account: string, id: string): string => `arn:aws:iam::${account}:delegation-request/${id}`;

/** The id a person pastes: a request's id, or its link (`…DozeDelegationRequest?DelegationRequestId=dr-…`, or the console's own address). */
export function requestIdOf(text: string): string | null {
  const t = text.trim();
  const m = /[?&]DelegationRequestId=([\w-]+)/.exec(t) ?? /\/delegation-requests\/([\w-]+)\/?$/.exec(t);
  const id = m ? m[1]! : t;
  return /^[\w-]{1,64}$/.test(id) ? id : null;
}

/** The list's sentence: how many requests the account owns, and how many wait for it. */
export function delegationsSentence(rows: readonly Pick<Delegation, "State">[]): string {
  if (rows.length === 0) return "";
  const waiting = rows.filter((r) => r.State === "ASSIGNED" || r.State === "PENDING_APPROVAL" || r.State === "ACCEPTED").length;
  const n = `${rows.length} delegation ${rows.length === 1 ? "request" : "requests"}`;
  return `${n} owned in this account; ${waiting === 0 ? "none waits for a decision or a token" : `${waiting} ${waiting === 1 ? "waits" : "wait"} for a decision or a token`}.`;
}
