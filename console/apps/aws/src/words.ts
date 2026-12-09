// What the server's short words mean, said for a person. Each sentence restates the contract's own documentation
// (crates/aws-console/src/model.rs); a word this build does not know is shown as it is, never guessed at.
import type { CallRecord } from "./api/types/CallRecord";
import type { LabTag } from "./api/types/LabTag";
import type { Outcome } from "./api/types/Outcome";

/** `--iam`: what IAM does with a request its policies refuse. */
export function iamWords(mode: string): { chip: string; sentence: string } {
  switch (mode) {
    case "off":
      return { chip: "IAM off", sentence: "IAM is off: no request is checked against a policy." };
    case "soft":
      return { chip: "IAM soft · recording", sentence: "IAM is soft: a request its policies refuse is logged and let through." };
    case "enforce":
      return { chip: "IAM enforce", sentence: "IAM is enforced: a request its policies refuse is answered AccessDenied." };
    default:
      return { chip: `IAM ${mode}`, sentence: `IAM mode: ${mode}.` };
  }
}

/** `--auth`: whether signatures are checked. */
export function authWords(mode: string): string {
  switch (mode) {
    case "trust":
      return "Any access key is accepted; signatures are not checked.";
    case "verify":
      return "Every signature is checked.";
    default:
      return `Auth mode: ${mode}.`;
  }
}

export type OutcomeTone = "good" | "bad" | "denied" | "muted";

/** How a call ended, in the contract's four words. `label` is the word shown in capitals beside the status. */
export const OUTCOMES: Record<Outcome, { label: string; tone: OutcomeTone }> = {
  ok: { label: "OK", tone: "good" },
  error: { label: "ERROR", tone: "bad" },
  denied: { label: "DENIED", tone: "denied" },
  "not-built": { label: "NOT BUILT", tone: "muted" },
};

/** One sentence on why a call ended as it did. */
export function outcomeSentence(call: Pick<CallRecord, "outcome" | "status" | "error_code"> & Partial<Pick<CallRecord, "held" | "not_run">>): string {
  switch (call.outcome) {
    case "ok":
      return call.held ? "Accepted and stored, not active: the operation is not built, so nothing runs what the call gave." : "Answered as asked.";
    case "denied":
      return "IAM refused it: the caller's policies do not allow this (--iam enforce).";
    case "not-built":
      if (call.not_run) return "doze-cloud does not run this service: every call to it is answered 501 NotImplemented, so an SDK reports a missing service.";
      if (call.error_code === "OptInRequired") return "doze-cloud was started without this service (--services), so it answers every call to it with how to turn it on.";
      return "doze-cloud does not do this yet: the operation is not built.";
    case "error":
      if (call.status === 0) return "The connection was closed with no answer: no HTTP status was sent.";
      return call.status >= 500 ? "The server answered with an error of its own." : "The request was answered with an error: the caller's to fix.";
  }
}

/** What a Lab rule did to a call, in a sentence. The rule is the one the person made on the Lab page; what it did is a fault on purpose. */
export function labSentence(lab: LabTag): string {
  const rule = `Lab rule ${lab.id}, ${lab.name}`;
  switch (lab.effect.kind) {
    case "failed":
      return `${rule}, answered this call with an error on purpose. The service never saw it, so it wrote nothing.`;
    case "delayed":
      return `${rule}, made this call wait ${lab.effect.ms} ms before the service was asked. Its time includes the wait; the call was served as usual.`;
    case "dropped":
      return `${rule}, closed the connection with no answer, on purpose. The service never saw the call, so it wrote nothing.`;
  }
}

/** What the would-be-denied marker says: only `--iam soft` lets a refused call through. */
/** A call to an operation doze-cloud does not build, accepted and stored, not active (`X-Doze-Held`). */
export const HELD = {
  short: "Accepted, not active",
  sentence: "doze-cloud does not build this operation. The call was checked against AWS's model and answered as AWS would, and what it was given is stored, so a later Get, Describe or List finds it and a Delete removes it. Nothing acts on it.",
};

