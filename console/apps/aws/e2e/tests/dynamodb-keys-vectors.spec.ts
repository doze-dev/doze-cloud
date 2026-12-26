// Multi-attribute keys of a global secondary index and vector indexes, against a real doze-cloud seeded with the real AWS CLI: the
// Indexes tab shows each key attribute with its role and place, the create-index form makes a key of several attributes, the item
// explorer queries one left to right, and Search vectors ranks the nearest items. In Chromium each page is photographed light, dark
// and 1024 px wide into SHOTS_DIR.
import { mkdirSync } from "node:fs";
import { join } from "node:path";
import type { Page } from "@playwright/test";
import { aws, type Running, start } from "../server";
import { expect, expectNoErrorAnswers, test } from "./fixtures";

const SHOTS = process.env.SHOTS_DIR ?? join(import.meta.dirname, "../../../../../shots-dynamodb");
const BASE = Number(process.env.E2E_BASE_PORT ?? 46300);
const at = (b: string) => BASE + ({ firefox: 10, webkit: 20, chromium: 30 }[b] ?? 40);
const T = "/resources/dynamodb/tables";

test.describe.configure({ mode: "serial" });

let server: Running;
let browserKind = "";
const cli = (args: string[]) => {
  const r = aws(server.endpoint, args);
  expect(r.code, `${args.join(" ")}: ${r.out}`).toBe(0);
  return r.out;
};

/** Light and dark at 1440 px, and light at 1024: the whole page, or (`dialog`) the window as a person sees it with the dialog open. */
async function shot(page: Page, name: string, dialog = false) {
  if (browserKind !== "chromium") return;
  mkdirSync(SHOTS, { recursive: true });
  await page.evaluate(() => document.fonts.ready);
  await page.waitForTimeout(250);
  for (const [width, theme] of [[1440, "light"], [1440, "dark"], [1024, "light"]] as const) {
    await page.setViewportSize({ width, height: 900 });
    await page.evaluate((dark) => document.documentElement.classList.toggle("dark", dark), theme === "dark");
    await page.waitForTimeout(250);
    if (!dialog) {
      const height = await page.evaluate(() => Math.max(document.documentElement.scrollHeight, window.innerHeight));
      await page.setViewportSize({ width, height });
      await page.waitForTimeout(150);
    }
    await page.screenshot({ path: join(SHOTS, `${name}.${width === 1024 ? "1024" : theme}.png`) });
  }
  await page.evaluate(() => document.documentElement.classList.remove("dark"));
  await page.setViewportSize({ width: 1440, height: 900 });
}

const s = (v: string) => ({ S: v });
const n = (v: string) => ({ N: v });
const L = (xs: number[]) => ({ L: xs.map((x) => n(String(x))) });

test.beforeAll(async ({ browserName }) => {
  browserKind = browserName;
  server = await start(at(browserName), at(browserName) + 1);
  const defs = [["pk", "S"], ["tid", "S"], ["region", "S"], ["bracket", "S"], ["round", "N"], ["cat", "S"]].flatMap(([a, t]) => [`AttributeName=${a},AttributeType=${t}`]);
  const gsi = { IndexName: "by-round", KeySchema: [{ AttributeName: "tid", KeyType: "HASH" }, { AttributeName: "region", KeyType: "HASH" }, { AttributeName: "bracket", KeyType: "RANGE" }, { AttributeName: "round", KeyType: "RANGE" }], Projection: { ProjectionType: "ALL" } };
  const vix = { IndexName: "by-look", VectorAttribute: { AttributeName: "look" }, Dimensions: 3, DistanceFunction: "COSINE", SearchSchema: [{ AttributeName: "cat", SearchSchemaElementType: "HASH" }], Projection: { ProjectionType: "INCLUDE", NonKeyAttributes: ["title"] } };
  cli(["dynamodb", "create-table", "--table-name", "matches", "--attribute-definitions", ...defs, "--key-schema", "AttributeName=pk,KeyType=HASH", "--billing-mode", "PAY_PER_REQUEST", "--global-secondary-indexes", JSON.stringify([gsi]), "--vector-indexes", JSON.stringify([vix])]);
  const rows = [
    { pk: s("m1"), tid: s("t1"), region: s("eu"), bracket: s("upper"), round: n("2"), cat: s("toys"), title: s("Kite"), look: L([1, 0, 0]) },
    { pk: s("m2"), tid: s("t1"), region: s("eu"), bracket: s("upper"), round: n("10"), cat: s("toys"), title: s("Yo-yo"), look: L([0.9, 0.1, 0]) },
    { pk: s("m3"), tid: s("t1"), region: s("eu"), bracket: s("lower"), round: n("1"), cat: s("toys"), title: s("Ball"), look: L([0, 1, 0]) },
    { pk: s("m4"), tid: s("t1"), region: s("us"), bracket: s("upper"), round: n("1"), cat: s("books"), title: s("Atlas"), look: L([1, 0, 0]) },
  ];
  cli(["dynamodb", "batch-write-item", "--request-items", JSON.stringify({ matches: rows.map((Item) => ({ PutRequest: { Item } })) })]);
});
test.afterAll(async () => {
  await server.stop();
});

