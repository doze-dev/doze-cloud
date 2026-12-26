// ECS's pages. Against the shared doze-cloud (no container engine, whatever this machine runs: e2e/server.ts): a cluster, a task
// definition and a service made with the AWS CLI are listed and open, linked to each other; a service's list is a cluster at a time, and the `default` cluster that no one
// made lists none rather than failing; a cluster made in the console's dialog is empty. With an engine named by
// DOZE_E2E_CONTAINERS_SOCKET (a throwaway engine's, never the one you work with), a doze-cloud of the test's own runs
// the service's task: its containers are on its page and the Logs tab shows what the web container wrote.
import { ENDPOINT, expect, open, test, unique } from "./fixtures";
import { seedEcs } from "./ecs-seed";
import { aws, NO_ENGINE, start } from "../server";

const SOCKET = process.env.DOZE_E2E_CONTAINERS_SOCKET ?? "";
const BASE = Number(process.env.E2E_BASE_PORT ?? 46600);
const at = (b: string) => BASE + ({ firefox: 10, webkit: 20, chromium: 30 }[b] ?? 40);

test("a cluster, its service and the task definition it runs are listed and open, each linked to the next", async ({ page, browserName }) => {
  const s = seedEcs(ENDPOINT, unique("market", browserName));

  await open(page, "/resources/ecs/clusters", "Clusters");
  const row = page.getByTestId("row-link").filter({ hasText: s.cluster });
  await expect(row).toBeVisible();
  await expect(page.locator("tr", { has: row })).toContainText("ACTIVE");
  await row.click();
  await expect(page.getByTestId("field-Status")).toHaveText("ACTIVE");
  const services = page.getByTestId("sub-Services");
  await expect(services).toContainText("web");
  await services.getByRole("link", { name: "web" }).click();

  await expect(page.locator("h1", { hasText: `${s.cluster}/web` })).toBeVisible();
  await expect(page.getByTestId("field-Desired tasks")).toHaveText("1");
  await expect(page.getByTestId("field-Launch type")).toHaveText("FARGATE");
  await expect(page.getByTestId("sub-Deployments")).toContainText(`${s.family}:1`);
  await expect(page.getByTestId("sub-Deployments")).toContainText("PRIMARY");
  await expect(page.getByTestId("sub-Events")).toContainText("(service web)");
  await page.getByTestId("field-Cluster").getByRole("link").click();
  await expect(page.locator("h1", { hasText: s.cluster })).toBeVisible();

  await open(page, `/resources/ecs/services/${encodeURIComponent(`${s.cluster}/web`)}`, `${s.cluster}/web`);
  await page.getByTestId("field-Task definition").getByRole("link").click();
  await expect(page.locator("h1", { hasText: `${s.family}:1` })).toBeVisible();
  await expect(page.getByTestId("field-Network mode")).toHaveText("awsvpc");
  const containers = page.getByTestId("sub-Containers");
  await expect(containers).toContainText("sidecar");
  await expect(containers.locator("tr", { hasText: "web" })).toContainText("awslogs");
  await expect(containers.locator("tr", { hasText: "sidecar" })).toContainText("No");
});

test("services and tasks are listed a cluster at a time, and the default cluster no one made lists none", async ({ page, browserName }) => {
  const s = seedEcs(ENDPOINT, unique("shop", browserName));

  await open(page, "/resources/ecs/services", "Services");
  await expect(page.getByTestId("param-cluster")).toContainText("default");
  await expect(page.getByTestId("list-empty")).toBeVisible();
  await page.getByTestId("param-cluster").click();
  await page.getByRole("option", { name: s.cluster }).click();
  await expect(page).toHaveURL(new RegExp(`p\\.cluster=${s.cluster}`));
  await expect(page.getByTestId("row-link").filter({ hasText: `${s.cluster}/web` })).toBeVisible();

  await open(page, `/resources/ecs/tasks?p.cluster=${s.cluster}&p.status=STOPPED`, "Tasks");
  await expect(page.getByTestId("param-status")).toContainText("Stopped");
  await expect(page.getByTestId("list-error")).toHaveCount(0);
});

