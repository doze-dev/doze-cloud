// The planner's rules, on a made-up workspace with this repository's shape: aws-core, aws-schema and aws-seal under
// everything; aws-auth, aws-wire, aws-peers and aws-gateway above them; two generated crates (aws-model-sqs, aws-model-s3)
// on aws-schema; two services (aws-sqs, aws-s3); aws-console, built from the gateway and tested against the services;
// doze-cloud on top; aws-yaml and aws-cron, which only a service uses; aws-testkit and aws-modelcheck, which nothing ships;
// codegen and xtask. Fuzzed: auth, console, core, cron, schema (whose fuzz manifest names a model), wire, yaml.
import { describe, expect, test } from "bun:test";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { type Change, decide, FUZZ_SHARDS, JOBS, MAC_CHECKS } from "./decide";
import { closure, parseLock, workspace } from "./graph";
import { DIFF, fuzzMatrix } from "./plan";
import { EVERYTHING, EXTRA, GENERATED, GENERATORS, INERT } from "./rules";

const GRAPH: Record<string, { deps: string[]; dev?: string[] }> = {
  "aws-core": { deps: [] },
  "aws-schema": { deps: [] },
  "aws-seal": { deps: [] },
  "aws-yaml": { deps: [] },
  "aws-cron": { deps: [] },
  "aws-auth": { deps: ["aws-core"] },
  "aws-wire": { deps: ["aws-auth", "aws-core", "aws-schema"], dev: ["aws-model-sqs"] },
  "aws-peers": { deps: ["aws-core", "aws-schema", "aws-seal", "aws-wire"] },
  "aws-gateway": { deps: ["aws-auth", "aws-core", "aws-peers", "aws-schema", "aws-wire"] },
  "aws-model-sqs": { deps: ["aws-schema"] },
  "aws-model-s3": { deps: ["aws-schema"] },
  "aws-testkit": { deps: ["aws-schema", "aws-wire"] },
  "aws-sqs": { deps: ["aws-core", "aws-cron", "aws-model-sqs", "aws-peers", "aws-schema", "aws-wire"], dev: ["aws-gateway"] },
  "aws-s3": { deps: ["aws-core", "aws-model-s3", "aws-peers", "aws-schema", "aws-wire", "aws-yaml"], dev: ["aws-sqs", "aws-testkit"] },
  "aws-modelcheck": { deps: ["aws-model-s3", "aws-model-sqs", "aws-schema"] },
  "aws-console": { deps: ["aws-auth", "aws-core", "aws-gateway", "aws-peers", "aws-schema", "aws-wire"], dev: ["aws-model-s3", "aws-model-sqs", "aws-s3", "aws-sqs"] },
  "doze-cloud": { deps: ["aws-auth", "aws-console", "aws-core", "aws-gateway", "aws-peers", "aws-s3", "aws-schema", "aws-sqs", "aws-wire"] },
  codegen: { deps: [] },
  xtask: { deps: [] },
};
const LOCK = `version = 4\n${Object.entries(GRAPH)
  .map(([n, g]) => `[[package]]\nname = "${n}"\nversion = "0.0.0"\ndependencies = ${JSON.stringify([...g.deps, ...(g.dev ?? []), "bytes"])}\n`)
  .join("")}[[package]]\nname = "bytes"\nversion = "1.0.0"\nsource = "registry+https://github.com/rust-lang/crates.io-index"\nchecksum = "bb"\n`;
const manifest = (name: string) =>
  `[package]\nname = "${name}"\n[dependencies]\n${GRAPH[name].deps.map((d) => `${d} = { path = "../${d}" }`).join("\n")}\n[dev-dependencies]\n${(GRAPH[name].dev ?? []).map((d) => `${d} = { path = "../${d}" }`).join("\n")}\n`;
