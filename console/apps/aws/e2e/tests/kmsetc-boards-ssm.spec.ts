// The 13 Parameter Store boards, each reached against a real doze-cloud (one per browser, seeded as the boards' "market" world with the
// real AWS CLI) and, in Chromium, photographed light and dark into SHOTS_DIR.
import { advance, expect, test } from "./fixtures";
import { start, type Running } from "../server";
import { seedKmsetc } from "./kmsetc-seed";
import { cliOf, open, portsFor, shoot } from "./kmsetc-kit";
import { expectCrumbsEnd } from "./crumbs-kit";

test.describe.configure({ mode: "serial" });

let server: Running;
let browser = "";
let cli: (a: string[]) => string;
const shot = (page: Parameters<typeof shoot>[0], board: string) => shoot(page, browser, board);
const PASSWORD = "%2Fmarket%2Fprod%2Fdb%2Fpassword";
const at = (name: string, q = "") => `/resources/ssm/parameters/${name}${q}`;

test.beforeAll(async ({ browserName }) => {
  browser = browserName;
  const [l, c] = portsFor(browserName, 2);
  server = await start(l, c);
  cli = cliOf(server);
  seedKmsetc(server.endpoint, server.account);
});
test.afterAll(async () => {
  await server.stop();
});

test("ssm__parameters-list: the parameters with their tier, type, version and description, and a sentence", async ({ page }) => {
  await open(page, server.console, "/resources/ssm/parameters", "Parameter Store");
  await expect(page.getByTestId("list-sentence")).toContainText("There are 8 parameters in us-east-1: 7 Standard and 1 Advanced.");
  await expect(page.getByTestId("list-sentence")).toContainText("/market/prod/db/password is the only SecureString.");
  await expect(page.getByTestId("list-sentence")).toContainText("The newest change is /market/staging/feature/new-checkout, saved as version 2");
  await expect(page.getByRole("table", { name: "Parameters" }).locator("tbody tr[data-row]")).toHaveCount(8);
  await expect(page.getByRole("table", { name: "Parameters" })).toContainText("Origins the public API accepts");
  await expect(page.getByTestId("page-line")).toHaveText("1 to 8 of 8 parameters");
  await shot(page, "ssm__parameters-list");
});

test("ssm__parameters-staging: a name filter that begins with a path narrows the list on the server", async ({ page }) => {
  await open(page, server.console, "/resources/ssm/parameters", "Parameter Store");
  await page.getByTestId("filter-text").fill("/market/staging");
  await page.getByTestId("filter-add").click();
  await expect(page.getByTestId("filter-chip")).toContainText("Name begins with: /market/staging");
  await expect(page.getByTestId("list-sentence")).toContainText("The filter matches 2 of 8 parameters, all Standard String parameters.");
  await expect(page.getByRole("table", { name: "Parameters" }).locator("tbody tr[data-row]")).toHaveCount(2);
  await shot(page, "ssm__parameters-staging");
  await page.getByTestId("filter-remove").click();
  await page.getByTestId("filter-option").click();
  await page.getByRole("option", { name: "contains" }).click();
  await page.getByTestId("filter-text").fill("db/");
  await page.getByTestId("filter-add").click();
  await expect(page.getByRole("table", { name: "Parameters" }).locator("tbody tr[data-row]")).toHaveCount(3);
});