test("the Indexes tab shows every key attribute with its role, and the vector index", async ({ page, refusals }) => {
  await page.goto(`${server.console}${T}/matches?tab=indexes`);
  await expect(page.locator("h1").first()).toHaveText("matches");
  const g = page.getByTestId("global-indexes");
  await expect(g.getByTestId("keys-partition")).toContainText("tid");
  await expect(g.getByTestId("keys-partition")).toContainText("region");
  await expect(g.getByTestId("keys-sort")).toContainText("round");
  await expect(g.getByTestId("keys-sort")).toContainText("Number");
  const v = page.getByTestId("vector-indexes");
  await expect(v).toContainText("by-look");
  await expect(v).toContainText("Cosine");
  await expect(v).toContainText("Partition, String");
  await expect(v).toContainText("INCLUDE (title)");
  await shot(page, "indexes-tab");
  await page.getByTestId("vector-search-by-look").click();
  const d = page.getByTestId("vector-search-dialog");
  await expect(d).toContainText("Search vectors in by-look");
  await page.getByTestId("vector-input").fill("[1, 0, 0]");
  await expect(page.getByTestId("vector-run")).toBeDisabled();
  await page.getByTestId("vector-hash-cat").fill("toys");
  await page.getByTestId("vector-k").fill("2");
  await expect(page.getByTestId("vector-call-code")).toContainText('"TopK": 2');
  await page.getByTestId("vector-run").click();
  const rows = page.getByRole("table", { name: "Nearest items" }).locator("tbody tr[data-row]");
  await expect(rows).toHaveCount(2);
  await expect(rows.nth(0)).toContainText("Kite");
  await expect(rows.nth(1)).toContainText("Yo-yo");
  await shot(page, "vector-search", true);
  await expectNoErrorAnswers(page, refusals);
});

test("the create-index form makes a key of several attributes", async ({ page, refusals }) => {
  await page.goto(`${server.console}${T}/matches?tab=indexes`);
  await page.getByTestId("index-create-open").click();
  await expect(page.locator("h1").first()).toHaveText("Create global secondary index");
  await page.getByTestId("index-name").fill("by-cat-round");
  await page.getByTestId("index-pk").fill("cat");
  await page.getByTestId("index-pk-add").click();
  await page.getByTestId("index-pk-2").fill("region");
  await page.getByTestId("index-sk").fill("round");
  await page.getByTestId("index-sk-add").click();
  await page.getByTestId("index-sk-2").fill("title");
  await expect(page.getByTestId("call-panel-code")).toContainText('"AttributeName": "title"');
  await shot(page, "index-create");
  await page.getByRole("button", { name: "Create global secondary index" }).last().click();
  await expect(page.getByTestId("global-indexes")).toContainText("by-cat-round");
  await expectNoErrorAnswers(page, refusals);
});

test("the item explorer queries a multi-attribute key left to right", async ({ page }) => {
  await page.goto(`${server.console}${T}/matches`);
  await page.getByTestId("verb-explore").click();
  await page.getByTestId("mode-query").click();
  await page.getByTestId("items-source").click();
  await page.getByRole("option", { name: "matches - by-round (global index)" }).click();
  await expect(page.getByTestId("q-multi")).toBeVisible();
  await page.getByTestId("q-pk").fill("t1");
  await page.getByTestId("q-pk-region").fill("eu");
  await page.getByTestId("q-sortop-round").click();
  await page.getByRole("option", { name: ">=" }).click();
  await page.getByTestId("q-sk-round").fill("2");
  await expect(page.getByTestId("items-problem")).toContainText("Fill the sort key attributes in order");
  await page.getByTestId("q-sk").fill("upper");
  await expect(page.getByTestId("call-panel-code")).toContainText("#sk2 >= :s2");
  await page.getByTestId("items-run").click();
  const rows = page.getByRole("table", { name: "Items" }).locator("tbody tr[data-row]");
  await expect(rows).toHaveCount(2);
  await shot(page, "items-explore");
});