const ROOT = ["xtask", "codegen"];
const ws = workspace(parseLock(LOCK), new Map(Object.keys(GRAPH).map((n) => [ROOT.includes(n) ? n : `crates/${n}`, manifest(n)])));
const FUZZ = ["aws-auth", "aws-console", "aws-core", "aws-cron", "aws-schema", "aws-wire", "aws-yaml"];
const FUZZ_DEPS = { "aws-schema": ["aws-schema", "aws-model-sqs"] };
const plan = (files: string[], more: Partial<Change> = {}) => decide(ws, FUZZ, { files, fuzzDeps: FUZZ_DEPS, ...more });
const ran = (p: ReturnType<typeof plan>) => Object.entries(p.jobs).filter(([, j]) => j.run).map(([n]) => n);
/** The parts of `cargo xtask mac-check` the plan asks a Mac for. */
const mac = (p: ReturnType<typeof plan>) => MAC_CHECKS.filter((n) => p.mac[n].run);
const ALL = [...JOBS];
const EVERY = Object.keys(GRAPH).sort();
const RUST = ["check", "windows"];

describe("the graph", () => {
  test("every crate that depends on a crate, directly or not", () => {
    expect([...(ws.rdeps.get("aws-yaml") ?? [])].sort()).toEqual(["aws-console", "aws-s3", "doze-cloud"]);
    expect([...(ws.rdeps.get("aws-gateway") ?? [])].sort()).toEqual(["aws-console", "aws-s3", "aws-sqs", "doze-cloud"]);
    expect([...(ws.rdeps.get("aws-schema") ?? [])].sort()).toEqual(EVERY.filter((n) => !["aws-schema", "aws-core", "aws-seal", "aws-yaml", "aws-cron", "aws-auth", "codegen", "xtask"].includes(n)));
  });
  test("a dev-dependency is an edge for tests and not for the binary", () => {
    expect(ws.deps.get("aws-console")?.has("aws-sqs")).toBe(true);
    expect(ws.builds.get("aws-console")?.has("aws-sqs")).toBe(false);
    expect(closure(ws, "doze-cloud", "builds").has("aws-testkit")).toBe(false);
    expect(closure(ws, "aws-console", "builds").has("aws-model-sqs")).toBe(false);
  });
  test("a member outside crates/ (xtask, codegen) is a member", () => {
    expect(ws.dirs.get("codegen")).toBe("codegen");
    expect(ws.dirs.get("xtask")).toBe("xtask");
  });
});

describe("everything", () => {
  test.each([
    ".github/workflows/ci.yml", ".github/workflows/modules-release.yml", ".github/ci/check.sh", "xtask/src/gates.rs", "xtask/weight-limits.txt",
    "Cargo.toml", "Cargo.lock", "rust-toolchain.toml", "deny.toml", "tools/ci-plan/rules.ts", "clippy.toml", "rustfmt.toml",
    ".cargo/config.toml", ".gitattributes",
  ])("%s runs every job over every crate", (f) => {
    const p = plan([f]);
    expect(p.full).toBe(true);
    expect(ran(p)).toEqual(ALL);
    expect(p.crates).toEqual(EVERY);
    expect(p.checkScope).toBe("all");
    expect(p.fuzz).toEqual(FUZZ);
  });
  test("a file no rule places runs everything, and is named", () => {
    const p = plan(["docs/aws/COMPATIBILITY.md", "newfolder/thing.txt"]);
    expect(p.full).toBe(true);
    expect(p.unplaced).toEqual(["newfolder/thing.txt"]);
    expect(p.why).toContain("newfolder/thing.txt");
    expect(ran(p)).toEqual(ALL);
  });
  test("a file in crates/ that belongs to no crate, a tool nobody listed, a new dotfile: all unplaced", () => {
    for (const f of ["crates/README.md", "tools/new-recorder/run.ts", "tools/new.ts", ".editorconfig", "console2/x.ts"]) expect(plan([f]).full).toBe(true);
  });
  test("a forced run (the merge queue, the nightly run, ci-all) is everything even with no change", () => {
    const p = plan([], { full: "the merge queue" });
    expect(ran(p)).toEqual(ALL);
    expect(p.why).toBe("the merge queue");
    expect(p.crates).toEqual(EVERY);
  });
  test("one everything-file among selective ones still runs everything", () => {
    expect(ran(plan(["docs/port/weight.md", "crates/aws-testkit/src/lib.rs", "deny.toml"]))).toEqual(ALL);
  });
});

