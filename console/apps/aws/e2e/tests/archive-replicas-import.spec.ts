// What three newer behaviours look like in the console, in a real browser against a real doze-cloud seeded with the AWS CLI: an
// archived S3 object restored from its page, a DynamoDB table's replicas, and a CloudFormation change set that imports a resource
// that already exists. With SHOTS_DIR=<dir> the chromium run saves each page, light and dark, and at a narrow width.
import { mkdirSync, mkdtempSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import type { Page } from "@playwright/test";
import { aws, start, type Running } from "../server";
import { expect, test } from "./fixtures";

const SHOTS = process.env.SHOTS_DIR;
const BASE = Number(process.env.E2E_BASE_PORT ?? 45200);
const at = (b: string) => BASE + ({ firefox: 10, webkit: 20, chromium: 30 }[b] ?? 40);

test.describe.configure({ mode: "serial" });

let server: Running;
let browserKind = "";
const cli = (args: string[]) => {
  const r = aws(server.endpoint, args);
  expect(r.code, `${args.join(" ")}: ${r.out}`).toBe(0);
  return r.out;
};

/** The page as a person sees it: light, dark, and 1024 px wide; Chromium only. */
async function shot(page: Page, name: string) {
  if (!SHOTS || browserKind !== "chromium") return;
  mkdirSync(SHOTS, { recursive: true });
  await page.evaluate(() => document.fonts.ready);
  await page.waitForTimeout(300);
  await page.screenshot({ path: join(SHOTS, `${name}.light.png`), fullPage: true });
  await page.evaluate(() => document.documentElement.classList.add("dark"));
  await page.waitForTimeout(250);
  await page.screenshot({ path: join(SHOTS, `${name}.dark.png`), fullPage: true });
  await page.evaluate(() => document.documentElement.classList.remove("dark"));
  await page.setViewportSize({ width: 1024, height: 900 });
  await page.waitForTimeout(250);
  await page.screenshot({ path: join(SHOTS, `${name}.narrow.png`), fullPage: true });
  await page.setViewportSize({ width: 1440, height: 900 });
}

test.beforeAll(async ({ browserName }) => {
  browserKind = browserName;
  server = await start(at(browserName), at(browserName) + 1);
});
test.afterAll(async () => {
  await server.stop();
});

test("an archived object shows where its restore stands, and Restore makes a readable copy", async ({ page }) => {
  const dir = mkdtempSync(join(tmpdir(), "archive-"));
  const body = join(dir, "ledger.csv");
  writeFileSync(body, "day,total\n2026-12-01,12\n");
  cli(["s3api", "create-bucket", "--bucket", "cold-ledgers"]);
  cli(["s3api", "put-object", "--bucket", "cold-ledgers", "--key", "2025/ledger.csv", "--body", body, "--storage-class", "DEEP_ARCHIVE"]);
  await page.goto(`${server.console}/resources/s3/buckets/cold-ledgers?do=object&key=2025/ledger.csv`);
  const card = page.getByTestId("object-archive");
  await expect(page.getByText("Glacier Deep Archive").first()).toBeVisible();
  await expect(page.getByTestId("restore-status")).toHaveText("Not restored");
  await expect(card).toContainText("Stored, not applied locally");
  await shot(page, "s3-object-archived");

  await page.getByTestId("object-restore").click();
  const dialog = page.getByTestId("restore-dialog");
  await expect(dialog).toBeVisible();
  await expect(page).toHaveURL(/dialog=restore/);
  await page.getByTestId("restore-days").fill("0");
  await expect(page.getByTestId("restore-days-problem")).toBeVisible();
  await expect(page.getByTestId("restore-submit")).toBeDisabled();
  await page.getByTestId("restore-days").fill("3");
  await page.getByTestId("restore-tier-Bulk").click();
  await shot(page, "s3-object-restore-dialog");
  await page.getByTestId("restore-submit").click();
  await expect(dialog).toHaveCount(0);
  await expect(page.getByTestId("restore-status")).toHaveText("Restored copy available");
  await expect(card).toContainText("GMT");
  await expect(page.getByTestId("object-restore")).toHaveText("Extend restore");
  await shot(page, "s3-object-restored");
  // The copy is readable now, as S3 reads it.
  expect(cli(["s3api", "head-object", "--bucket", "cold-ledgers", "--key", "2025/ledger.csv"])).toContain('ongoing-request=\\"false\\"');
});

test("a table with replicas lists them and says they are not replicated locally", async ({ page }) => {
  cli(["dynamodb", "create-table", "--table-name", "carts", "--billing-mode", "PAY_PER_REQUEST", "--attribute-definitions", "AttributeName=pk,AttributeType=S", "--key-schema", "AttributeName=pk,KeyType=HASH"]);
  cli(["dynamodb", "update-table", "--table-name", "carts", "--replica-updates", JSON.stringify([{ Create: { RegionName: "eu-west-1" } }, { Create: { RegionName: "ap-southeast-2", TableClassOverride: "STANDARD_INFREQUENT_ACCESS" } }])]);
  await page.goto(`${server.console}/resources/dynamodb/tables/carts`);
  const card = page.getByTestId("table-replicas");
  await expect(card).toContainText("Replicas (2)");
  await expect(card).toContainText("eu-west-1");
  await expect(card).toContainText("Standard-IA");
  await expect(card).toContainText("Eventual consistency (MREC)");
  await expect(card).toContainText("Not replicated locally");
  await shot(page, "dynamodb-table-replicas");
});

test("a change set made with ImportExistingResources shows the resource it adopts", async ({ page }) => {
  const url = JSON.parse(cli(["sqs", "create-queue", "--queue-name", "orders-intake"])).QueueUrl as string;
  const template = { Resources: { Intake: { Type: "AWS::SQS::Queue", DeletionPolicy: "Retain", Properties: { QueueName: "orders-intake" } } } };
  cli(["cloudformation", "create-change-set", "--stack-name", "orders", "--change-set-name", "adopt-intake", "--change-set-type", "CREATE", "--import-existing-resources", "--template-body", JSON.stringify(template)]);
  await page.goto(`${server.console}/resources/cloudformation/stacks/orders?do=changeset&name=adopt-intake`);
  const changes = page.getByTestId("changes");
  await expect(changes).toContainText("Import");
  await expect(changes).toContainText("An Import row adopts a resource that already exists");
  await expect(changes).toContainText(url);
  await expect(page.getByTestId("changeset-overview")).toContainText("Import existing resources");
  await expect(page.getByTestId("executes")).toContainText("IMPORT_COMPLETE");
  await shot(page, "cloudformation-changeset-import");
});
