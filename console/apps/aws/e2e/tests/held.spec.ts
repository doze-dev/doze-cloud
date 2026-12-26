// Held operations against the real doze-cloud: an operation this build does not run, made with the real AWS CLI, is
// accepted and stored. Live marks the call "Accepted, not active" and its drawer says why, and the service's list shows
// what was stored in a group of its own, apart from the live resources.
import { expect, open, openLive, overflowX, rows, test, unique } from "./fixtures";

test("a held call is marked in Live, and what it stored is listed apart on the service's page", async ({ page, cli, browserName }) => {
  await openLive(page, "/live?view=wire");
  const window = unique("held-window", browserName);
  expect(cli(["ssm", "create-maintenance-window", "--name", window, "--schedule", "cron(0 2 ? * * *)", "--duration", "3", "--cutoff", "1", "--no-allow-unassociated-targets"]).code).toBe(0);
  const row = rows(page).filter({ hasText: "CreateMaintenanceWindow" }).filter({ hasText: window }).first();
  await expect(row.getByTestId("held-badge")).toHaveText("Accepted, not active");
  await expect(row.locator('[data-slot="result"]')).toHaveAttribute("data-outcome", "ok");
  await row.click();
  const held = page.getByTestId("call-held");
  await expect(held).toContainText("doze-cloud does not build this operation");
  await expect(held).toContainText("X-Doze-Held: stored, not active");
  await held.getByRole("link", { name: "See what is stored" }).click();
  // The link names the service; its page opens the first kind's list as soon as the catalogue is read, and the held
  // group sits under that list. Wait for the list, not the address on the way to it.
  await expect(page).toHaveURL(/\/resources\/ssm\/parameters$/);

  const section = page.getByTestId("held-section");
  await expect(section).toContainText("Stored, not active locally");
  const stored = section.locator("tbody tr").filter({ hasText: window });
  await expect(stored).toContainText("Maintenance window");
  await expect(stored).toContainText("CreateMaintenanceWindow");
  // The live parameters' table does not hold it.
  await expect(page.locator('[data-testid="held-section"] ~ * tr', { hasText: window })).toHaveCount(0);
  expect(await overflowX(page)).toBe(0);

  await open(page, "/resources", "Resources");
  await expect(page.getByTestId("held-ssm")).toContainText(/\d+ stored, not active/);
});

test("Settings counts what is accepted, not active, and its table fits the page", async ({ page }) => {
  await open(page, "/settings", "Settings");
  await expect(page.getByTestId("services-counts")).toContainText("accepted, not active");
  const ssm = page.getByRole("table", { name: "Services of this build" }).locator('tr[data-row="ssm"]');
  await expect(ssm.locator("td").nth(5)).toHaveText(/^[1-9]\d*$/);
  expect(await overflowX(page)).toBe(0);
});