describe("docs and notes", () => {
  test.each([
    "README.md", "AGENTS.md", "CLAUDE.md", "SECURITY.md", "docs/aws/COMPATIBILITY.md", "docs/port/weight.md",
    "LICENSE", "NOTICE", "justfile", ".gitignore", ".prototools", "models/PROVENANCE.md", "packaging/aws/smoke.sh", "packaging/homebrew/doze-cloud.rb.tmpl", "conformance/tests/test_sqs.py", "conformance/results.tsv",
    "conformance/uv.lock", "tools/aws-rec/record.ts", "tools/compat/generate.ts", "tools/conformance/snap.ts", "tools/aws-parity/parity.ts",
    "tools/gen-tz-rules.ts", "tools/loop-probe.ts",
  ])("%s runs no job", (f) => {
    const p = plan([f]);
    expect(p.full).toBe(false);
    expect(ran(p)).toEqual([]);
    expect(p.checkScope).toBe("none");
  });
  test("no change at all runs no job", () => {
    expect(ran(plan([]))).toEqual([]);
  });
  test("a note inside a crate is that crate's change, not a doc (a test may read it)", () => {
    expect(plan(["crates/aws-wire/tests/data/README.md"]).crates).toContain("aws-wire");
  });
});

describe("a crate's change", () => {
  test("the binary alone: checked, booted, weighed and driven by the browsers; nothing fuzzed", () => {
    const p = plan(["crates/doze-cloud/src/main.rs"]);
    expect(p.crates).toEqual(["doze-cloud"]);
    expect(ran(p)).toEqual([...RUST, "modules", "weight-aws", "console-e2e"]);
    expect(p.fuzz).toEqual([]);
    expect(p.checkScope).toBe("crates");
  });
  test("a service: itself, the console's tests and the binary; no browser run", () => {
    const p = plan(["crates/aws-sqs/src/lib.rs"]);
    expect(p.crates).toEqual(["aws-console", "aws-s3", "aws-sqs", "doze-cloud"]);
    expect(ran(p)).toEqual([...RUST, "modules", "weight-aws", "fuzz"]);
    expect(p.fuzz).toEqual(["aws-console"]);
    expect(p.jobs["console-e2e"].run).toBe(false);
    expect(p.jobs["console-check"].run).toBe(false);
  });
  test("a parser only a service uses: that service and what stands on it, and its own fuzzer", () => {
    const p = plan(["crates/aws-yaml/src/lib.rs"]);
    expect(p.crates).toEqual(["aws-console", "aws-s3", "aws-yaml", "doze-cloud"]);
    expect(p.fuzz).toEqual(["aws-console", "aws-yaml"]);
    expect(ran(p)).toEqual([...RUST, "modules", "weight-aws", "fuzz"]);
  });
  test("a crate the console's server is built from runs the browsers", () => {
    for (const c of ["aws-gateway", "aws-peers", "aws-wire", "aws-schema", "aws-core", "aws-auth", "aws-seal"]) expect(ran(plan([`crates/${c}/src/lib.rs`]))).toContain("console-e2e");
    for (const c of ["aws-sqs", "aws-s3", "aws-yaml", "aws-cron", "aws-testkit", "aws-modelcheck", "aws-model-sqs"]) expect(ran(plan([`crates/${c}/src/lib.rs`]))).not.toContain("console-e2e");
  });
  test("the schema crate reaches nearly every crate and every fuzzer built on it", () => {
    const p = plan(["crates/aws-schema/src/lib.rs"]);
    expect(p.crates).toEqual(EVERY.filter((n) => !["aws-core", "aws-seal", "aws-yaml", "aws-cron", "aws-auth", "codegen", "xtask"].includes(n)));
    expect(p.fuzz).toEqual(["aws-console", "aws-schema", "aws-wire"]);
  });
  test("a test file is a change like any other: the crates that depend on it are retested (their tests may read it)", () => {
    expect(plan(["crates/aws-sqs/tests/fixtures/queue.json"]).crates).toEqual(["aws-console", "aws-s3", "aws-sqs", "doze-cloud"]);
  });
  test("a crate nothing ships: tested (with the crates whose tests use it), not weighed", () => {
    expect(ran(plan(["crates/aws-modelcheck/tests/agree.rs"]))).toEqual(RUST);
    // aws-s3's tests use the testkit, and the console's tests and the binary stand on aws-s3.
    const p = plan(["crates/aws-testkit/src/lib.rs"]);
    expect(p.crates).toEqual(["aws-console", "aws-s3", "aws-testkit", "doze-cloud"]);
    expect(ran(p)).toEqual([...RUST, "modules", "fuzz"]);
  });
  test("a crate's manifest also runs supply-chain", () => {
    expect(ran(plan(["crates/aws-auth/Cargo.toml"]))).toContain("supply-chain");
    expect(ran(plan(["crates/aws-auth/src/lib.rs"]))).not.toContain("supply-chain");
  });
  test("a moved file counts at both paths (the diff is taken without rename detection)", () => {
    expect(DIFF).toContain("--no-renames");
    expect(plan(["crates/aws-auth/src/a.rs", "docs/a.rs"]).crates).toContain("aws-auth");
  });
});