test("ssm__parameter-create, create-exists, created: a form with the call beside it, a refusal on the name, then the list says what came back", async ({ page, refusals }) => {
  // The refusal of a name that exists is the service's own 400.
  refusals.allow(/400 POST .*\/ssm\/parameters\/op\/PutParameter$/);
  await open(page, server.console, "/resources/ssm/parameters?create=yes", "Create parameter");
  await page.getByTestId("parameter-name").fill("/market/prod/db/password");
  await expect(page.getByTestId("field-name")).toContainText("already exists in us-east-1");
  await page.getByTestId("tier-Standard").click();
  await page.getByTestId("type-SecureString").click();
  await page.getByRole("combobox", { name: "Encryption key" }).click();
  await page.getByRole("option", { name: "alias/market-app" }).click();
  await page.getByTestId("parameter-description").fill("Read replica password");
  await page.getByTestId("parameter-value").fill("r3plica-Kx82-vQ0m-ZT19");
  await page.getByTestId("parameter-tags").getByRole("button", { name: "Add tag" }).click();
  await page.getByTestId("parameter-tags").getByRole("textbox").nth(0).fill("app");
  await page.getByTestId("parameter-tags").getByRole("textbox").nth(1).fill("market");
  await expect(page.getByTestId("call-panel")).toContainText('"KeyId": "alias/market-app"');
  await expect(page.getByTestId("call-panel")).toContainText('"Tier": "Standard"');
  await shot(page, "ssm__parameter-create");
  await advance(page);
  await expect(page.getByTestId("put-refused")).toContainText("PutParameter was refused with ParameterAlreadyExists (HTTP 400).");
  await expect(page.getByTestId("field-name")).toContainText("choose Edit on /market/prod/db/password");
  await expect(page.getByTestId("call-panel")).toContainText("The call that was refused");
  await shot(page, "ssm__parameter-create-exists");
  await page.getByTestId("parameter-name").fill("/market/prod/db/replica-password");
  await advance(page);
  await expect(page.getByTestId("created-banner")).toContainText("PutParameter returned version 1 for /market/prod/db/replica-password, a SecureString.");
  await expect(page.getByTestId("list-sentence")).toContainText("There are 9 parameters");
  await expect(page.getByRole("table", { name: "Parameters" })).toContainText("/market/prod/db/replica-password");
  await shot(page, "ssm__parameter-created");
  expect(JSON.parse(cli(["ssm", "get-parameter", "--name", "/market/prod/db/replica-password", "--with-decryption"])).Parameter.Value).toBe("r3plica-Kx82-vQ0m-ZT19");
});

test("ssm__parameter-detail, parameter-detail-revealed: a parameter's page, its value masked until Show", async ({ page }) => {
  await open(page, server.console, at(PASSWORD), "/market/prod/db/password");
  await expect(page.getByTestId("detail-sentence")).toContainText("is a SecureString at version 3");
  await expect(page.getByTestId("parameter-details")).toContainText("Database password for the prod stack");
  await expect(page.getByTestId("parameter-details")).toContainText("alias/market-app");
  await expect(page.getByTestId("tab-history")).toContainText("3");
  await expect(page.getByTestId("tab-tags")).toContainText("3");
  await expect(page.getByTestId("parameter-value-card")).not.toContainText("kq7Vz");
  // The ARN has a row of its own: it stays on one line (in half a card it broke inside a word).
  expect((await page.getByTestId("parameter-arn").locator(".font-mono").boundingBox())!.height).toBeLessThan(30);
  await shot(page, "ssm__parameter-detail");
  await page.getByTestId("value-show").click();
  await expect(page.getByTestId("parameter-value")).toHaveText("kq7Vz-2mPf-Lr9Xw-Tn40");
  // The page said the call appears in Recent calls: it does, without anyone choosing Show on the hidden ones.
  await expect(page.getByTestId("calls-console-hidden")).toBeVisible();
  await expect(page.getByRole("table", { name: "Recent calls" })).toContainText("GetParameter");
  await expect(page.getByTestId("detail-sentence")).toContainText("decrypted for this page view");
  await shot(page, "ssm__parameter-detail-revealed");
  await page.getByTestId("value-hide").click();
  await expect(page.getByTestId("parameter-value-card")).not.toContainText("kq7Vz");
});

test("ssm__parameter-history, parameter-labels: the versions with their labels, and Manage labels moving one", async ({ page }) => {
  await open(page, server.console, at(PASSWORD, "?tab=history"), "/market/prod/db/password");
  await expect(page.getByRole("table", { name: "Versions" })).toContainText("canary");
  await expect(page.getByRole("table", { name: "Versions" })).toContainText("current");
  await expect(page.getByTestId("labels-open")).toBeDisabled();
  await shot(page, "ssm__parameter-history");
  await page.getByTestId("pick-3").check();
  await page.getByTestId("labels-open").click();
  await page.getByTestId("label-name").fill("current");
  await expect(page.getByTestId("label-move")).toContainText("current is on version 2 now. Saving moves it to version 3");
  await page.getByTestId("label-add").click();
  await page.getByTestId("remove-canary").click();
  await expect(page.getByTestId("labels-save")).toBeDisabled();
  await page.getByTestId("label-confirm").fill("Confirm");
  await shot(page, "ssm__parameter-labels");
  await page.getByTestId("labels-save").click();
  await expect(page.getByTestId("labels-saved")).toContainText("Version 3 of /market/prod/db/password now has current.");
  await expect(page.getByRole("table", { name: "Versions" }).locator("tr[data-row]", { hasText: "3" }).first()).toContainText("current");
  const hist = JSON.parse(cli(["ssm", "get-parameter-history", "--name", "/market/prod/db/password"])).Parameters;
  expect(hist.find((p: { Version: number }) => p.Version === 3).Labels).toEqual(["current"]);
  expect(hist.find((p: { Version: number }) => p.Version === 2).Labels).toEqual([]);
});

