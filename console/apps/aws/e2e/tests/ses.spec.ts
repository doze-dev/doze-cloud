// The SES pages against a real doze-aws per browser, seeded as the "shop" world with the real AWS CLI: the sent mail and its
// filters, one message (its HTML in a sandboxed frame with remote images blocked until asked for, its attachment, a bounce made
// to happen), the account, a template's preview, and the generic pages of identities, configuration sets and the suppression list.
import { expect, test } from "./fixtures";
import { start, type Running } from "../server";
import { portsFor } from "./kmsetc-kit";
import { seedSes } from "./ses-seed";

test.describe.configure({ mode: "serial" });

const BASE = Number(process.env.E2E_SES_BASE_PORT ?? 46400);
let server: Running;

test.beforeAll(async ({ browserName }) => {
  const [l] = portsFor(browserName, 0);
  const shift = BASE - 46200;
  server = await start(l + shift, l + shift + 1);
  seedSes(server.endpoint);
});
test.afterAll(async () => {
  await server.stop();
});

const sentRows = (page: import("@playwright/test").Page) => page.getByRole("table", { name: "Sent mail" }).locator("tbody tr[data-row]");

test("the sent mail lists what the app sent, newest first, and filters it", async ({ page }) => {
  await page.goto(`${server.console}/resources/ses`);
  await expect(page.locator("h1").first()).toHaveText("SES");
  await expect(sentRows(page)).toHaveCount(5);
  await expect(sentRows(page).first()).toContainText("Spring offers");
  await expect(sentRows(page).first()).toContainText("Complaint");
  await expect(page.getByRole("table", { name: "Sent mail" })).toContainText("Bounced");
  await page.getByTestId("filter-subject").fill("verify");
  await expect(sentRows(page)).toHaveCount(1);
  await expect(sentRows(page).first()).toContainText("ann@example.com");
  await page.getByTestId("filter-subject").fill("");
  await page.getByTestId("filter-to").fill("*@simulator.amazonses.com");
  await expect(sentRows(page)).toHaveCount(2);
});

/** A one-pixel PNG: the shop's logo, served in place of the network. */
const PIXEL = Buffer.from("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR4nGNg+M9QDwADgQGAWjR9awAAAABJRU5ErkJggg==", "base64");

test("a message shows its HTML in a sandboxed frame, remote images blocked until asked for", async ({ page }) => {
  let asked = 0;
  await page.route("https://cdn.shop.example/**", (r) => {
    asked += 1;
    return r.fulfill({ body: PIXEL, contentType: "image/png" });
  });
  await page.goto(`${server.console}/resources/ses`);
  await page.getByRole("link", { name: "Order #1042 confirmed" }).click();
  await expect(page.locator("h1").first()).toHaveText("Order #1042 confirmed");
  const frame = page.getByTestId("mail-frame");
  await expect(frame).toHaveAttribute("sandbox", "allow-popups allow-popups-to-escape-sandbox");
  await expect(page.frameLocator('[data-testid="mail-frame"]').locator("h1")).toHaveText("Thank you, Carol");
  await expect(frame).not.toHaveAttribute("src", /images=yes/);
  await expect(page.getByTestId("images-blocked")).toContainText("One image from the network is blocked");
  expect(asked, "no image asked for before the click").toBe(0);
  await page.getByTestId("images-show").click();
  await expect.poll(() => asked).toBe(1);
  await expect(page.getByTestId("mail-frame")).toHaveAttribute("src", /images=yes/);
  await expect(page.getByTestId("images-blocked")).toHaveCount(0);
  await expect(page.getByTestId("attachments")).toContainText("invoice-1042.pdf");
  await page.getByTestId("view-text").click();
  await expect(page.getByTestId("mail-text")).toContainText("Order #1042 is confirmed");
  await page.getByTestId("view-raw").click();
  await expect(page.getByTestId("mail-raw")).toContainText("Content-Disposition: attachment");
});

test("a frame's own answer runs no script and asks nothing of the network", async ({ page, request }) => {
  await page.goto(`${server.console}/resources/ses`);
  await page.getByRole("link", { name: "Order #1042 confirmed" }).click();
  const src = await page.getByTestId("mail-frame").getAttribute("src");
  const res = await request.get(`${server.console}${src}`);
  const csp = res.headers()["content-security-policy"] ?? "";
  expect(csp).toContain("sandbox allow-popups");
  expect(csp).not.toContain("allow-scripts");
  expect(csp).toContain("default-src 'none'");
  expect(csp).toContain("img-src data:;");
  expect(res.headers()["x-frame-options"]).toBe("SAMEORIGIN");
});

test("a bounce made to happen joins the events and the suppression list", async ({ page }) => {
  await page.goto(`${server.console}/resources/ses`);
  await page.getByRole("link", { name: "Verify your address" }).click();
  await expect(page.getByTestId("event-list")).toContainText("Delivery");
  await page.getByTestId("simulate-bounce").click();
  await expect(page.getByTestId("event-list")).toContainText("Bounce");
  await expect(page.getByTestId("event-list")).toContainText("5.1.1");
  await page.goto(`${server.console}/resources/ses/suppressed`);
  await expect(page.getByRole("table")).toContainText("ann@example.com");
  await expect(page.getByRole("table")).toContainText("dave@example.com");
});

test("the account says whether it sends, its sandbox and its quota", async ({ page }) => {
  await page.goto(`${server.console}/resources/ses?tab=account`);
  await expect(page.getByTestId("fact-sandbox")).toHaveText("Off: any recipient is accepted");
  await expect(page.getByTestId("sending-switch")).toHaveAttribute("data-state", "checked");
  await expect(page.getByTestId("suppress-BOUNCE")).toHaveAttribute("data-state", "checked");
});

test("a template's preview renders as SES does, and says what the data lacks", async ({ page, refusals }) => {
  refusals.allow(/TestRenderEmailTemplate/);
  await page.goto(`${server.console}/resources/ses/templates/order-shipped?tab=preview`);
  await expect(page.getByTestId("render-subject")).toHaveText("Your order order is on its way");
  await page.getByTestId("template-data").fill(JSON.stringify({ name: "Bob", order: "#7", items: ["Tea", "Jam"], gift: true }));
  await expect(page.getByTestId("render-subject")).toHaveText("Your order #7 is on its way");
  await expect(page.frameLocator('[data-testid="render-html"]').locator("li")).toHaveText(["Tea", "Jam"]);
  await expect(page.getByTestId("render-text")).toContainText("- Jam");
  await page.getByTestId("template-data").fill("{}");
  await expect(page.getByTestId("render-refused")).toContainText("is not present in the rendering data");
});

test("identities and configuration sets have their pages", async ({ page }) => {
  await page.goto(`${server.console}/resources/ses/identities`);
  await expect(page.getByRole("table")).toContainText("shop.example");
  await expect(page.getByRole("table")).toContainText("Verified");
  await page.goto(`${server.console}/resources/ses/configuration-sets/transactional`);
  await expect(page.locator("main")).toContainText(`arn:aws:sns:us-east-1:${server.account}:ses-events`);
});
