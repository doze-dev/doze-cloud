// Screenshots of ECR's pages for a person to look at: a real doze-cloud of its own (ports from the environment, else 42140 and
// 42141), two repositories with images pushed over the registry API, one with a lifecycle policy; then the list, a repository's
// page (push commands, details, images) and the create dialog, light and dark, in Chromium.
//   bun e2e/ecr-shots.ts <out dir>
import { mkdirSync } from "node:fs";
import { chromium, type Page } from "@playwright/test";
import { aws, start } from "./server";
import { seedEcr } from "./tests/ecr-seed";

const [out = "ecr-shots"] = process.argv.slice(2);
const listen = Number(process.env.DOZE_CLOUD_AWS_SHOTS_PORT ?? 42140);
const server = await start(listen, listen + 1);

try {
  await seedEcr(server.endpoint, "market/storefront", "v1");
  await seedEcr(server.endpoint, "market/worker", "2026-12-12");
  const policy = JSON.stringify({ rules: [{ rulePriority: 1, description: "keep ten", selection: { tagStatus: "any", countType: "imageCountMoreThan", countNumber: 10 }, action: { type: "expire" } }] });
  aws(server.endpoint, ["ecr", "put-lifecycle-policy", "--repository-name", "market/storefront", "--lifecycle-policy-text", policy]);
  const settle = async (p: Page, title: string) => {
    await p.locator("h1", { hasText: title }).first().waitFor();
    await p.evaluate(() => document.fonts.ready);
    await p.waitForTimeout(500);
  };
  const b = await chromium.launch();
  mkdirSync(out, { recursive: true });
  for (const mode of ["light", "dark"] as const) {
    const ctx = await b.newContext({ viewport: { width: 1440, height: 900 }, reducedMotion: "reduce" });
    await ctx.addInitScript((m) => localStorage.setItem("doze-aws.theme", m), mode);
    const p = await ctx.newPage();
    const shot = (what: string, fullPage = false) => p.screenshot({ path: `${out}/${what}.${mode}.png`, fullPage });
    await p.goto(`${server.console}/resources/ecr/repositories`);
    await settle(p, "Repositories");
    await shot("ecr-list");
    await p.goto(`${server.console}/resources/ecr/repositories/${encodeURIComponent("market/storefront")}`);
    await settle(p, "market/storefront");
    await p.getByTestId("ecr-push").waitFor();
    await shot("ecr-repository", true);
    await p.goto(`${server.console}/resources/ecr/repositories`);
    await settle(p, "Repositories");
    await p.getByTestId("create-open").click();
    await p.getByTestId("create-dialog").waitFor();
    await p.waitForTimeout(400);
    await shot("ecr-create");
    await p.goto(`${server.console}/resources`);
    await settle(p, "Resources");
    await shot("resources-index", true);
    await ctx.close();
  }
  await b.close();
} finally {
  await server.stop();
}