test("ssm__parameter-tags: the tags of a parameter, edited in place", async ({ page }) => {
  await open(page, server.console, at(PASSWORD, "?tab=tags"), "/market/prod/db/password");
  // The board: the tab is the editor itself, a heading and a line over rows with Remove, a footnote that says what is new, and Save.
  await expect(page.getByTestId("tags-edit")).toBeVisible();
  await expect(page.getByTestId("tags-edit")).toContainText("Key and value pairs on this parameter. Add a pair, or remove one, then save.");
  await expect(page.getByTestId("tags-kv").getByRole("button", { name: "Remove" })).toHaveCount(3);
  await expect(page.getByTestId("tags-cancel")).toHaveCount(0);
  await page.getByTestId("tags-kv").getByRole("button", { name: /Add tag/ }).click();
  await page.getByTestId("tags-kv").getByRole("textbox").nth(6).fill("owner-team");
  await page.getByTestId("tags-kv").getByRole("textbox").nth(7).fill("market-core");
  await expect(page.getByTestId("tags-rules")).toContainText("One pair is new here: owner-team.");
  await shot(page, "ssm__parameter-tags");
  await page.getByTestId("tags-save").click();
  await expect(page.getByTestId("tags-saved")).toContainText("The resource now has 4 tags.");
  await expect(page.getByTestId("tags-kv").getByRole("button", { name: "Remove" })).toHaveCount(4);
  expect(JSON.parse(cli(["ssm", "list-tags-for-resource", "--resource-type", "Parameter", "--resource-id", "/market/prod/db/password"])).TagList).toHaveLength(4);
});

test("ssm__parameter-edit: Edit saves the next version with Overwrite", async ({ page }) => {
  await open(page, server.console, at(PASSWORD), "/market/prod/db/password");
  await page.getByTestId("verb-edit").click();
  await expect(page.locator("h1").first()).toHaveText("Edit");
  await expect(page.getByTestId("parameter-name")).toHaveAttribute("readonly", "");
  await expect(page.getByTestId("parameter-name")).toHaveClass(/bg-well/);
  // The line under Value names the labels a save leaves where they are.
  await expect(page.getByTestId("saving-words")).toContainText(/Saving always creates a new version; the old one stays in History\. The label current stays on version \d: a label names one version until you move it\./);
  // The board edits the description, the tier and the value: the type, the data type and the key stay as they are, and are not asked.
  await expect(page.getByTestId("type-SecureString")).toHaveCount(0);
  await expect(page.getByTestId("parameter-datatype")).toHaveCount(0);
  // A SecureString opens masked and read-only, holding the encrypted text, not the value: the value is read only on request.
  const masked = page.getByTestId("parameter-value-masked");
  await expect(masked).toHaveAttribute("type", "password");
  await expect(masked).toHaveAttribute("readonly", "");
  await expect(masked).not.toHaveValue("kq7Vz-2mPf-Lr9Xw-Tn40");
  await expect(masked).not.toHaveValue("");
  await expect(page.getByTestId("parameter-value")).toHaveCount(0);
  await expect(page.getByTestId("field-value")).toContainText("the encrypted text would become the new value");
  // Saving before the value is read is refused by the form: the encrypted text must not be written back.
  await page.getByTestId("form-submit").click();
  await expect(page.getByTestId("field-value")).toContainText("Turn on Show decrypted value before saving");
  await expect(page.getByTestId("saved-banner")).toHaveCount(0);
  // Show decrypted value reads it open, and only then can it be changed.
  await page.getByTestId("value-reveal").click();
  await expect(page.getByTestId("parameter-value")).toHaveValue("kq7Vz-2mPf-Lr9Xw-Tn40");
  await expect(page.getByTestId("parameter-value")).not.toHaveAttribute("readonly", "");
  await page.getByTestId("value-reveal").click();
  await expect(page.getByTestId("parameter-value-masked")).toHaveAttribute("readonly", "");
  await expect(page.getByTestId("parameter-value-masked")).toHaveValue("kq7Vz-2mPf-Lr9Xw-Tn40");
  await page.getByTestId("value-reveal").click();
  await page.getByTestId("parameter-value").fill("Zt3Mw-8cQd-Hn5Rb-Ve62");
  await expect(page.getByTestId("call-panel")).toContainText('"Overwrite": true');
  await expect(page.getByTestId("call-panel")).not.toContainText('"Type"');
  await expectCrumbsEnd(page, ["Edit"]);
  await shot(page, "ssm__parameter-edit");
  await advance(page);
  await expect(page.getByTestId("saved-banner")).toContainText("PutParameter returned version 4");
  expect(JSON.parse(cli(["ssm", "get-parameter", "--name", "/market/prod/db/password", "--with-decryption"])).Parameter.Value).toBe("Zt3Mw-8cQd-Hn5Rb-Ve62");
});

