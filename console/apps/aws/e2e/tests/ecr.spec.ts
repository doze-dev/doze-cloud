// ECR's pages against the shared doze-cloud: a repository with an image pushed over the registry API is listed with the address
// that works here, its page opens with the push commands for that address and lists the image (tag, digest, size), and a
// repository made in the console's create dialog is immutable when asked.
import { ENDPOINT, expect, open, test, unique } from "./fixtures";
import { seedEcr } from "./ecr-seed";

test("a repository is listed with its URI, and its page leads with the commands that push to it", async ({ page, browserName }) => {
  const name = unique("team/web", browserName);
  const { uri, digest } = await seedEcr(ENDPOINT, name);
  expect(uri).toMatch(/^localhost:\d+\/111122223333\/us-east-1\/team\/web-/);

  await open(page, "/resources/ecr/repositories", "Repositories");
  const row = page.getByTestId("row-link").filter({ hasText: name });
  await expect(row).toBeVisible();
  await expect(page.locator("tr", { has: row })).toContainText(uri);
  await row.click();

  const commands = page.getByTestId("ecr-push-commands");
  await expect(commands).toContainText(`docker login --username AWS --password-stdin ${uri.split("/")[0]}`);
  await expect(commands).toContainText(`docker push ${uri}:latest`);
  await expect(commands).toContainText(`docker pull ${uri}:latest`);
  await expect(page.getByTestId("ecr-push")).toContainText("Colima");
  await expect(page.getByTestId("field-URI")).toHaveText(uri);
  await expect(page.getByTestId("field-Tag mutability")).toHaveText("Mutable");

  const images = page.getByTestId("sub-Images");
  await expect(images).toContainText("v1");
  await expect(images).not.toContainText(`["v1"]`);
  await expect(images).toContainText(digest);
  await expect(images).toContainText(/KiB/);
});

test("a repository made in the console is immutable when asked, and empty", async ({ page, browserName }) => {
  const name = unique("made", browserName);
  await open(page, "/resources/ecr/repositories", "Repositories");
  await page.getByTestId("create-open").click();
  await expect(page.getByTestId("create-dialog")).toBeVisible();
  await page.getByTestId("field-repositoryName").fill(name);
  await page.getByTestId("field-imageTagMutability").click();
  await page.getByRole("option", { name: "IMMUTABLE" }).click();
  await page.getByTestId("create-submit").click();
  await expect(page.getByTestId("field-Tag mutability")).toHaveText("Immutable");
  await expect(page.getByTestId("sub-Images").getByTestId("sub-none")).toBeVisible();
});