describe("generated code", () => {
  const models = ["aws-model-s3", "aws-model-sqs"];
  const reached = EVERY.filter((n) => !["aws-core", "aws-schema", "aws-seal", "aws-yaml", "aws-cron", "aws-auth", "codegen", "xtask"].includes(n));
  test("a model: every generated crate counts as changed, with everything that depends on one", () => {
    const p = plan(["models/sqs.json"]);
    expect(p.changed).toEqual([...models, "aws-modelcheck"]);
    expect(p.crates).toEqual(reached);
    expect(p.crates).toContain("aws-modelcheck");
    expect(ran(p)).toEqual([...RUST, "modules", "weight-aws", "fuzz"]);
    // aws-schema's fuzz manifest names a model; aws-wire tests against one, aws-console against both.
    expect(p.fuzz).toEqual(["aws-console", "aws-schema", "aws-wire"]);
  });
  test("the generator or an overlay: the same, and the generator itself", () => {
    for (const f of ["codegen/src/emit.rs", "codegen/overlays/sqs.json"]) {
      const p = plan([f]);
      expect(p.changed).toEqual([...models, "codegen"]);
      expect(p.crates).toEqual([...reached, "codegen"].sort());
    }
    expect(ran(plan(["codegen/Cargo.toml"]))).toContain("supply-chain");
  });
  test("a generated file edited by hand puts its crate among the checked ones (check.sh then runs codegen --check)", () => {
    const p = plan(["crates/aws-model-sqs/src/tables.rs"]);
    expect(p.crates).toContain("aws-model-sqs");
    expect(p.crates.some((c) => GENERATED.test(c))).toBe(true);
  });
  test("the table of AWS services: aws-gateway is retested and codegen --check runs, the model crates are not rebuilt", () => {
    const p = plan(["models/aws-services.tsv"]);
    expect(p.changed).toEqual(["aws-gateway", "aws-modelcheck", "codegen"]);
    expect(p.changed.some((c) => GENERATED.test(c))).toBe(false);
    expect(plan(["tools/models/services.ts"]).crates).toEqual([]);
  });
  test("the rules for generated code name the models, the generator and the model crates", () => {
    for (const f of ["models/sqs.json", "codegen/src/main.rs", "codegen/overlays/s3.json"]) expect(GENERATORS.some((r) => r.test(f))).toBe(true);
    for (const f of ["models/PROVENANCE.md", "crates/aws-model-sqs/src/lib.rs"]) expect(GENERATORS.some((r) => r.test(f))).toBe(false);
    expect(GENERATED.test("aws-model-sqs")).toBe(true);
    expect(GENERATED.test("aws-modelcheck")).toBe(false);
  });
});

