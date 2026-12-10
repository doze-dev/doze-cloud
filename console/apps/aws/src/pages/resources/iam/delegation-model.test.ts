import { describe, expect, test } from "bun:test";
import { actionsFor, type Delegation, delegationArn, delegationsSentence, nextWords, requestIdOf, stateLabel, stepsOf } from "./delegation-model";

const base: Delegation = { DelegationRequestId: "dr-1", State: "UNASSIGNED", ExpirationTime: 1_800_000_000, SessionDuration: 900 };

describe("the state machine", () => {
  test("each state offers the owner's next steps, the main one first, and an ended request offers none", () => {
    const ids = (s: string) => actionsFor(s).map((a) => a.operation);
    expect(ids("UNASSIGNED")).toEqual(["AssociateDelegationRequest"]);
    expect(ids("ASSIGNED")).toEqual(["AcceptDelegationRequest", "UpdateDelegationRequest", "RejectDelegationRequest"]);
    expect(ids("PENDING_APPROVAL")).toEqual(["AcceptDelegationRequest", "UpdateDelegationRequest", "RejectDelegationRequest"]);
    expect(ids("ACCEPTED")).toEqual(["SendDelegationToken", "RejectDelegationRequest"]);
    for (const s of ["REJECTED", "FINALIZED", "EXPIRED", "SOMETHING"]) expect(ids(s)).toEqual([]);
    expect(actionsFor("ASSIGNED").find((a) => a.id === "update")!.label).toBe("Send for approval");
    expect(actionsFor("PENDING_APPROVAL").find((a) => a.id === "update")!.label).toBe("Edit notes");
    expect(actionsFor("ACCEPTED").find((a) => a.id === "reject")!.danger).toBe(true);
  });
  test("the steps run to Finalized, and a rejected or expired request ends where it stopped", () => {
    // Accepted without approval: no Pending approval step; sent for approval (notes): the step is there and done.
    expect(stepsOf({ State: "ACCEPTED" })).toEqual({ steps: [{ id: "UNASSIGNED", label: "Unassigned" }, { id: "ASSIGNED", label: "Assigned" }, { id: "ACCEPTED", label: "Accepted" }, { id: "FINALIZED", label: "Finalized" }], current: 2 });
    expect(stepsOf({ State: "FINALIZED", Notes: "ok" }).steps.map((s) => s.label)).toEqual(["Unassigned", "Assigned", "Pending approval", "Accepted", "Finalized"]);
    expect(stepsOf({ State: "FINALIZED" }).current).toBe(4);
    expect(stepsOf({ State: "ASSIGNED" }).steps[2]).toEqual({ id: "PENDING_APPROVAL", label: "Pending approval", optional: true });
    const rejected = stepsOf({ State: "REJECTED", OwnerId: "arn:aws:iam::1:root" });
    expect(rejected.steps.map((s) => s.label)).toEqual(["Unassigned", "Assigned", "Rejected"]);
    expect(rejected.current).toBe(2);
    expect(stepsOf({ State: "EXPIRED" }).steps.map((s) => s.label)).toEqual(["Unassigned", "Expired"]);
    expect(stepsOf({ State: "EXPIRED", OwnerId: "o", ApproverId: "a" }).steps.map((s) => s.label)).toEqual(["Unassigned", "Assigned", "Accepted", "Expired"]);
    expect(stepsOf({ State: "REJECTED", OwnerId: "o", ApproverId: "a", Notes: "n" }).steps.map((s) => s.label)).toEqual(["Unassigned", "Assigned", "Pending approval", "Rejected"]);
  });
  test("what comes next is said for each state", () => {
    expect(nextWords(base)).toContain("Assign it to yourself");
    expect(nextWords(base)).toContain("2027-01-15 08:00 UTC");
    expect(nextWords({ ...base, State: "ACCEPTED" })).toContain("GetDelegatedAccessToken");
    expect(nextWords({ ...base, State: "FINALIZED", ApproverId: "arn:aws:iam::1:root" })).toBe("The exchange token was sent to the provider's topic. The provider trades it for credentials that act as arn:aws:iam::1:root for 15 minutes.");
    expect(nextWords({ ...base, State: "REJECTED", RejectionReason: "Not this quarter" })).toContain("“Not this quarter”");
    expect(stateLabel("PENDING_APPROVAL")).toBe("Pending approval");
  });
});

describe("names and links", () => {
  test("a pasted link or id gives the request's id", () => {
    expect(requestIdOf("http://127.0.0.1:4566/_doze/iam/DozeDelegationRequest?DelegationRequestId=dr-abc123")).toBe("dr-abc123");
    expect(requestIdOf("  dr-abc123 ")).toBe("dr-abc123");
    expect(requestIdOf("http://127.0.0.1:4567/resources/iam/delegation-requests/dr-9/")).toBe("dr-9");
    expect(requestIdOf("not an id at all")).toBeNull();
    expect(requestIdOf("")).toBeNull();
    expect(delegationArn("111122223333", "dr-1")).toBe("arn:aws:iam::111122223333:delegation-request/dr-1");
  });
  test("the list says how many wait", () => {
    expect(delegationsSentence([])).toBe("");
    expect(delegationsSentence([{ State: "ASSIGNED" }, { State: "FINALIZED" }])).toBe("2 delegation requests owned in this account; 1 waits for a decision or a token.");
    expect(delegationsSentence([{ State: "REJECTED" }])).toBe("1 delegation request owned in this account; none waits for a decision or a token.");
  });
});
