import { expect, test } from "bun:test";
import type { ResourceRow } from "../../../api/types/ResourceRow";
import { isCode, isPhoneNumber, languageName, phoneProblem, sandboxRows, sandboxSentence, sandboxWords, tidy } from "./sms-model";
import { plain } from "./sentences";

const row = (name: string, status: string): ResourceRow => ({ name, label: name, id: name, cells: [status], link: null });

test("each listed number is joined with its password, and one the view does not have yet has none", () => {
  const rows = sandboxRows([row("+14255550100", "Pending"), row("+14255550101", "Verified"), row("+14255550102", "Pending")], [
    { phone_number: "+14255550100", status: "Pending", code: "042917", language: "en-GB" },
    { phone_number: "+14255550101", status: "Verified", code: "731004", language: "en-US" },
  ]);
  expect(rows).toEqual([
    { number: "+14255550100", verified: false, code: "042917", language: "en-GB" },
    { number: "+14255550101", verified: true, code: "731004", language: "en-US" },
    { number: "+14255550102", verified: false, code: null, language: null },
  ]);
  expect(sandboxRows([row("+14255550100", "Pending")], undefined)[0]?.code).toBeNull();
});

test("a phone number is E.164, typed with or without spaces and dashes", () => {
  expect(tidy(" +1 (425) 555-0100 ")).toBe("+14255550100");
  expect(isPhoneNumber("+14255550100")).toBe(true);
  expect(isPhoneNumber("14255550100")).toBe(false);
  expect(isPhoneNumber("+123456")).toBe(false);
  expect(isPhoneNumber("+1234567890123456")).toBe(false);
  expect(phoneProblem("")).toBeNull();
  expect(phoneProblem("+1 425 555 0100")).toBeNull();
  expect(phoneProblem("4255550100")).toContain("Start with a plus sign");
  expect(phoneProblem("+12")).toContain("7 to 15 digits");
});

test("a password is six digits", () => {
  expect(isCode("042917")).toBe(true);
  expect(isCode(" 042917 ")).toBe(true);
  expect(isCode("42917")).toBe(false);
  expect(isCode("04291a")).toBe(false);
});

test("the sentence counts the numbers and says how a pending one is verified", () => {
  const p = (n: string) => ({ number: n, verified: false, code: "1", language: null });
  const v = (n: string) => ({ ...p(n), verified: true });
  expect(plain(sandboxSentence([], "us-east-1"))).toBe("No destination phone numbers in the SMS sandbox in us-east-1: ListSMSSandboxPhoneNumbers returned an empty list.");
  expect(plain(sandboxSentence([v("a")], "us-east-1"))).toBe("1 number in the SMS sandbox in us-east-1, verified.");
  expect(plain(sandboxSentence([v("a"), v("b")], "us-east-1"))).toBe("2 numbers in the SMS sandbox in us-east-1, all verified.");
  expect(plain(sandboxSentence([v("a"), p("b")], "eu-west-1"))).toBe(
    "2 numbers in the SMS sandbox in eu-west-1, 1 verified and 1 pending. A pending number is verified with the one-time password shown beside it, which AWS would have texted to the phone.",
  );
  expect(plain(sandboxSentence([p("a")], "us-east-1"))).toStartWith("1 number in the SMS sandbox in us-east-1, pending. A pending number");
});

test("the account's sandbox status and a language's name", () => {
  expect(sandboxWords(true)).toBe("In the SMS sandbox");
  expect(sandboxWords(false)).toBe("Out of the SMS sandbox");
  expect(sandboxWords(undefined)).toBe("Reading…");
  expect(languageName("en-GB")).toBe("English (UK)");
  expect(languageName("xx-XX")).toBe("xx-XX");
  expect(languageName(null)).toBe("");
});