describe("the console", () => {
  test("its sources: both console jobs, and aws-console's tests alone (they hash the sources against the bundle)", () => {
    for (const f of ["console/apps/aws/src/pages/home.tsx", "console/packages/ui/src/lib/api.ts", "console/apps/gallery/e2e/gallery.spec.ts", "console/bun.lock"]) {
      const p = plan([f]);
      expect(p.crates).toEqual(["aws-console"]);
      expect(ran(p)).toEqual([...RUST, "console-check", "console-e2e"]);
      expect(p.fuzz).toEqual([]);
    }
  });
  test("the committed bundle is aws-console's own file: the binary is rebuilt, weighed and booted too", () => {
    const p = plan(["console/apps/aws/src/pages/home.tsx", "crates/aws-console/web-dist/index.html", "crates/aws-console/web-dist/source-hash.txt"]);
    expect(p.crates).toEqual(["aws-console", "doze-cloud"]);
    expect(ran(p)).toEqual([...RUST, "modules", "weight-aws", "console-check", "console-e2e", "fuzz"]);
    expect(p.fuzz).toEqual(["aws-console"]);
  });
  test("a bundle edited by hand, with no source change, still runs console-check (which rebuilds and compares it)", () => {
    expect(ran(plan(["crates/aws-console/web-dist/index.html"]))).toContain("console-check");
  });
  test("the console's Rust (it writes the API types the sources compile against) runs both console jobs", () => {
    const p = ran(plan(["crates/aws-console/src/api/types.rs"]));
    expect(p).toContain("console-check");
    expect(p).toContain("console-e2e");
  });
});

describe("fuzz folders and files outside the crates", () => {
  test("a fuzz folder: its targets, and its crate's tests alone", () => {
    const p = plan(["crates/aws-wire/fuzz/seeds/fuzz_frame/a"]);
    expect(p.crates).toEqual(["aws-wire"]);
    expect(p.fuzz).toEqual(["aws-wire"]);
    expect(ran(p)).toEqual([...RUST, "fuzz"]);
    expect(ran(plan(["crates/aws-wire/fuzz/Cargo.toml"]))).toContain("supply-chain");
  });
  test("a crate a fuzz manifest names, which the fuzzed crate does not itself use, runs that fuzzer", () => {
    expect(plan(["crates/aws-model-sqs/src/lib.rs"]).fuzz).toContain("aws-schema");
    expect(plan(["crates/aws-model-s3/src/lib.rs"]).fuzz).not.toContain("aws-schema");
  });
  test("the hooks: xtask's tests (they run the hooks' shell test)", () => {
    const p = plan([".githooks/pre-push"]);
    expect(p.crates).toEqual(["xtask"]);
    expect(ran(p)).toEqual(RUST);
  });
  test("the compatibility notes: aws-gateway embeds their held keys, doze-cloud's tests check them", () => {
    const p = plan(["docs/aws/compatibility-notes.toml"]);
    expect(p.crates).toEqual(["aws-gateway", "doze-cloud"]);
    expect(ran(p)).toEqual([...RUST, "modules"]);
  });
});

describe("the fuzz shards", () => {
  const all = ["a", "b", "c", "d", "e"];
  test("a full run splits every fuzzed crate as the nightly run does: every second one, by name", () => {
    expect(FUZZ_SHARDS).toBe(2);
    expect(fuzzMatrix(all, all)).toEqual({ include: [{ shard: 1, crates: "a c e" }, { shard: 2, crates: "b d" }] });
    expect(fuzzMatrix(["c", "a", "b"], ["a", "b", "c"])).toEqual({ include: [{ shard: 1, crates: "a c" }, { shard: 2, crates: "b" }] });
  });
  test("a planned run keeps each crate in its own shard and drops a shard with nothing to fuzz", () => {
    expect(fuzzMatrix(all, ["c", "d"])).toEqual({ include: [{ shard: 1, crates: "c" }, { shard: 2, crates: "d" }] });
    expect(fuzzMatrix(all, ["b"])).toEqual({ include: [{ shard: 2, crates: "b" }] });
    expect(fuzzMatrix(all, [])).toEqual({ include: [] });
  });
});

