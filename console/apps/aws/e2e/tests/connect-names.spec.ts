// Connect's Overview says where this doze-cloud really is. Under the doze app the address it is told to say (`--advertise`) is a
// .doze name: the page names that name, not an example, and does not say it runs on its own. On its own it says so, and the
// example name is the Market stack's.
import { LISTEN_PORT } from "../global-setup";
import { start } from "../server";
import { expect, test } from "./fixtures";

test("on its own: the subtitle says so and the example name is aws.market.doze", async ({ page }) => {
  await page.goto("/connect");
  await expect(page.getByTestId("connect-one")).toContainText("Names such as aws.market.doze exist only when the doze app hosts doze-cloud as a module.");
  await expect(page.locator("main")).toContainText("Running on its own it has one address");
  await expect(page.getByTestId("connect-ip")).toContainText("IP and port");
  await expect(page.getByTestId("connect-ip")).toContainText("Needs no DNS.");
});

test("under the doze app: the real .doze name is named and nothing says it runs on its own", async ({ page, browserName }) => {
  const at = { firefox: 0, webkit: 2, chromium: 4 }[browserName] ?? 6;
  const port = LISTEN_PORT + 90 + at;
  const server = await start(port, port + 1, { args: ["--advertise", "http://aws.shop.doze:4566"] });
  try {
    await page.goto(`${server.console}/connect`);
    await expect(page.getByTestId("connect-endpoint")).toHaveText("http://aws.shop.doze:4566");
    await expect(page.getByTestId("connect-one")).toContainText("The doze app hosts this doze-cloud as a module, so it answers on the name aws.shop.doze");
    await expect(page.locator("main")).toContainText("The doze app hosts it, so it answers on aws.shop.doze");
    await expect(page.locator("main")).not.toContainText("Running on its own");
    await expect(page.locator("main")).not.toContainText("aws.market.doze");
    await expect(page.getByTestId("connect-ip")).toContainText(".doze name");
    await expect(page.getByTestId("connect-ip")).not.toContainText("Needs no DNS.");
    await expect(page.getByTestId("connect-doze-note")).toContainText("it answers on aws.shop.doze");
  } finally {
    await page.goto("about:blank");
    await server.stop();
  }
});