export const NOT_RUN = {
  short: "Service not run by doze-cloud",
  sentence: "AWS has this service and doze-cloud does not run it, so every call to it is answered HTTP 501 NotImplemented in the service's own protocol, with X-Doze-Not-Built: service. An SDK reports a missing service, not bad credentials. Nothing was stored.",
};

export const WOULD_BE_DENIED = {
  short: "Would be denied",
  sentence: "IAM is soft: the caller's policies refuse this call, and it was let through. Under --iam enforce it would be DENIED.",
};

/** A service's name for a person: its title when the build has the service, else the name the call carried. */
export function serviceTitle(name: string | null, titles: ReadonlyMap<string, string>): string | null {
  if (name === null) return null;
  return titles.get(name) ?? name;
}

/** What `allowed by <policy>` says of where the policy is attached: IAM's `PolicySourceType`, in words. The entity that holds an
 * inline policy is not recorded, so a user's, a group's and a role's say only which kind they are. */
export const POLICY_KIND: Record<string, string> = {
  "aws-managed": "an AWS managed policy",
  "user-managed": "a customer managed policy",
  user: "an inline policy of the user",
  group: "an inline policy of one of the user's groups",
  role: "an inline policy of the role",
};

/** The sentence under a call's `allowed by` words: which policy let it through and what kind it is, in the order IAM reads them. */
export function allowedBySentence(by: { policy: string; kind: string }): string {
  return `Allowed by ${by.policy}, ${POLICY_KIND[by.kind] ?? by.kind}: the first policy that allowed it, reading the caller's own inline policies, then its attached ones, then each group's.`;
}

const NO_POLICY = "No identity policy is named: the caller is the account root (any key IAM did not issue), which is allowed everything, or only a resource-based policy allowed it";

/** A call's `Allowed by` field, said for the mode this run is in (`--iam`): the policy when one is named (`value`), else why none is
 * (`none`), and a line under it (`note`). Off checks nothing; soft lets every call through and says what enforce would have done,
 * as far as the record knows it; enforce allowed the call or refused it. A mode not known (yet) claims none of them. */
export function allowedByWords(mode: string | undefined, call: Pick<CallRecord, "allowed_by" | "would_be_denied" | "outcome">): { value: string | null; none: string; note?: string } {
  const by = call.allowed_by;
  switch (mode) {
    case "off":
      return { value: null, none: "IAM is off: no call is checked against a policy, so no policy is named." };
    case "soft":
      if (by) return { value: by.policy, none: "", note: `IAM is soft: the call was let through, and IAM would have allowed it under --iam enforce. ${allowedBySentence(by)}` };
      if (call.would_be_denied) return { value: null, none: "IAM is soft: the call was let through. IAM would have denied it under --iam enforce: the caller's policies refuse it, so no policy is named." };
      if (call.outcome === "ok") return { value: null, none: `IAM is soft: the call was let through, and IAM would have allowed it under --iam enforce. ${NO_POLICY}.` };
      return { value: null, none: `IAM is soft: it blocks no call. ${NO_POLICY}, or the call was answered before IAM read it.` };
    case "enforce":
      if (by) return { value: by.policy, none: "", note: `IAM is enforced, and it allowed the call. ${allowedBySentence(by)}` };
      if (call.outcome === "denied") return { value: null, none: "IAM is enforced: the call was refused, so no policy allowed it." };
      if (call.outcome === "ok") return { value: null, none: `IAM is enforced, and it allowed the call. ${NO_POLICY}.` };
      return { value: null, none: `IAM is enforced. ${NO_POLICY}, or the call was answered before IAM read it.` };
    default:
      return { value: by?.policy ?? null, none: `${NO_POLICY}, or IAM is off, or it was refused.`, note: by ? allowedBySentence(by) : undefined };
  }
}
