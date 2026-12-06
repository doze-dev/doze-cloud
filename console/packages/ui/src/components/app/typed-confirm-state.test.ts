import { describe, expect, test } from "bun:test";
import { confirmed } from "./typed-confirm-state";

describe("confirmed", () => {
  test("the name, exactly", () => {
    expect(confirmed("market-admin", "market-admin")).toBe(true);
    expect(confirmed("Market-admin", "market-admin")).toBe(false);
    expect(confirmed("market", "market-admin")).toBe(false);
  });
  test("a trailing space from a paste is forgiven; a leading one is not", () => {
    expect(confirmed("market-admin ", "market-admin")).toBe(true);
    expect(confirmed(" market-admin", "market-admin")).toBe(false);
  });
  test("nothing asked, nothing confirmed", () => expect(confirmed("", "")).toBe(false));
});
