// The SES pages against a real doze-cloud per browser, seeded as the "shop" world with the real AWS CLI: the reader (who the mail
// went to, Cc and Bcc included), one message (its HTML in a sandboxed frame with remote images blocked until asked for, its attachment, a bounce made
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

const rows = (page: import("@playwright/test").Page) => page.getByTestId("message-row");
const row = (page: import("@playwright/test").Page, subject: string) => rows(page).filter({ hasText: subject });

test("the reader lists who the mail went to, and each one's messages newest first", async ({ page }) => {
  await page.goto(`${server.console}/resources/ses`);
  await expect(page.locator("h1").first()).toHaveText("SES");
  await expect(rows(page)).toHaveCount(6);
  await expect(rows(page).first()).toContainText("Spring offers");
  await expect(rows(page).first()).toContainText("Complaint");
  await expect(page.getByTestId("message-list")).toContainText("Bounced");
  await expect(page.getByTestId("recipient-everyone")).toContainText("6");
  // Cc and Bcc count as the recipient's own: carol has the order and a copy, bob his note and a blind copy.
  await expect(page.getByTestId("recipient-carol@example.com")).toContainText("2");
  await expect(page.getByTestId("recipient-bob@example.com")).toContainText("2");
  await expect(page.getByTestId("recipient-bounce@simulator.amazonses.com")).toContainText("mailbox simulator");
  await page.getByTestId("recipient-ann@example.com").click();
  await expect(page).toHaveURL(/to=ann%40example.com/);
  await expect(page.getByTestId("list-heading")).toContainText("ann@example.com");
  await expect(rows(page)).toHaveCount(2);
  await expect(rows(page).first()).toContainText("Welcome to Shop");
  // The newest of the list opens by itself, with the sender (one recipient's list says who sent each).
  await expect(page.getByTestId("pane-subject")).toHaveText("Welcome to Shop");
  await expect(rows(page).first()).toContainText("orders@shop.example");
  await expect(page.getByTestId("links-note")).toContainText("Finish setting up");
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
  await row(page, "Order #1042 confirmed").click();
  await expect(page.getByTestId("pane-subject")).toHaveText("Order #1042 confirmed");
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
  await row(page, "Order #1042 confirmed").click();
  await page.getByTestId("open-own-page").click();
  await expect(page.locator("h1").first()).toHaveText("Order #1042 confirmed");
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
  await row(page, "Verify your address").click();
  await expect(page.getByTestId("event-list")).toContainText("Delivered");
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

test("with the relay off the card says how to set it, and a test is kept here only", async ({ page }) => {
  await page.goto(`${server.console}/resources/ses?tab=account`);
  await expect(page.getByTestId("relay-state")).toHaveText("Off");
  await expect(page.getByTestId("relay-how")).toContainText("doze-cloud-aws.toml");
  await page.getByTestId("send-test").click();
  await expect(page.getByTestId("test-from")).toContainText("hello@shop.example");
  await page.getByTestId("test-to").fill("ann@example.com");
  await expect(page.getByTestId("test-to-hint")).toContainText("The relay is off");
  await page.getByTestId("test-send").click();
  await expect(page.getByTestId("test-outcome")).toHaveAttribute("data-state", "kept");
  await expect(page.getByTestId("test-outcome")).toContainText("Kept here only.");
  await page.getByTestId("test-done").click();
  await expect(page.getByTestId("send-test-dialog")).toBeHidden();
});

test("an identity's page shows the calls made with it", async ({ page }) => {
  await page.goto(`${server.console}/resources/ses/identities/shop.example`);
  await expect(page.getByTestId("recent-calls")).toContainText("SendEmail");
  await expect(page.getByTestId("recent-calls")).toContainText("CreateEmailIdentity");
});
