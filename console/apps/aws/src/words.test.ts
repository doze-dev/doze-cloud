import { expect, test } from "bun:test";
import { allowedBySentence, allowedByWords, authWords, iamWords, OUTCOMES, outcomeSentence, POLICY_KIND, serviceTitle, WOULD_BE_DENIED } from "./words";

test("each IAM mode has its chip and its sentence, and an unknown one is shown as it is", () => {
  expect(iamWords("off").chip).toBe("IAM off");
  expect(iamWords("soft").sentence).toContain("logged and let through");
  expect(iamWords("enforce").sentence).toContain("AccessDenied");
  expect(iamWords("strict")).toEqual({ chip: "IAM strict", sentence: "IAM mode: strict." });
});

test("each auth mode says whether signatures are checked", () => {
  expect(authWords("trust")).toContain("not checked");
  expect(authWords("verify")).toContain("Every signature is checked");
  expect(authWords("other")).toBe("Auth mode: other.");
});

test("the four outcomes of the contract each have a word and a tone, and no two share a tone", () => {
  expect(Object.keys(OUTCOMES).sort()).toEqual(["denied", "error", "not-built", "ok"]);
  expect(new Set(Object.values(OUTCOMES).map((o) => o.tone)).size).toBe(4);
  expect(OUTCOMES["not-built"].label).toBe("Not built");
  expect(OUTCOMES.denied.label).toBe("Denied");
});

test("why a call ended as it did, by what the contract says of each outcome", () => {
  expect(outcomeSentence({ outcome: "ok", status: 200, error_code: null })).toBe("Answered as asked.");
  expect(outcomeSentence({ outcome: "denied", status: 403, error_code: "AccessDenied" })).toContain("IAM refused it");
  expect(outcomeSentence({ outcome: "not-built", status: 501, error_code: "NotImplemented" })).toContain("not built");
  expect(outcomeSentence({ outcome: "not-built", status: 403, error_code: "OptInRequired" })).toContain("--services");
  expect(outcomeSentence({ outcome: "not-built", status: 501, error_code: "NotImplemented", not_run: true })).toBe("doze-cloud does not run this service: every call to it is answered 501 NotImplemented, so an SDK reports a missing service.");
  expect(outcomeSentence({ outcome: "error", status: 400, error_code: "QueueDoesNotExist" })).toContain("caller's to fix");
  expect(outcomeSentence({ outcome: "error", status: 500, error_code: "InternalFailure" })).toContain("error of its own");
  // A validation error is an error like any other: no separate word for it.
  expect(outcomeSentence({ outcome: "error", status: 400, error_code: "ValidationException" })).toContain("caller's to fix");
});

test("the would-be-denied marker names the soft mode and what enforce would do", () => {
  expect(WOULD_BE_DENIED.sentence).toContain("IAM is soft");
  expect(WOULD_BE_DENIED.sentence).toContain("let through");
  expect(WOULD_BE_DENIED.sentence).toContain("--iam enforce");
});

test("a service is named by its title when the build has it, else by the name the call carried", () => {
  const titles = new Map([["stepfunctions", "Step Functions"]]);
  expect(serviceTitle("stepfunctions", titles)).toBe("Step Functions");
  expect(serviceTitle("bedrock", titles)).toBe("bedrock");
  expect(serviceTitle(null, titles)).toBeNull();
});

test("a call's allowing policy is named with what kind it is, in IAM's order of reading", () => {
  expect(Object.keys(POLICY_KIND).sort()).toEqual(["aws-managed", "group", "role", "user", "user-managed"]);
  const s = allowedBySentence({ policy: "PowerUserAccess", kind: "aws-managed" });
  expect(s).toContain("Allowed by PowerUserAccess, an AWS managed policy");
  expect(s).toContain("then each group's");
  // A kind this console does not know is said as it came, not dropped.
  expect(allowedBySentence({ policy: "x", kind: "odd" })).toContain("Allowed by x, odd");
});

test("Allowed by states the run's IAM mode truthfully: off, soft and enforce", () => {
  const power = { policy: "PowerUserAccess", kind: "aws-managed" };
  const plain = { allowed_by: null, would_be_denied: false, outcome: "ok" } as const;

  // Off: nothing is checked, whatever the call.
  const off = allowedByWords("off", plain);
  expect(off.value).toBeNull();
  expect(off.none).toBe("IAM is off: no call is checked against a policy, so no policy is named.");

  // Soft: every call is let through; what enforce would have done is said when the record knows it.
  const softAllowed = allowedByWords("soft", { ...plain, allowed_by: power });
  expect(softAllowed.value).toBe("PowerUserAccess");
  expect(softAllowed.note).toContain("IAM is soft: the call was let through, and IAM would have allowed it");
  expect(softAllowed.note).toContain("Allowed by PowerUserAccess, an AWS managed policy");
  const softDenied = allowedByWords("soft", { ...plain, would_be_denied: true });
  expect(softDenied.value).toBeNull();
  expect(softDenied.none).toContain("IAM is soft: the call was let through. IAM would have denied it");
  const softRoot = allowedByWords("soft", plain);
  expect(softRoot.none).toContain("IAM is soft: the call was let through, and IAM would have allowed it");
  expect(softRoot.none).toContain("the account root");
  // A call that failed for a reason of its own: soft blocks nothing, and what IAM made of it is not claimed.
  const softError = allowedByWords("soft", { ...plain, outcome: "error" });
  expect(softError.none).toContain("IAM is soft: it blocks no call.");
  expect(softError.none).not.toContain("would have");

  // Enforce: IAM allowed the call or refused it.
  const enforced = allowedByWords("enforce", { ...plain, allowed_by: power });
  expect(enforced.value).toBe("PowerUserAccess");
  expect(enforced.note).toContain("IAM is enforced, and it allowed the call.");
  expect(allowedByWords("enforce", { ...plain, outcome: "denied" }).none).toBe("IAM is enforced: the call was refused, so no policy allowed it.");
  expect(allowedByWords("enforce", plain).none).toContain("IAM is enforced, and it allowed the call. No identity policy is named");

  // No mode says "IAM is off" but off, and none but soft says "soft".
  for (const mode of ["soft", "enforce"]) for (const call of [plain, { ...plain, allowed_by: power }, { ...plain, would_be_denied: true }, { ...plain, outcome: "denied" } as const, { ...plain, outcome: "error" } as const]) {
    const w = allowedByWords(mode, call);
    expect(`${w.none} ${w.note ?? ""}`).not.toContain("IAM is off");
    expect(`${w.none} ${w.note ?? ""}`).toContain(mode === "soft" ? "IAM is soft" : "IAM is enforced");
  }

  // The mode not known yet (the page's facts have not loaded): no mode is claimed.
  const unknown = allowedByWords(undefined, plain);
  expect(unknown.none).toContain("or IAM is off");
  expect(allowedByWords(undefined, { ...plain, allowed_by: power }).value).toBe("PowerUserAccess");
});
