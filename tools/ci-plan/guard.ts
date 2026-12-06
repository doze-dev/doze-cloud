// What the planner assumes, checked against the code (check.sh runs this on every change):
//
//   1. The crate graph it reads from Cargo.lock and the manifests is the one `cargo metadata` gives: the same members,
//      the same edges between them (any kind), and the same normal and build edges (what a binary is built from).
//   2. Every path a crate reads outside its own folder (an include_str!/include_bytes!, or a test that opens a file
//      through CARGO_MANIFEST_DIR) is tied back to that crate: by rules.ts's EXTRA, by being in a crate it depends on
//      (and not in that crate's fuzz folder, which the planner treats as private), or by EVERYTHING.
//   3. The crates the rules name exist (the binary, the console's crate, every crate an EXTRA line names), and every
//      model has its generated crate, so a change to a model reaches one.
//
//   bun tools/ci-plan/guard.ts        exit 1 with every problem listed
import { existsSync, readdirSync, readFileSync, statSync } from "node:fs";
import { dirname, join, normalize, relative } from "node:path";
import { BINARY, CONSOLE } from "./decide";
import { closure, parseLock, workspace } from "./graph";
import { memberDirs, root } from "./plan";
import { EVERYTHING, EXTRA, GENERATED } from "./rules";

const problems: string[] = [];
const manifests = new Map<string, string>();
for (const dir of memberDirs("HEAD").keys()) if (existsSync(join(root, dir, "Cargo.toml"))) manifests.set(dir, readFileSync(join(root, dir, "Cargo.toml"), "utf8"));
const ws = workspace(parseLock(readFileSync(join(root, "Cargo.lock"), "utf8")), manifests);

// 1. the graph is cargo's
type Meta = { workspace_members: string[]; packages: { id: string; name: string; dependencies: { name: string; kind: string | null; path?: string }[] }[] };
const cargo = Bun.spawnSync(["cargo", "metadata", "--format-version", "1", "--locked"], { cwd: root, stdout: "pipe", stderr: "pipe" });
if (cargo.exitCode !== 0) problems.push(`cargo metadata failed: ${cargo.stderr.toString().trim().slice(0, 300)}`);
else {
  const meta = JSON.parse(cargo.stdout.toString()) as Meta;
  const members = meta.packages.filter((p) => meta.workspace_members.includes(p.id));
  const names = new Set(members.map((p) => p.name));
  const same = (a: Iterable<string>, b: Iterable<string>) => [...a].sort().join(" ") === [...b].sort().join(" ");
  if (!same(names, ws.dirs.keys())) problems.push(`members differ: cargo has ${[...names].sort().join(" ")}; the planner has ${[...ws.dirs.keys()].sort().join(" ")}`);
  for (const p of members) {
    const edges = (kinds: (string | null)[]) => new Set(p.dependencies.filter((d) => names.has(d.name) && d.name !== p.name && kinds.includes(d.kind)).map((d) => d.name));
    const any = edges([null, "dev", "build"]);
    const built = edges([null, "build"]);
    if (!same(any, ws.deps.get(p.name) ?? [])) problems.push(`${p.name}: cargo's dependencies are ${[...any].sort().join(" ")}; the planner's are ${[...(ws.deps.get(p.name) ?? [])].sort().join(" ")}`);
    if (!same(built, ws.builds.get(p.name) ?? [])) problems.push(`${p.name}: cargo builds it from ${[...built].sort().join(" ")}; the planner from ${[...(ws.builds.get(p.name) ?? [])].sort().join(" ")}`);
  }
}

