// IAM's delegation requests and account settings, against a doze-cloud of the test's own (outbound federation is the account's, so a
// browser's run must not see another's): a request made with the real AWS CLI is opened from its ConsoleDeepLink, taken, sent for
// approval, accepted and finalized through its page's dialogs, then listed and counted; the dashboard enables outbound federation,
// gets a token and reads its claims, disables it, and saves account properties.
import { LISTEN_PORT } from "../global-setup";
import { aws, start, type Running } from "../server";
import { expect, test } from "./fixtures";

let server: Running;
const cli = (args: string[]) => {
  const r = aws(server.endpoint, args);
  expect(r.code, `${args.join(" ")}: ${r.out}`).toBe(0);
  return r.out;
};

test.describe.configure({ mode: "serial" });

test.beforeAll(async ({ browserName }) => {
  const at = { firefox: 0, webkit: 2, chromium: 4 }[browserName] ?? 6;
  server = await start(LISTEN_PORT + 30 + at, LISTEN_PORT + 31 + at);
});
test.afterAll(async () => {
  await server.stop();
});

test("a delegation request goes from its link to finalized through its page", async ({ page }) => {
  const topic = (JSON.parse(cli(["sns", "create-topic", "--name", "partner"])) as { TopicArn: string }).TopicArn;
  const made = JSON.parse(cli(["iam", "create-delegation-request", "--description", "Read the reports bucket", "--requestor-workflow-id", "workflow-e2e", "--notification-channel", topic, "--session-duration", "900", "--request-message", "For the nightly export", "--permissions", JSON.stringify({ PolicyTemplateArn: "arn:aws:iam::aws:delegation-template/reports", Parameters: [{ Name: "BucketName", Values: ["reports"], Type: "stringList" }] })])) as { DelegationRequestId: string; ConsoleDeepLink: string };
  const id = made.DelegationRequestId;

  // Not taken yet: the list leaves it out and says how to reach it.
  await page.goto(`${server.console}/resources/iam/delegation-requests`);
  await expect(page.getByTestId("list-empty")).toContainText("open it from the link its provider sends you");

  // The link a provider hands out opens the request's page in the console.
  await page.goto(made.ConsoleDeepLink);
  await expect(page).toHaveURL(`${server.console}/resources/iam/delegation-requests/${id}`);
  await expect(page.locator("h1").first()).toHaveText("Read the reports bucket");
  await expect(page.getByTestId("detail-id")).toHaveText(id);
  await expect(page.getByTestId("detail-state")).toHaveAttribute("data-state", "UNASSIGNED");
  await expect(page.getByTestId("detail-summary")).toContainText("asks for temporary access");
  await expect(page.getByTestId("fact-owner")).toHaveText("Nobody yet");
  await expect(page.getByTestId("fact-template")).toContainText("delegation-template/reports");
  await expect(page.getByRole("table", { name: "Template parameters" })).toContainText("BucketName");

  const act = async (button: string, state: string, notes?: string) => {
    await page.getByTestId(`act-${button}`).click();
    const dialog = page.getByTestId("delegation-action");
    await expect(dialog).toBeVisible();
    if (notes !== undefined) {
      await dialog.getByTestId("delegation-notes").fill(notes);
      await expect(dialog.getByTestId("delegation-action-call")).toContainText(notes);
    }
    await dialog.getByTestId("delegation-action-save").click();
    await expect(dialog).toHaveCount(0);
    await expect(page.getByTestId("detail-state")).toHaveAttribute("data-state", state);
  };
  await act("associate", "ASSIGNED");
  await expect(page.getByTestId("fact-owner")).toContainText(`arn:aws:iam::${server.account}:root`);
  await act("update", "PENDING_APPROVAL", "Fine for the nightly export");
  await act("accept", "ACCEPTED");
  await expect(page.getByTestId("fact-approver")).toContainText(`arn:aws:iam::${server.account}:root`);
  await act("send", "FINALIZED");
  await expect(page.getByTestId("state-card")).toContainText("exchange token was sent");
  await expect(page.getByTestId("act-reject")).toHaveCount(0);
  await page.getByRole("tab", { name: "Messages" }).click();
  await expect(page.getByTestId("fact-notes")).toHaveText("Fine for the nightly export");

  // Owned now: listed with its state, and counted on the dashboard.
  await page.goto(`${server.console}/resources/iam/delegation-requests`);
  await expect(page.getByRole("table", { name: "Delegation requests" })).toContainText(id);
  await expect(page.getByTestId("list-sentence")).toContainText("1 delegation request owned");
  await page.goto(`${server.console}/resources/iam`);
  await expect(page.getByTestId("count-delegation-requests-n")).toHaveText("1 owned in this account");
});

test("the dashboard turns outbound federation on, gets a token, turns it off, and keeps properties", async ({ page }) => {
  await page.goto(`${server.console}/resources/iam`);
  const card = page.getByTestId("outbound-card");
  await expect(card.getByTestId("outbound-never")).toBeVisible();
  await card.getByTestId("outbound-enable").click();
  await page.getByTestId("outbound-switch-save").click();
  await expect(card.getByTestId("outbound-state")).toHaveText("Enabled");
  await expect(card.getByTestId("outbound-jwks")).toContainText("/.well-known/jwks.json");
  const issuer = (await card.getByTestId("outbound-issuer").locator("code").textContent()) ?? "";
  expect(issuer).toContain(`${server.endpoint}/_doze/sts/issuer/`);
  const jwks = (await (await fetch(`${issuer}/.well-known/jwks.json`)).json()) as { keys: { alg: string }[] };
  expect(jwks.keys.map((k) => k.alg).sort()).toEqual(["ES384", "RS256"]);

  await card.getByTestId("outbound-token").click();
  const dialog = page.getByTestId("web-token");
  await dialog.getByTestId("token-alg-RS256").click();
  await expect(dialog.getByTestId("web-token-call")).toContainText('"SigningAlgorithm": "RS256"');
  await dialog.getByTestId("web-token-save").click();
  await expect(dialog.getByTestId("token-header")).toContainText('"alg": "RS256"');
  await expect(dialog.getByTestId("token-claims")).toContainText(`"sub": "arn:aws:iam::${server.account}:root"`);
  await expect(dialog.getByTestId("token-claims")).toContainText('"aud": "my-service"');
  await page.keyboard.press("Escape");
  await expect(dialog).toHaveCount(0);

  await card.getByTestId("outbound-disable").click();
  await page.getByTestId("outbound-switch-save").click();
  await expect(card.getByTestId("outbound-state")).toHaveText("Disabled");
  await expect(card.getByTestId("outbound-off-note")).toBeVisible();

  const props = page.getByTestId("properties-card");
  await expect(props.getByTestId("properties-none")).toBeVisible();
  await props.getByTestId("properties-add").click();
  const edit = page.getByTestId("properties-edit");
  await edit.getByTestId("properties-namespace").fill("billing");
  await edit.locator('[data-testid="properties-rows"] input').nth(0).fill("team");
  await edit.locator('[data-testid="properties-rows"] input').nth(1).fill("market");
  await expect(edit.getByTestId("properties-edit-call")).toContainText('"billing/team": "market"');
  await edit.getByTestId("properties-edit-save").click();
  await expect(edit).toHaveCount(0);
  await expect(props.getByRole("table", { name: "Account properties" })).toContainText("market");
  expect(JSON.parse(cli(["iam", "get-account-properties"]))).toEqual({ Properties: { "billing/team": "market" } });
});
