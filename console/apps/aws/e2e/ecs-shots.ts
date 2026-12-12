// Screenshots of ECS's pages for a person to look at: a real doze-aws of its own (ports from the environment, else 42150 and
// 42151) on a container engine (DOZE_E2E_CONTAINERS_SOCKET, else Colima's), a cluster with a service of two tasks and one of a
// task that ran and stopped; then each kind's list and page and a task's Logs tab, light and dark, in Chromium. Stopping the
// server removes the containers it made.
//   bun e2e/ecs-shots.ts <out dir>
import { mkdirSync } from "node:fs";
import { homedir } from "node:os";
import { chromium, type Page } from "@playwright/test";
import { aws, start } from "./server";
import { type Seeded, seedEcs, unseedEcs } from "./tests/ecs-seed";

const [out = "ecs-shots"] = process.argv.slice(2);
const socket = process.env.DOZE_E2E_CONTAINERS_SOCKET ?? `${homedir()}/.colima/default/docker.sock`;
const listen = Number(process.env.DOZE_AWS_SHOTS_PORT ?? 42150);
const server = await start(listen, listen + 1, { args: ["--containers-socket", socket, "--containers-instance", "ecs-shots"] });
const cli = (args: string[]) => JSON.parse(aws(server.endpoint, [...args, "--output", "json"]).out || "{}");

let s: Seeded | undefined;
try {
  s = seedEcs(server.endpoint, "market", 2);
  const { family } = s;
  aws(server.endpoint, ["ecs", "register-task-definition", "--family", "migrate", "--container-definitions", JSON.stringify([{ name: "migrate", image: "alpine:3", memory: 32, command: ["sh", "-c", "echo applied 3 migrations"] }])]);
  aws(server.endpoint, ["ecs", "run-task", "--cluster", "market", "--task-definition", "migrate"]);
  // Two web tasks running, and their containers' first lines written.
  for (let i = 0; i < 90; i++) {
    const running = cli(["ecs", "describe-services", "--cluster", "market", "--services", "web"]).services?.[0]?.runningCount ?? 0;
    if (running >= 2) break;
    await Bun.sleep(1000);
  }
  await Bun.sleep(3000);
  const tasks: string[] = cli(["ecs", "list-tasks", "--cluster", "market", "--service-name", "web"]).taskArns ?? [];
  const task = (tasks[0] ?? "").slice((tasks[0] ?? "").indexOf(":task/") + ":task/".length);
  const settle = async (p: Page, title: string) => {
    await p.locator("h1", { hasText: title }).first().waitFor();
    await p.evaluate(() => document.fonts.ready);
    await p.waitForTimeout(600);
  };
  const b = await chromium.launch();
  mkdirSync(out, { recursive: true });
  for (const mode of ["light", "dark"] as const) {
    const ctx = await b.newContext({ viewport: { width: 1440, height: 900 }, reducedMotion: "reduce" });
    await ctx.addInitScript((m) => localStorage.setItem("doze-aws.theme", m), mode);
    const p = await ctx.newPage();
    const shot = async (what: string, path: string, title: string, fullPage = true) => {
      await p.goto(`${server.console}${path}`);
      await settle(p, title);
      await p.screenshot({ path: `${out}/${what}.${mode}.png`, fullPage });
    };
    await shot("ecs-clusters", "/resources/ecs/clusters", "Clusters");
    await shot("ecs-cluster", "/resources/ecs/clusters/market", "market");
    await shot("ecs-services", "/resources/ecs/services?p.cluster=market", "Services");
    await shot("ecs-service", `/resources/ecs/services/${encodeURIComponent("market/web")}`, "market/web");
    await shot("ecs-tasks", "/resources/ecs/tasks?p.cluster=market", "Tasks");
    await shot("ecs-tasks-stopped", "/resources/ecs/tasks?p.cluster=market&p.status=STOPPED", "Tasks");
    await shot("ecs-task", `/resources/ecs/tasks/${encodeURIComponent(task)}`, task);
    await p.goto(`${server.console}/resources/ecs/tasks/${encodeURIComponent(task)}?tab=logs`);
    await p.getByTestId("ecs-events-web").waitFor();
    await settle(p, task);
    await p.screenshot({ path: `${out}/ecs-task-logs.${mode}.png`, fullPage: true });
    await shot("ecs-definitions", "/resources/ecs/definitions", "Task definitions");
    await shot("ecs-definition", `/resources/ecs/definitions/${encodeURIComponent(`${family}:1`)}`, `${family}:1`);
    await shot("ecs-index", "/resources?group=Compute+and+flow", "Resources");
    await ctx.close();
  }
  await b.close();
} finally {
  if (s) await unseedEcs(server.endpoint, s);
  await server.stop();
}
