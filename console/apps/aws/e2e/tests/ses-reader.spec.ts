// SES's mail reader and its relay against a real doze-cloud per browser, relaying to an SMTP catcher this spec runs: the search
// (subjects, senders, recipients; never bodies), live arrival without moving the message open, Open latest, this browser's "new"
// counts, the chip on a scrolled list, j and k, the 1024-pixel layout, and Send test email's outcomes (relayed, not on the
// allowlist, the login refused).
import { mkdtempSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import type { Page } from "@playwright/test";
import { aws, start, type Running } from "../server";
import { expect, test } from "./fixtures";
import { portsFor } from "./kmsetc-kit";
import { FROM, seedSes } from "./ses-seed";
import { type Catcher, catcher } from "./smtp-catcher";

test.describe.configure({ mode: "serial" });

const BASE = Number(process.env.E2E_SES_READER_BASE_PORT ?? 46500);
let server: Running;
let smtp: Catcher;

const send = (to: string, subject: string) => {
  const r = aws(server.endpoint, ["sesv2", "send-email", "--from-email-address", FROM, "--destination", `ToAddresses=${to}`, "--content", `Simple={Subject={Data="${subject}"},Body={Text={Data="Hello"}}}`]);
  expect(r.code, r.out).toBe(0);
};

test.beforeAll(async ({ browserName }) => {
  const [l] = portsFor(browserName, 0);
  const shift = BASE - 46200;
  smtp = await catcher("e2e@example.net", "right-password");
  const dir = mkdtempSync(join(tmpdir(), "ses-relay-"));
  const password = join(dir, "smtp-password");
  writeFileSync(password, "right-password\n");
  server = await start(l + shift, l + shift + 1, {
    args: ["--ses-relay-host", "127.0.0.1", "--ses-relay-port", String(smtp.port), "--ses-relay-tls", "none", "--ses-relay-username", "e2e@example.net", "--ses-relay-password-file", password, "--ses-relay-allow", "me+*@gmail.com"],
  });
  seedSes(server.endpoint);
  // A newsletter list long enough to scroll.
  for (let i = 1; i <= 14; i++) send("news@example.org", `Weekly news ${i}`);
});
test.afterAll(async () => {
  await server.stop();
  await smtp.stop();
});

const rows = (page: Page) => page.getByTestId("message-row");
const row = (page: Page, subject: string) => rows(page).filter({ has: page.getByText(subject, { exact: true }) });

test("the search finds subjects, senders and recipients (Cc included), and never a body", async ({ page }) => {
  await page.goto(`${server.console}/resources/ses`);
  await expect(rows(page).first()).toBeVisible();
  await page.keyboard.press("/");
  await expect(page.getByTestId("mail-search")).toBeFocused();
  await page.keyboard.type("1042");
  await expect(page.getByTestId("list-heading")).toContainText("1 result");
  await expect(page.getByTestId("list-heading")).toContainText("for “1042”");
  await expect(page).toHaveURL(/q=(%22)?1042/);
  await expect(row(page, "Order #1042 confirmed").getByTestId("match").first()).toHaveText("1042");
  await expect(page.getByTestId("search-note")).toHaveText("Searches subjects, senders and recipients. The text of a message is not searched.");
  await expect(page.getByTestId("forget")).toContainText("Delete these 1");
  // Every message is from orders@shop.example: a sender matches.
  await page.getByTestId("mail-search").fill("ORDERS@shop");
  await expect(page.getByTestId("list-heading")).toContainText("20 results");
  await page.getByTestId("mail-search").fill("carol");
  await expect(rows(page)).toHaveCount(2);
  await expect(row(page, "Welcome to Shop")).toHaveCount(1);
  // "warehouse" is only in a template's body.
  await page.getByTestId("mail-search").fill("warehouse");
  await expect(page.getByTestId("list-none")).toHaveText("No message matches.");
});

test("new mail arrives at the top without moving the message open, and Open latest opens it", async ({ page }) => {
  await page.goto(`${server.console}/resources/ses?to=ann%40example.com`);
  await row(page, "Verify your address").click();
  await expect(page.getByTestId("pane-subject")).toHaveText("Verify your address");
  send("ann@example.com", "Your code is 482913");
  await expect(rows(page).first()).toContainText("Your code is 482913", { timeout: 8_000 });
  await expect(rows(page).first()).toHaveAttribute("data-new", "true");
  // It came in gently (a slide and a tint, both gone within 2 s).
  await expect(page.locator(".ses-arrived")).toHaveCount(1);
  await expect(page.locator(".ses-arrived")).toHaveCount(0, { timeout: 4_000 });
  await expect(page.getByTestId("pane-subject")).toHaveText("Verify your address");
  await expect(page.getByTestId("new-ann@example.com")).toHaveText("1 new");
  await page.getByTestId("open-latest").click();
  await expect(page.getByTestId("pane-subject")).toHaveText("Your code is 482913");
  await expect(rows(page).first()).not.toHaveAttribute("data-new", "true");
  await expect(page.getByTestId("new-ann@example.com")).toHaveCount(0);
});

test("new is this browser's: what came before the first visit is not new, and an opened message stays read", async ({ page }) => {
  await page.goto(`${server.console}/resources/ses`);
  await expect(rows(page).first()).toBeVisible();
  await expect(page.locator('[data-testid="message-row"][data-new="true"]')).toHaveCount(0);
  send("carol@example.com", "Your parcel is out for delivery");
  await expect(page.getByTestId("new-everyone")).toHaveText("1 new", { timeout: 8_000 });
  await expect(page.getByTestId("new-carol@example.com")).toHaveText("1 new");
  await row(page, "Your parcel is out for delivery").click();
  await page.reload();
  await expect(row(page, "Your parcel is out for delivery")).not.toHaveAttribute("data-new", "true");
  expect(await page.evaluate(() => localStorage.getItem("doze-aws.ses.seen"))).toContain("opened");
});

test("a list scrolled down keeps its place, and a chip says what came in above", async ({ page }) => {
  await page.goto(`${server.console}/resources/ses?to=news%40example.org`);
  await expect(rows(page)).toHaveCount(14);
  const scroll = page.getByTestId("message-scroll");
  await scroll.evaluate((el) => el.scrollTo({ top: el.scrollHeight }));
  const before = await row(page, "Weekly news 1").boundingBox();
  send("news@example.org", "Weekly news 15");
  await expect(page.getByTestId("new-chip")).toHaveText(/1 new message/, { timeout: 8_000 });
  const after = await row(page, "Weekly news 1").boundingBox();
  expect(Math.abs((after?.y ?? 0) - (before?.y ?? 0)), "what is on screen stays put").toBeLessThan(4);
  await page.getByTestId("new-chip").click();
  await expect(page.getByTestId("new-chip")).toHaveCount(0);
  await expect(row(page, "Weekly news 15")).toBeInViewport();
});

test("j and k move through the list", async ({ page }) => {
  await page.goto(`${server.console}/resources/ses?to=news%40example.org`);
  await expect(page.getByTestId("rail-keys")).toContainText("move");
  await expect(rows(page).first()).toHaveAttribute("aria-current", "true");
  await page.keyboard.press("j");
  await expect(rows(page).nth(1)).toHaveAttribute("aria-current", "true");
  await page.keyboard.press("j");
  await page.keyboard.press("k");
  await expect(rows(page).nth(1)).toHaveAttribute("aria-current", "true");
  await expect(page.getByTestId("pane-subject")).toHaveText(/Weekly news/);
});

test("at 1024 pixels the recipients are a picker above the list", async ({ page }) => {
  await page.setViewportSize({ width: 1024, height: 768 });
  await page.goto(`${server.console}/resources/ses`);
  await expect(page.getByTestId("recipients")).toBeHidden();
  await expect(page.getByTestId("recipient-picker")).toBeVisible();
  await page.getByTestId("recipient-select").click();
  await page.getByRole("option", { name: /bob@example\.com/ }).click();
  await expect(page.getByTestId("recipient-select")).toContainText("bob@example.com");
  await expect(page.getByTestId("list-heading")).toBeHidden();
  await expect(rows(page)).toHaveCount(2);
  await expect(page.getByTestId("pane-subject")).toBeVisible();
});

test("the relay card shows the settings, never the password", async ({ page }) => {
  await page.goto(`${server.console}/resources/ses?tab=account`);
  await expect(page.getByTestId("relay-state")).toHaveText("On");
  await expect(page.getByTestId("relay-server")).toHaveText(`127.0.0.1:${smtp.port}`);
  await expect(page.getByTestId("relay-password")).toHaveText("Set (never shown)");
  await expect(page.getByTestId("relay-card")).not.toContainText("right-password");
  await expect(page.getByTestId("relay-allow")).toContainText("me+*@gmail.com");
  await expect(page.getByTestId("relay-where")).toContainText("doze-cloud-aws.toml");
});

async function sendTest(page: Page, to: string) {
  await page.getByTestId("test-to").fill(to);
  await page.getByTestId("test-send").click();
}

test("Send test email says what became of the copy: relayed, not on the allowlist, or refused", async ({ page }) => {
  await page.goto(`${server.console}/resources/ses?tab=account`);
  await page.getByTestId("send-test").click();
  const dialog = page.getByTestId("send-test-dialog");
  await expect(dialog).toBeVisible();
  await expect(page.getByTestId("test-subject")).toHaveValue("Test from doze-cloud");
  await page.getByTestId("test-to").fill("me+test@gmail.com");
  await expect(page.getByTestId("test-to-hint")).toContainText("Matches me+*@gmail.com");
  await page.getByTestId("test-send").click();
  await expect(page.getByTestId("test-outcome")).toHaveAttribute("data-state", "sent", { timeout: 15_000 });
  await expect(page.getByTestId("test-chain")).toContainText("relay: sent");
  expect(smtp.caught.at(-1)?.to).toEqual(["me+test@gmail.com"]);
  expect(smtp.caught.at(-1)?.data).toContain("If you can read this, the relay works.");

  await page.getByTestId("test-again").click();
  await page.getByTestId("test-to").fill("sam@other.example");
  await expect(page.getByTestId("test-to-hint")).toContainText("Not on the allowlist");
  await sendTest(page, "sam@other.example");
  await expect(page.getByTestId("test-outcome")).toHaveAttribute("data-state", "skipped", { timeout: 15_000 });
  await expect(page.getByTestId("test-outcome")).toContainText("Add a pattern to ses-relay-allow");

  smtp.refuse = true;
  await page.getByTestId("test-again").click();
  await sendTest(page, "me+again@gmail.com");
  await expect(page.getByTestId("test-outcome")).toHaveAttribute("data-state", "failed", { timeout: 15_000 });
  await expect(page.getByTestId("test-outcome")).toContainText("The relay refused the copy: the server refused the login of e2e@example.net");
  smtp.refuse = false;

  await page.getByTestId("test-open").click();
  await expect(dialog).toBeHidden();
  await expect(page.getByTestId("pane-subject")).toHaveText("Test from doze-cloud");
  await page.goto(`${server.console}/resources/ses?tab=account`);
  await expect(page.getByTestId("relay-last")).toContainText("Failed");
});