// 2. reads outside a crate's folder
function rsFiles(dir: string, out: string[] = []): string[] {
  for (const e of readdirSync(dir, { withFileTypes: true })) {
    if (e.name === "target" || e.name === "fuzz" || e.name === "node_modules" || e.name === "web-dist") continue;
    const p = join(dir, e.name);
    if (e.isDirectory()) rsFiles(p, out);
    else if (e.name.endsWith(".rs")) out.push(p);
  }
  return out;
}
const memberOf = (path: string) => {
  let best: string | undefined;
  for (const [n, d] of ws.dirs) if ((path === d || path.startsWith(`${d}/`)) && (!best || d.length > (ws.dirs.get(best) as string).length)) best = n;
  return best;
};
const covered = (reader: string, path: string): boolean => {
  if (EVERYTHING.some((r) => r.test(path))) return true;
  if (EXTRA.some((e) => e.path.test(path) && e.members.includes(reader))) return true;
  const owner = memberOf(path);
  return !!owner && owner !== reader && closure(ws, reader).has(owner) && !path.startsWith(`${ws.dirs.get(owner)}/fuzz/`);
};
// `"../x"`, and the spellings joined to CARGO_MANIFEST_DIR: `"/../x"` (concat!) and `"{}/../x"` (format!).
const literal = /"(?:\{\})?\/?((?:\.\.\/)+[^"]*|\.\.)"/g;
for (const [name, dir] of ws.dirs) {
  const crateDir = join(root, dir);
  for (const f of rsFiles(crateDir)) {
    const lines = readFileSync(f, "utf8").split("\n");
    lines.forEach((line, i) => {
      if (/^\s*(\/\/|\*)/.test(line)) return;
      for (const m of line.matchAll(literal)) {
        // A placeholder (`{name}`) and what follows it is filled in at run time: the folder before it is what is read.
        const lit = m[1].replace(/\/?\{[^}]*\}.*$/, "");
        // include_str!/include_bytes! resolve from the file; everything else is taken to be joined to CARGO_MANIFEST_DIR.
        const base = /include_(str|bytes)!\(\s*"$/.test(line.slice(0, (m.index ?? 0) + 1)) ? dirname(f) : crateDir;
        const rel = relative(root, normalize(join(base, lit)));
        if (rel.startsWith("..")) continue; // outside the repository: not CI's
        if (rel === dir || rel.startsWith(`${dir}/`)) continue; // its own folder
        // A folder above the crate (the root, crates/): the path is completed by later literals; check those.
        const isAncestor = rel === "" || `${dir}/`.startsWith(`${rel}/`);
        const paths = isAncestor
          ? [...lines.slice(i, i + 12).join("\n").matchAll(/"([a-z0-9_][a-zA-Z0-9_./{}-]*\/[a-zA-Z0-9_./{}-]*)"/g)].map((x) => normalize(join(rel, x[1].replace(/\{[^}]*\}/g, "x"))))
          : [rel];
        for (const p of paths) {
          if (!p || p.startsWith("..") || p === "." || p === dir || p.startsWith(`${dir}/`) || `${dir}/`.startsWith(`${p}/`)) continue;
          if (!existsSync(join(root, p)) || !(statSync(join(root, p)).isFile() || statSync(join(root, p)).isDirectory())) continue;
          if (!covered(name, p) && !covered(name, `${p}/x`)) problems.push(`${relative(root, f)}:${i + 1}: ${name} reads ${p}, which no rule ties to it (rules.ts EXTRA)`);
        }
      }
    });
  }
}

// 3. the crates the rules name are crates, and every model has its generated crate
for (const c of [BINARY, CONSOLE, ...EXTRA.flatMap((e) => e.members)]) if (!ws.dirs.has(c)) problems.push(`the rules name ${c}, which is not a crate`);
for (const f of readdirSync(join(root, "models")).filter((n) => n.endsWith(".json"))) {
  const crate = `aws-model-${f.slice(0, -5)}`;
  if (!ws.dirs.has(crate)) problems.push(`models/${f} has no generated crate ${crate}`);
}
for (const c of ws.dirs.keys()) if (GENERATED.test(c) && !existsSync(join(root, "models", `${c.replace(GENERATED, "")}.json`))) problems.push(`${c} looks generated but models/ has no model for it`);

if (problems.length) {
  console.error(`ci-plan guard: ${problems.length} problem${problems.length === 1 ? "" : "s"}\n  ${problems.join("\n  ")}`);
  process.exit(1);
}
console.log("ci-plan guard: the planner's crate graph is cargo's, and every path read outside a crate is tied to it, every model has its crate");
