// The workspace as the planner sees it, read from files alone (no cargo, no network): the members and their folders
// from the root manifest, and every dependency edge (normal, dev and build, every target) from Cargo.lock, which lists
// them all for workspace members too. `bun tools/ci-plan/guard.ts` holds this graph to `cargo metadata`'s.

export type Lock = Map<string, LockPackage>;
export type LockPackage = { name: string; version: string; source?: string; deps: string[] };

/** Cargo.lock's packages, keyed `name@version` (a workspace member has no `source`). A dependency is written `name` when
 * one version is locked and `name version` when several are; both are turned into the `name@version` key. */
export function parseLock(text: string): Lock {
  const doc = Bun.TOML.parse(text) as { package?: { name: string; version: string; source?: string; dependencies?: string[] }[] };
  const pkgs = doc.package ?? [];
  const versions = new Map<string, string[]>();
  for (const p of pkgs) versions.set(p.name, [...(versions.get(p.name) ?? []), p.version]);
  const out: Lock = new Map();
  for (const p of pkgs) {
    const deps = (p.dependencies ?? []).map((d) => {
      const [name, version] = d.split(" ");
      return `${name}@${version ?? versions.get(name)?.[0]}`;
    });
    out.set(`${p.name}@${p.version}`, { name: p.name, version: p.version, source: p.source, deps });
  }
  return out;
}

export type Workspace = {
  /** member name -> its folder, relative to the root (`crates/aws-wire`). */
  dirs: Map<string, string>;
  /** member name -> the members it depends on (any kind). */
  deps: Map<string, Set<string>>;
  /** member name -> every member that depends on it, directly or not. */
  rdeps: Map<string, Set<string>>;
  /** member name -> the members it is built from: normal and build dependencies only, read from its manifest (what a
   * shipped binary contains; dev-dependencies never reach it). */
  builds: Map<string, Set<string>>;
};

/** A manifest's normal and build dependencies (every target, optional ones included), by package name. */
function shippedDeps(text: string): string[] {
  const t = Bun.TOML.parse(text) as Record<string, unknown>;
  const tables: Record<string, unknown>[] = [];
  const take = (o: Record<string, unknown>) => {
    for (const k of ["dependencies", "build-dependencies"]) if (o[k]) tables.push(o[k] as Record<string, unknown>);
  };
  take(t);
  for (const tg of Object.values((t.target ?? {}) as Record<string, Record<string, unknown>>)) take(tg);
  const out: string[] = [];
  for (const tb of tables)
    for (const [key, v] of Object.entries(tb)) out.push(typeof v === "object" && v && "package" in v ? String((v as { package: string }).package) : key);
  return out;
}

/** The members and their edges. `manifests` maps a member's folder to its Cargo.toml text. */
export function workspace(lock: Lock, manifests: Map<string, string>): Workspace {
  const dirs = new Map<string, string>();
  for (const [dir, text] of manifests) {
    const name = (Bun.TOML.parse(text) as { package?: { name?: string } }).package?.name;
    if (name) dirs.set(name, dir);
  }
  const members = [...lock.values()].filter((p) => !p.source && dirs.has(p.name));
  const keyOf = new Map(members.map((p) => [`${p.name}@${p.version}`, p.name]));
  const deps = new Map<string, Set<string>>();
  for (const p of members) deps.set(p.name, new Set(p.deps.map((d) => keyOf.get(d)).filter((d): d is string => !!d && d !== p.name)));
  for (const n of dirs.keys()) if (!deps.has(n)) deps.set(n, new Set());
  const direct = new Map<string, Set<string>>();
  for (const n of deps.keys()) direct.set(n, new Set());
  for (const [n, ds] of deps) for (const d of ds) direct.get(d)?.add(n);
  const rdeps = new Map<string, Set<string>>();
  for (const n of deps.keys()) {
    const seen = new Set<string>();
    const stack = [n];
    while (stack.length) for (const r of direct.get(stack.pop() as string) ?? []) if (!seen.has(r)) (seen.add(r), stack.push(r));
    rdeps.set(n, seen);
  }
  const builds = new Map<string, Set<string>>();
  for (const [dir, text] of manifests) {
    const name = [...dirs].find(([, d]) => d === dir)?.[0];
    if (name) builds.set(name, new Set(shippedDeps(text).filter((d) => dirs.has(d) && d !== name)));
  }
  return { dirs, deps, rdeps, builds };
}

/** Every member a member needs, directly or not: to build and test it (`deps`), or only to build it (`builds`). */
export function closure(ws: Workspace, name: string, kind: "deps" | "builds" = "deps"): Set<string> {
  const edges = ws[kind];
  const seen = new Set<string>();
  const stack = [name];
  while (stack.length) for (const d of edges.get(stack.pop() as string) ?? []) if (!seen.has(d)) (seen.add(d), stack.push(d));
  return seen;
}