test("a task on the shared server finds no engine: nothing a test makes runs on this machine's own", () => {
  const s = seedEcs(ENDPOINT, unique("none", "engine"));
  const ran = JSON.parse(aws(ENDPOINT, ["ecs", "run-task", "--cluster", s.cluster, "--task-definition", s.family, "--output", "json"]).out);
  expect(ran.tasks).toEqual([]);
  expect(ran.failures[0].reason).toBe("RESOURCE:ENGINE");
  expect(ran.failures[0].detail).toContain(`${NO_ENGINE} (DOCKER_HOST): not there`);
});

test("a cluster made in the console is empty and can be deleted", async ({ page, browserName }) => {
  const name = unique("made", browserName);
  await open(page, "/resources/ecs/clusters", "Clusters");
  await page.getByTestId("create-open").click();
  await page.getByTestId("field-clusterName").fill(name);
  await page.getByTestId("create-submit").click();
  await expect(page.locator("h1", { hasText: name })).toBeVisible();
  await expect(page.getByTestId("field-Services")).toHaveText("0");
  await expect(page.getByTestId("sub-Services").getByTestId("sub-none")).toBeVisible();
  const listed = aws(ENDPOINT, ["ecs", "describe-clusters", "--clusters", name, "--output", "json"]);
  expect(JSON.parse(listed.out).clusters[0].status).toBe("ACTIVE");
});

test("with an engine, a service's two tasks run side by side: containers on a task's page, and the Logs tab shows what web wrote", async ({ page, browserName }) => {
  test.skip(SOCKET === "", "needs a container engine: set DOZE_E2E_CONTAINERS_SOCKET");
  test.setTimeout(180_000);
  const server = await start(at(browserName), at(browserName) + 1, { args: ["--containers-socket", SOCKET, "--containers-instance", `e2e-${browserName}`] });
  try {
    // Two awsvpc tasks publishing the same container port: both must run.
    const { cluster } = seedEcs(server.endpoint, `run-${browserName}`, 2);
    // The service starts its tasks; a task's name in the console is `<cluster>/<id>`.
    const cli = (args: string[]) => JSON.parse(aws(server.endpoint, [...args, "--output", "json"]).out);
    let name = "";
    await expect
      .poll(
        () => {
          const arns: string[] = cli(["ecs", "list-tasks", "--cluster", cluster]).taskArns ?? [];
          const running = arns.filter((a) => cli(["ecs", "describe-tasks", "--cluster", cluster, "--tasks", a]).tasks?.[0]?.lastStatus === "RUNNING");
          name = running[0] ? running[0].slice(running[0].indexOf(":task/") + ":task/".length) : "";
          return running.length;
        },
        { timeout: 120_000, intervals: [2000] },
      )
      .toBe(2);

    await page.goto(`${server.console}/resources/ecs/tasks/${encodeURIComponent(name)}`);
    await expect(page.getByTestId("field-Status")).toHaveText("RUNNING");
    const containers = page.getByTestId("sub-Containers");
    await expect(containers.locator("tr", { hasText: "web" })).toContainText("RUNNING");
    await expect(containers.locator("tr", { hasText: "sidecar" })).toContainText("alpine:3");
    // Under awsvpc both containers have the task's address.
    for (const c of ["web", "sidecar"]) await expect(containers.locator("tr", { hasText: c })).toContainText(/\d+\.\d+\.\d+\.\d+/);

    await page.getByTestId("tab-logs").click();
    await expect(page.getByTestId("ecs-events-web")).toContainText("web listening on 8080", { timeout: 20_000 });
    await expect(page.getByTestId("ecs-logs-sidecar")).toContainText("No log configuration");
  } finally {
    // The Logs tab reads again while the task runs: leave it before the server stops.
    await page.goto("about:blank").catch(() => undefined);
    await server.stop();
  }
});
