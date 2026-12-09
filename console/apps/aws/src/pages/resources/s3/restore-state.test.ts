import { describe, expect, test } from "bun:test";
import { daysProblem, isArchived, restoreState } from "./restore-state";

describe("an archived object's restore", () => {
  test("only Glacier Flexible Retrieval and Deep Archive need one", () => {
    expect(isArchived("GLACIER")).toBe(true);
    expect(isArchived("DEEP_ARCHIVE")).toBe(true);
    expect(isArchived("GLACIER_IR")).toBe(false);
    expect(isArchived(undefined)).toBe(false);
  });

  test("the x-amz-restore header is read", () => {
    expect(restoreState(undefined)).toEqual({ kind: "none" });
    expect(restoreState('ongoing-request="true"')).toEqual({ kind: "ongoing" });
    expect(restoreState('ongoing-request="false", expiry-date="Fri, 21 Dec 2012 00:00:00 GMT"')).toEqual({ kind: "ready", expiry: "Fri, 21 Dec 2012 00:00:00 GMT" });
  });

  test("days are a whole number, one or more", () => {
    expect(daysProblem("3")).toBeNull();
    expect(daysProblem("0")).not.toBeNull();
    expect(daysProblem("1.5")).not.toBeNull();
    expect(daysProblem("")).not.toBeNull();
  });
});
