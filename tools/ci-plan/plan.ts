// The CI plan: which jobs a change needs. ci.yml's `plan` job runs it; anyone can run it locally to see what CI will do:
//
//   bun tools/ci-plan/plan.ts                     what this branch changes against origin/main
//   bun tools/ci-plan/plan.ts --base A --head B   between two commits
//   bun tools/ci-plan/plan.ts --full "reason"     everything
//   bun tools/ci-plan/plan.ts --mac-checks        only the parts of `cargo xtask mac-check` the change reaches, one a
//                                                 line (.githooks/pre-push; CI has no macOS job)
//
// In CI it also writes the plan to $GITHUB_OUTPUT and a table to $GITHUB_STEP_SUMMARY.
import { existsSync, readdirSync, readFileSync } from "node:fs";
import { join, resolve } from "node:path";
import { decide, FUZZ_SHARDS, MAC_CHECKS, type Plan } from "./decide";
import { parseLock, workspace } from "./graph";

export const root = resolve(import.meta.dir, "../..");

function git(...args: string[]): string {
  const r = Bun.spawnSync(["git", ...args], { cwd: root, stdout: "pipe", stderr: "pipe" });
  if (r.exitCode !== 0) throw new Error(`git ${args.join(" ")}: ${r.stderr.toString().trim()}`);
  return r.stdout.toString();
}
const at = (rev: string, path: string): string | undefined => {
  const r = Bun.spawnSync(["git", "show", `${rev}:${path}`], { cwd: root, stdout: "pipe", stderr: "pipe" });
  return r.exitCode === 0 ? r.stdout.toString() : undefined;
};

/** The member folders and their manifests at a revision, from the root manifest's `members` (a trailing `/*` or a plain
 * folder: `crates/*`, `xtask`, `codegen`). */
export function memberDirs(rev: string): Map<string, string> {
  const rootToml = Bun.TOML.parse(at(rev, "Cargo.toml") ?? "") as { workspace?: { members?: string[] } };
  const out = new Map<string, string>();
  for (const m of rootToml.workspace?.members ?? []) {
    const dirs = m.endsWith("/*") ? git("ls-tree", "-d", "--name-only", rev, `${m.slice(0, -2)}/`).split("\n").filter(Boolean) : [m];
    for (const d of dirs) {
      const text = at(rev, `${d}/Cargo.toml`);
      if (text) out.set(d, text);
    }
  }
  return out;
}

/** The files a change touches. `--no-renames`: a moved file is both its old path and its new one, so the readers of the
 * old path run too. */
export const DIFF = ["diff", "--name-only", "--no-renames"];

/** The crates with a fuzz workspace (crates/<name>/fuzz). */
export function fuzzCrates(): string[] {
  return readdirSync(join(root, "crates")).filter((c) => existsSync(join(root, "crates", c, "fuzz", "Cargo.toml"))).sort();
}

/** Each fuzz workspace's crates by path (`name = { path = "../../other" }`), from its own fuzz/Cargo.toml. */
export function fuzzDeps(crates: string[]): Record<string, string[]> {
  const out: Record<string, string[]> = {};
  for (const c of crates) {
    const text = readFileSync(join(root, "crates", c, "fuzz", "Cargo.toml"), "utf8");
    out[c] = [...text.matchAll(/^([A-Za-z0-9_-]+)\s*=\s*\{[^}\n]*path\s*=\s*"([^"]+)"/gm)].map((m) => m[1]);
  }
  return out;
}

/** ci.yml's fuzz matrix: the shards with a crate to fuzz, each with its crates. A crate's shard is its place among all
 * the fuzzed crates, by name, so a shard builds the same crates whether the run is planned or full. */
export function fuzzMatrix(all: string[], run: string[]): { include: { shard: number; crates: string }[] } {
  const shards = Array.from({ length: FUZZ_SHARDS }, (_, i) => ({ shard: i + 1, crates: [...all].sort().filter((c, at) => at % FUZZ_SHARDS === i && run.includes(c)).join(" ") }));
  return { include: shards.filter((s) => s.crates) };
}

/** The plan for the change from `base`'s merge base with `head` to `head`, on the workspace as `head` has it. */
export function planFor(base: string, head: string, full?: string): Plan {
  const files = base === head ? [] : git(...DIFF, `${base}...${head}`).split("\n").filter(Boolean);
  const ws = workspace(parseLock(at(head, "Cargo.lock") ?? ""), memberDirs(head));
  const fz = fuzzCrates();
  return decide(ws, fz, { files, full, fuzzDeps: fuzzDeps(fz) });
}

/** At most `n` of a list, then how many more. */
function listed(files: string[], n = 20): string {
  return files.length > n ? `${files.slice(0, n).join(", ")} and ${files.length - n} more` : files.join(", ");
}

/** The plan as CI passes it between jobs (all-green reads it from an environment variable, whose size is bounded). */
export function compact(p: Plan): Plan & { unplacedCount: number } {
  return { ...p, unplaced: p.unplaced.slice(0, 20), unplacedCount: p.unplaced.length };
}

function summary(p: Plan): string {
  const mac = MAC_CHECKS.filter((n) => p.mac[n].run);
  const rows = Object.entries(p.jobs).map(([name, j]) => `| ${name} | ${j.run ? "runs" : "skipped"} | ${j.why} |`);
  return [
    `### CI plan: ${p.full ? "everything" : "selective"}`,
    "",
    p.why,
    "",
    ...(p.changed.length && !p.full ? [`Changed crates: ${p.changed.join(", ")}; affected: ${p.crates.join(", ")}`, ""] : []),
    ...(p.unplaced.length ? [`Files no rule places (so everything runs): ${listed(p.unplaced)}`, ""] : []),
    "| Job | | Why |",
    "|---|---|---|",
    ...rows,
    "",
    mac.length ? `On a Mac before the push, not in CI (\`cargo xtask mac-check\`): ${mac.map((n) => `${n} (${p.mac[n].why})`).join("; ")}` : "Nothing here needs a Mac's check.",
    "",
  ].join("\n");
}

if (import.meta.main) {
  const args = process.argv.slice(2);
  const opt = (name: string) => {
    const i = args.indexOf(name);
    return i >= 0 ? args[i + 1] : undefined;
  };
  const head = opt("--head") ?? "HEAD";
  const base = opt("--base") ?? git("merge-base", "origin/main", head).trim();
  const p = planFor(base, head, opt("--full"));
  if (args.includes("--mac-checks")) {
    for (const n of MAC_CHECKS) if (p.mac[n].run) console.log(n);
    process.exit(0);
  }
  const out = process.env.GITHUB_OUTPUT;
  if (out) {
    const lines = [
      `plan=${JSON.stringify(compact(p))}`,
      `crates=${p.crates.map((c) => `-p ${c}`).join(" ")}`,
      `check_scope=${p.checkScope}`,
      `fuzz_matrix=${JSON.stringify(fuzzMatrix(fuzzCrates(), p.fuzz))}`,
      ...Object.entries(p.jobs).map(([name, j]) => `run_${name.replaceAll("-", "_")}=${j.run}`),
    ];
    await Bun.write(out, `${(await Bun.file(out).text().catch(() => "")) + lines.join("\n")}\n`);
  }
  if (process.env.GITHUB_STEP_SUMMARY) await Bun.write(process.env.GITHUB_STEP_SUMMARY, summary(p));
  if (args.includes("--json")) console.log(JSON.stringify(p, null, 1));
  else console.log(summary(p));
}
