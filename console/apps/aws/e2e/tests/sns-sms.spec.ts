// SNS's Text messaging (SMS) page against a real doze-cloud (one per browser, with its own data): the account's place in the SMS sandbox and
// its origination numbers, a number added in the console and verified with the one-time password the page shows (the same one SNS serves
// at /_doze/sns/DozeSmsSandbox, since no SMS is sent), a wrong password refused, a number added with the AWS CLI, and a delete.
import type { Page } from "@playwright/test";
import { aws, start, type Running } from "../server";
import { expect, test } from "./fixtures";

const BASE = Number(process.env.E2E_BASE_PORT ?? 46300);
const at = (b: string) => BASE + ({ firefox: 10, webkit: 20, chromium: 30 }[b] ?? 40);

test.describe.configure({ mode: "serial" });

let server: Running;
const cli = (args: string[]) => {
  const r = aws(server.endpoint, args);
  expect(r.code, `${args.join(" ")}: ${r.out}`).toBe(0);
  return r.out;
};
const listed = () => (JSON.parse(cli(["sns", "list-sms-sandbox-phone-numbers"])) as { PhoneNumbers: { PhoneNumber: string; Status: string }[] }).PhoneNumbers;
/** The password SNS keeps for `number`, read where a test reads it: the gateway's doze-only address. */
async function password(number: string): Promise<string> {
  const view = (await (await fetch(`${server.endpoint}/_doze/sns/DozeSmsSandbox?Region=us-east-1`)).json()) as { PhoneNumbers: { PhoneNumber: string; OneTimePassword: string }[] };
  return view.PhoneNumbers.find((n) => n.PhoneNumber === number)?.OneTimePassword ?? "";
}
const open = async (page: Page) => {
  await page.goto(`${server.console}/resources/sns/sms-sandbox`);
  await expect(page.locator("h1").first()).toHaveText("Text messaging (SMS)");
};

test.beforeAll(async ({ browserName }) => {
  server = await start(at(browserName), at(browserName) + 1);
});
test.afterAll(async () => {
  await server.stop();
});

test("an empty sandbox says so, and the account is in it with no origination numbers", async ({ page }) => {
  await open(page);
  await expect(page.getByTestId("sns-tab-sms-sandbox")).toHaveAttribute("aria-current", "page");
  await expect(page.getByTestId("sms-status")).toHaveText("In the SMS sandbox");
  await expect(page.getByTestId("sms-origination")).toContainText("None");
  await expect(page.getByTestId("sms-origination")).toContainText("a local account has no phone numbers of its own");
  await expect(page.getByTestId("list-sentence")).toHaveText("No destination phone numbers in the SMS sandbox in us-east-1: ListSMSSandboxPhoneNumbers returned an empty list.");
  await expect(page.getByTestId("list-empty")).toContainText("No sandbox phone numbers");
  await expect(page.getByTestId("sms-note")).toContainText("GET /_doze/sns/DozeSmsSandbox?Region=us-east-1");
});

test("a number added in the console is verified with the password the page shows, after a wrong one is refused", async ({ page, refusals }) => {
  await open(page);
  await page.getByTestId("sms-add").click();
  const add = page.getByTestId("sms-add-dialog");
  await page.getByTestId("sms-number").fill("4255550100");
  await expect(page.getByTestId("sms-number-problem")).toContainText("Start with a plus sign");
  await expect(page.getByTestId("sms-add-submit")).toBeDisabled();
  await page.getByTestId("sms-number").fill("+1 425 555 0100");
  await expect(page.getByTestId("sms-number-problem")).toHaveCount(0);
  await page.getByTestId("sms-add-submit").click();
  await expect(add).toHaveCount(0);
  expect(listed()).toEqual([{ PhoneNumber: "+14255550100", Status: "Pending" }]);

  // Verify opens over the list at once, with the password SNS keeps for the number.
  const verify = page.getByTestId("sms-verify-dialog");
  await expect(verify).toBeVisible();
  const code = await password("+14255550100");
  expect(code).toMatch(/^\d{6}$/);
  await expect(page.getByTestId("sms-verify-code")).toContainText(code);
  await expect(page.getByTestId(`code-+14255550100`)).toContainText(code);

  refusals.allow(/400 POST .*\/sns\/sms-sandbox\/op\/VerifySMSSandboxPhoneNumber$/);
  await page.getByTestId("sms-code").fill(code === "000000" ? "111111" : "000000");
  await page.getByTestId("sms-verify-submit").click();
  await expect(page.getByTestId("sms-verify-error")).toContainText("VerificationException");
  await page.getByTestId("sms-verify-fill").click();
  await expect(page.getByTestId("sms-code")).toHaveValue(code);
  await page.getByTestId("sms-verify-submit").click();
  await expect(verify).toHaveCount(0);
  await expect(page.getByTestId("sms-verified-banner")).toContainText("+14255550100 verified.");
  await expect(page.getByRole("row", { name: /\+14255550100/ })).toContainText("Verified");
  expect(listed()).toEqual([{ PhoneNumber: "+14255550100", Status: "Verified" }]);
  await expect(page.getByTestId("list-sentence")).toHaveText("1 number in the SMS sandbox in us-east-1, verified.");
});

test("a number added with the AWS CLI shows its password, and a delete takes it out of the sandbox", async ({ page }) => {
  cli(["sns", "create-sms-sandbox-phone-number", "--phone-number", "+447700900123", "--language-code", "en-GB"]);
  await open(page);
  const code = await password("+447700900123");
  await expect(page.getByTestId("code-+447700900123")).toContainText(code);
  await expect(page.getByRole("row", { name: /\+447700900123/ })).toContainText("English (UK)");
  await expect(page.getByTestId("list-sentence")).toContainText("1 verified and 1 pending");
  // A verified number cannot be verified again; a pending one can.
  await page.getByTestId("choose-+14255550100").click();
  await expect(page.getByTestId("sms-verify")).toBeDisabled();
  await page.getByTestId("choose-+447700900123").click();
  await expect(page.getByTestId("sms-verify")).toBeEnabled();

  await page.getByTestId("sms-delete").click();
  const dialog = page.getByTestId("sms-delete-dialog");
  await expect(dialog).toContainText("The pending number +447700900123 leaves the SMS sandbox.");
  await page.getByTestId("sms-delete-dialog-submit").click();
  await expect(dialog).toHaveCount(0);
  await expect(page.getByTestId("sms-deleted-banner")).toContainText("+447700900123 deleted.");
  await expect(page.getByRole("row", { name: /\+447700900123/ })).toHaveCount(0);
  expect(listed().map((n) => n.PhoneNumber)).toEqual(["+14255550100"]);
});