test("ssm__parameters-delete, parameters-deleted: tick two, Delete parameters, and the list says what DeleteParameters returned", async ({ page }) => {
  await open(page, server.console, "/resources/ssm/parameters", "Parameter Store");
  await page.getByTestId("filter-text").fill("/market/staging");
  await page.getByTestId("filter-add").click();
  await page.getByTestId("select-all").click();
  await page.getByTestId("delete-selected").click();
  await expect(page.getByTestId("delete-names")).toContainText("/market/staging/db/host");
  await expect(page.getByTestId("delete-names")).toContainText("/market/staging/feature/new-checkout");
  await shot(page, "ssm__parameters-delete");
  await page.getByTestId("delete-parameters-submit").click();
  await expect(page.getByTestId("deleted-banner")).toContainText("DeleteParameters returned 2 deleted names, /market/staging/db/host and /market/staging/feature/new-checkout, and no invalid parameters.");
  await expect(page.getByTestId("deleted-banner")).toContainText("Now 7 parameters are left in us-east-1.");
  await expect(page.getByText("0 parameters match")).toBeVisible();
  await shot(page, "ssm__parameters-deleted");
  expect(JSON.parse(cli(["ssm", "describe-parameters"])).Parameters).toHaveLength(7);
});

test("a parameter that does not exist has a page of its own that says so", async ({ page, refusals }) => {
  // The service refuses a parameter that is not there: the page is that refusal.
  refusals.allow(/ GET .*\/resources\/ssm\/parameters\/%2Fnope$/);
  await page.goto(`${server.console}${at("%2Fnope")}`);
  await expect(page.getByTestId("detail-error")).toContainText("/nope");
});

test("ssm: the Public parameters tab and the Settings tab, which the service has behind them", async ({ page, refusals }) => {
  await open(page, server.console, "/resources/ssm/parameters", "Parameter Store");
  await page.getByTestId("tab-public").click();
  await expect(page.getByRole("table", { name: "Public parameters" }).locator("tbody tr[data-row]")).toHaveCount(10);
  await expect(page.getByRole("table", { name: "Public parameters" })).toContainText("/aws/service/ami-amazon-linux-latest/");
  await page.getByTestId("public-more").click();
  await expect(page.getByRole("table", { name: "Public parameters" }).locator("tbody tr[data-row]")).toHaveCount(18);
  await expect(page.getByTestId("public-more")).toHaveCount(0);
  await expect(page.getByTestId("public-note")).toContainText("placeholders");
  await page.getByTestId("public-path").fill("/aws/service/ami-amazon-linux-latest/zzz");
  await page.getByTestId("public-look").click();
  await expect(page.getByTestId("public-none")).toContainText("found no public parameter");
  // A name outside every namespace AWS publishes is refused by the service, and the page says so.
  refusals.allow(/400 POST .*\/ssm\/parameters\/op\/GetParametersByPath$/);
  await page.getByTestId("public-path").fill("/aws/service/nothing-here");
  await page.getByTestId("public-look").click();
  await expect(page.getByTestId("public-error")).toContainText("is not a valid namespace");
  await page.getByTestId("public-path").fill("/aws/service/ami-amazon-linux-latest/zzz");
  await page.getByTestId("public-look").click();
  await shot(page, "ssm__public-parameters");
  await page.getByTestId("tab-settings").click();
  const tier = page.getByTestId("setting-default-parameter-tier");
  await expect(tier.getByTestId("setting-value")).toHaveText("Standard");
  await tier.getByTestId("setting-edit").click();
  await page.getByTestId("setting-select").click();
  await page.getByRole("option", { name: "Advanced" }).click();
  await page.getByTestId("edit-setting-save").click();
  await expect(tier.getByTestId("setting-value")).toHaveText("Advanced");
  expect(JSON.parse(cli(["ssm", "get-service-setting", "--setting-id", "/ssm/parameter-store/default-parameter-tier"])).ServiceSetting.SettingValue).toBe("Advanced");
  await shot(page, "ssm__settings");
  await tier.getByTestId("setting-reset").click();
  await expect(tier.getByTestId("setting-value")).toHaveText("Standard");
  await page.getByTestId("tab-parameters").click();
  await expect(page.getByTestId("list-sentence")).toContainText("parameters in us-east-1");
});