describe("macOS: checked on a Mac, never in CI", () => {
  test("no macOS part is a job of the plan, whatever changed", () => {
    for (const p of [plan(["crates/doze-cloud/src/main.rs"]), plan([], { full: "the nightly run" })]) expect(Object.keys(p.jobs)).toEqual(ALL);
  });
  test("any crate asks for the lint and tests there, doze-cloud for the module too", () => {
    expect(mac(plan(["crates/doze-cloud/src/main.rs"]))).toEqual(["macos-check", "macos-modules"]);
    // In words: macos-check for each crate the change reaches, macos-modules whole, and both whole when everything runs.
    expect(plan(["crates/aws-modelcheck/tests/agree.rs"]).macWords).toEqual(["macos-check:aws-modelcheck"]);
    const words = plan(["crates/doze-cloud/src/main.rs"]).macWords;
    expect(words).toContain("macos-check:doze-cloud");
    expect(words.at(-1)).toBe("macos-modules");
    expect(plan(["Cargo.lock"]).macWords).toEqual([...MAC_CHECKS]);
    expect(plan(["README.md"]).macWords).toEqual([]);
    expect(mac(plan(["crates/aws-modelcheck/tests/agree.rs"]))).toEqual(["macos-check"]);
    expect(mac(plan([".githooks/pre-push"]))).toEqual(["macos-check"]);
  });
  test("a file that runs everything asks for all of it; docs for nothing", () => {
    for (const f of ["Cargo.lock", ".github/ci/modules.sh", "newfolder/thing.txt"]) expect(mac(plan([f]))).toEqual([...MAC_CHECKS]);
    for (const f of ["README.md", "docs/port/weight.md"]) expect(mac(plan([f]))).toEqual([]);
  });
});

describe("ci.yml", () => {
  const yml = Bun.YAML.parse(readFileSync(join(import.meta.dir, "../../.github/workflows/ci.yml"), "utf8")) as { jobs: Record<string, { if?: string; needs?: string | string[]; outputs?: Record<string, string>; "runs-on": string; strategy?: unknown }> };
  test("no job runs on macOS", () => {
    for (const [name, j] of Object.entries(yml.jobs)) expect(`${name} ${JSON.stringify([j["runs-on"], j.strategy])}`).not.toMatch(/macos|darwin/i);
  });
  test("every planned job is a job that asks the plan, and all-green waits for it", () => {
    for (const j of ALL) {
      const key = `run_${j.replaceAll("-", "_")}`;
      expect(yml.jobs[j]?.if).toBe(`needs.plan.outputs.${key} == 'true'`);
      expect(yml.jobs[j]?.needs).toBe("plan");
      expect(Object.keys(yml.jobs.plan.outputs ?? {})).toContain(key);
      expect(yml.jobs["all-green"].needs).toContain(j);
    }
  });
  test("no job runs outside the plan", () => {
    expect(Object.keys(yml.jobs).sort()).toEqual([...ALL, "gate", "plan", "all-green", "nightly-report"].sort());
    expect([...(yml.jobs["all-green"].needs as string[])].sort()).toEqual([...ALL, "gate", "plan"].sort());
  });
});

describe("the rules", () => {
  test("no path is both inert and something a rule acts on", () => {
    for (const f of [".github/x", "xtask/x", "Cargo.lock", "tools/ci-plan/x"]) {
      expect(EVERYTHING.some((r) => r.test(f))).toBe(true);
      expect(INERT.some((r) => r.test(f))).toBe(false);
    }
    for (const f of ["models/sqs.json", "codegen/src/main.rs", "console/package.json", ".githooks/pre-push"]) {
      expect(INERT.some((r) => r.test(f))).toBe(false);
      expect(EVERYTHING.some((r) => r.test(f))).toBe(false);
    }
  });
  test("every job EXTRA names is a job, and every crate it names is in the workspace", () => {
    for (const e of EXTRA) {
      for (const j of e.jobs) expect(ALL).toContain(j as (typeof ALL)[number]);
      for (const m of e.members) expect(ws.dirs.has(m)).toBe(true);
    }
  });
  test("every plan names every job", () => {
    expect(Object.keys(plan([]).jobs)).toEqual(ALL);
    expect(Object.keys(plan(["Cargo.lock"]).jobs)).toEqual(ALL);
  });
});
