// What is this repository's own: its recipe, and that modules-release.yml publishes nothing the check did not pass.
import { describe, expect, test } from "bun:test";
import { readFileSync } from "node:fs";
import { join, resolve } from "node:path";
import { recipe } from "./recipe";

const root = resolve(import.meta.dir, "../..");

test("the tags it releases, and the files each has", () => {
  expect(recipe.version("module/aws/v0.3.16")).toBe("0.3.16");
  for (const t of ["module/kafka/v0.3.16", "v0.3.16", "module/aws/v0.3", "module/aws/v0.3.16-rc1", "x/module/aws/v0.3.16"]) expect(recipe.version(t)).toBeUndefined();
  expect(recipe.files("0.3.16")).toEqual(["doze-module-aws-aarch64-apple-darwin", "doze-cloud-aarch64-apple-darwin"]);
  expect(recipe.version(recipe.tag("0.3.16"))).toBe("0.3.16");
});

// Naming the team in recipe.ts and changing these is one pull request: they go out with the release.
test.each(["packaging/aws/README.md", "docs/aws/running.md", "docs/releasing.md"])("%s says the program is not notarised, for as long as that is so", (file) => {
  expect(/not\s+notarised/.test(readFileSync(join(root, file), "utf8"))).toBe(!recipe.team);
});

describe("modules-release.yml", () => {
  type Step = { run?: string };
  type Job = { "runs-on": string; needs?: string | string[]; if?: string; permissions?: Record<string, string>; strategy?: { matrix: { include: { os: string }[] } }; steps: Step[] };
  const jobs = (Bun.YAML.parse(readFileSync(join(root, ".github/workflows", recipe.workflow), "utf8")) as { jobs: Record<string, Job> }).jobs;
  const needs = (j: string): string[] => [jobs[j].needs ?? []].flat();
  const before = (j: string): Set<string> => new Set(needs(j).flatMap((n) => [n, ...before(n)]));
  const runs = (j: string) => jobs[j].steps.map((s) => s.run ?? "").join("\n");

  test("asks for no Mac runner", () => {
    const machines = Object.values(jobs).flatMap((j) => [j["runs-on"], ...(j.strategy?.matrix.include.map((i) => i.os) ?? [])]);
    expect(machines.filter((m) => /macos/.test(m))).toEqual([]);
  });
  test("checks the Mac's files in a real run, and everything public comes after", () => {
    expect(runs("mac-files")).toContain("tools/release-mac/check.ts");
    expect(jobs["mac-files"].if).toBe("needs.plan.outputs.dry_run != 'true'");
    for (const j of ["publish", "standalone"]) expect([...before(j)]).toContain("mac-files");
    expect(jobs.publish.if).toBe("needs.plan.outputs.dry_run != 'true'");
  });
  test("goes on without them only in a dry run", () => {
    for (const j of ["package", "standalone"])
      expect(jobs[j].if).toContain("needs.mac-files.result == 'success' || (needs.plan.outputs.dry_run == 'true' && needs.mac-files.result == 'skipped')");
  });
  test("only the check and the publishing may write, and only publish.ts publishes", () => {
    expect(Object.keys(jobs).filter((j) => jobs[j].permissions?.contents === "write").sort()).toEqual(["mac-files", ...["publish", "standalone"]]);
    for (const j of ["publish", "standalone"]) expect(runs(j)).toContain("tools/release-mac/publish.ts");
    for (const j of Object.keys(jobs)) expect(runs(j)).not.toMatch(/gh release (create|upload|edit)/);
  });
  test("publishes where the Mac built it, with the owner's signature, beside the archive", () => {
    expect(runs("package")).toContain('for f in mac-build.json mac-build.json.sig; do cp "bin/$f" "dist/$MODULE/$MODULE-plugin-$VERSION-aarch64-apple-darwin.$f"');
  });
});
