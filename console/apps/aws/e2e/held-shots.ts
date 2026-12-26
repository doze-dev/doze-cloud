// Screenshots of what the console shows of held operations (accepted and stored, not active), for a person to look at: a real
// doze-cloud of its own (ports from the environment, else 42041 and 42042), a few held resources made with the real AWS CLI beside
// live ones, then Live with a held call and its drawer, a service's list with its "Stored, not active locally" section, the
// Resources index and Home's services, light and dark, and one narrow width.
//   bun e2e/held-shots.ts <out dir> [firefox,webkit,chromium]
import { mkdirSync } from "node:fs";
import { chromium, firefox, type Page, webkit } from "@playwright/test";
import { aws, start } from "./server";

const [out = "held-shots", only = "firefox,webkit,chromium"] = process.argv.slice(2);
const listen = Number(process.env.DOZE_CLOUD_AWS_SHOTS_PORT ?? 42041);
const server = await start(listen, listen + 1);
const engines = { firefox, webkit, chromium };

function run(args: string[]) {
  const r = aws(server.endpoint, args);
  if (r.code !== 0) throw new Error(`aws ${args.join(" ")}: ${r.out}`);
  return r.out;
}

try {
  run(["ssm", "put-parameter", "--name", "/market/db-url", "--value", "postgres://db", "--type", "String"]);
  run(["ssm", "create-maintenance-window", "--name", "nightly-patching", "--schedule", "cron(0 2 ? * * *)", "--duration", "3", "--cutoff", "1", "--no-allow-unassociated-targets"]);
  run(["ssm", "create-patch-baseline", "--name", "market-linux", "--approved-patches", "KB123456"]);
  run(["logs", "create-log-group", "--log-group-name", "/market/orders"]);
  run(["logs", "put-delivery-source", "--name", "orders-kb", "--log-type", "APPLICATION_LOGS", "--resource-arn", `arn:aws:bedrock:us-east-1:${server.account}:knowledge-base/KB12345678`]);
  run(["ssm", "describe-maintenance-windows"]);
  await new Promise((r) => setTimeout(r, 1000));

  async function settled(p: Page) {
    await p.evaluate(() => document.fonts.ready);
    await p.waitForTimeout(600);
  }

  for (const name of only.split(",") as (keyof typeof engines)[]) {
    const b = await engines[name].launch();
    mkdirSync(`${out}/${name}`, { recursive: true });
    for (const [mode, width] of [["light", 1440], ["dark", 1440], ["light", 1024]] as const) {
      const tag = width === 1440 ? mode : `${mode}-${width}`;
      const ctx = await b.newContext({ viewport: { width, height: 900 }, reducedMotion: "reduce" });
      await ctx.addInitScript((m) => localStorage.setItem("doze-aws.theme", m), mode);
      const p = await ctx.newPage();
      await p.goto(`${server.console}/live?view=wire`);
      await p.getByTestId("live-status").filter({ hasText: "Live" }).waitFor();
      await p.getByTestId("held-badge").first().waitFor();
      await settled(p);
      await p.screenshot({ path: `${out}/${name}/live.${tag}.png` });
      await p.getByTestId("held-badge").first().hover();
      await p.waitForTimeout(500);
      await p.screenshot({ path: `${out}/${name}/live-tooltip.${tag}.png` });
      await p.locator('[data-slot="data-table"] tbody tr[data-row]').filter({ has: p.getByTestId("held-badge") }).first().click();
      await p.getByTestId("call-held").waitFor();
      await settled(p);
      await p.screenshot({ path: `${out}/${name}/live-drawer.${tag}.png` });
      await p.goto(`${server.console}/resources/ssm`);
      await p.getByTestId("held-section").waitFor();
      await settled(p);
      await p.screenshot({ path: `${out}/${name}/ssm.${tag}.png`, fullPage: true });
      await p.goto(`${server.console}/resources/logs`);
      await p.getByTestId("held-section").waitFor();
      await settled(p);
      await p.screenshot({ path: `${out}/${name}/logs.${tag}.png`, fullPage: true });
      await p.goto(`${server.console}/resources`);
      await p.getByTestId("held-ssm").waitFor();
      await settled(p);
      await p.screenshot({ path: `${out}/${name}/resources.${tag}.png`, fullPage: true });
      await p.goto(`${server.console}/settings`);
      await p.getByTestId("services-counts").waitFor();
      await p.getByTestId("services").scrollIntoViewIfNeeded();
      await settled(p);
      await p.evaluate(() => document.querySelector("[data-testid=services]")?.scrollIntoView({ block: "start" }));
      await p.waitForTimeout(300);
      await p.screenshot({ path: `${out}/${name}/settings-services.${tag}.png` });
      await ctx.close();
    }
    await b.close();
    console.log(`${name}: done`);
  }
} finally {
  await server.stop();
}
