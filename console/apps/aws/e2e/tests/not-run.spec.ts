// A service AWS has and doze-cloud does not run, called with the real AWS CLI: the CLI reports NotImplemented (not a bad key),
// and Live marks the call "Service not run by doze-cloud", with the operation it asked for and what that means in its drawer.
import { expect, openLive, rows, test } from "./fixtures";

test("a call to a service doze-cloud does not run is NotImplemented to the CLI and marked in Live", async ({ page, cli }) => {
  await openLive(page, "/live?view=wire");
  const r = cli(["cognito-idp", "list-user-pools", "--max-results", "10"]);
  expect(r.code).not.toBe(0);
  expect(r.out).toContain("(NotImplemented)");
  expect(r.out).toContain("doze-cloud does not run Amazon Cognito Identity Provider (cognito-idp): ListUserPools is not available.");
  expect(r.out).not.toContain("UnrecognizedClient");

  const row = rows(page).filter({ hasText: "ListUserPools" }).first();
  await expect(row.locator('[data-slot="result"]')).toHaveAttribute("data-outcome", "not-built");
  await expect(row.getByTestId("not-run-badge")).toHaveText("Service not run by doze-cloud");
  await row.click();
  const said = page.getByTestId("not-built");
  await expect(said).toContainText("Cognito Identity Provider is a service AWS has and doze-cloud does not run (the call asked for ListUserPools)");
  await expect(said).toContainText("X-Doze-Not-Built: service");
});

test("an ec2Query call is NotImplemented to the CLI too, its action read from the form", async ({ cli }) => {
  const r = cli(["ec2", "describe-instances"]);
  expect(r.code).not.toBe(0);
  expect(r.out).toContain("(NotImplemented)");
  expect(r.out).toContain("DescribeInstances is not available.");
});
