import { describe, expect, test } from "bun:test";
import { emptySend, matchHint, putEventsInput, sendProblems, sentWords, wholeEvent } from "./send-model";

describe("the entry", () => {
  const f = emptySend("market");
  test("is checked on its fields", () => {
    expect(sendProblems(f)).toEqual({});
    expect(sendProblems({ ...f, source: "", detailType: "x".repeat(129), detail: "[]" })).toEqual({ source: "An entry needs a source.", detailType: "A detail type is at most 128 characters.", detail: "The detail is a JSON object." });
    expect(sendProblems({ ...f, detail: "{" }).detail).toContain("Not JSON");
  });
  test("goes as one entry with the detail as compact JSON text", () => {
    expect(putEventsInput(f)).toEqual({ Entries: [{ EventBusName: "market", Source: "market.orders", DetailType: "OrderPlaced", Detail: '{"order_id":"o-20931","customer_id":"c-1187","total_cents":4850}' }] });
  });
  test("a whole event for a pattern", () => {
    const e = JSON.parse(wholeEvent(f, "111122223333", "us-east-1", new Date("2026-11-08T08:13:41.123Z"))) as Record<string, unknown>;
    expect(e).toMatchObject({ source: "market.orders", "detail-type": "OrderPlaced", account: "111122223333", region: "us-east-1", time: "2026-11-08T08:13:41Z", resources: [] });
  });
});

describe("the answer and the hint", () => {
  test("an id, or the entry's error", () => {
    expect(sentWords({ FailedEntryCount: 0, Entries: [{ EventId: "e-1" }] })).toEqual({ ok: true, text: "PutEvents returned the EventId e-1." });
    expect(sentWords({ FailedEntryCount: 1, Entries: [{ ErrorCode: "InternalFailure", ErrorMessage: "x" }] })).toEqual({ ok: false, text: "PutEvents answered InternalFailure: x" });
  });
  test("which rules it matches, and where the others live", () => {
    expect(matchHint("market", [{ Name: "a" }], ["a"], [])).toBe("This event matches the rule a on market.");
    expect(matchHint("market", [{ Name: "a" }, { Name: "b" }], [], [])).toBe("This event matches none of the rules on market.");
    expect(matchHint("default", [], [], [{ bus: "market", rule: "order-placed" }])).toBe("The rule order-placed lives on market, so this event on default matches none of your rules.");
    expect(matchHint("x", [], null, [])).toBe("");
  });
});
