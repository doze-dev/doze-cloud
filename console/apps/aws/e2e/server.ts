// A real doze-cloud for the browser tests: started on ports of its own with an empty data directory, called with the real AWS
// CLI, and stopped by its pid. Nothing here is a fixture: the pages under test read what this process answers.
//
// Nothing outlives a run. A server uses no container engine unless its test names one (NO_ENGINE), so a service a test makes
// starts nothing on the engine of whoever runs the tests. One that does have an engine removes its containers and networks as it
// stops; if it was killed or died instead, `stop` starts it once more over its data directory, whose record of the engine is the
// only way to what it left, before that directory goes. A test that is cut off (a timeout) never reaches its `stop`: its server
// is told to stop when the process that started it exits.
import { type ChildProcess, execFileSync, spawn } from "node:child_process";
import { closeSync, existsSync, mkdtempSync, openSync, readFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { createServer } from "node:net";
import { join } from "node:path";

const repo = join(import.meta.dirname, "../../../..");

/** The binary under test: `DOZE_CLOUD_AWS_BIN`, else the debug build in `CARGO_TARGET_DIR` (or the repo's `target/`). */
export function binary(): string {
  const bin = process.env.DOZE_CLOUD_AWS_BIN ?? join(process.env.CARGO_TARGET_DIR ?? join(repo, "target"), "debug", process.platform === "win32" ? "doze-cloud.exe" : "doze-cloud");
  if (!existsSync(bin)) throw new Error(`no doze-cloud at ${bin}: run \`bun run build\` in console/apps/aws, then \`cargo build -p doze-cloud\` (or set DOZE_CLOUD_AWS_BIN)`);
  return bin;
}

export type Running = { pid: number; endpoint: string; console: string; dataDir: string; account: string; stop(): Promise<void> };

/** `DOCKER_HOST` for every server: a socket that is not there. It is the only place looked unless `--containers-socket` or
 * `--containers-engine` names another (aws-containers' find.rs), so no engine of this machine is found by looking around. */
export const NO_ENGINE = "/nonexistent/doze-e2e/docker.sock";

/** The servers started here and not yet ended, by pid. */
const alive = new Set<number>();
process.on("exit", () => {
  for (const pid of alive) {
    try {
      process.kill(pid, "SIGTERM");
    } catch {
      // It ended by itself.
    }
  }
});

/** A started process: whether it has ended, and whether it ended by itself with 0 (as a server asked to stop does). */
type Child = { pid: number; exited: () => boolean; clean: () => boolean };

/** Starts the binary; its output goes to `logPath`. */
function launch(argv: string[], logPath: string): Child {
  const fd = openSync(logPath, "w");
  const child: ChildProcess = spawn(binary(), argv, { stdio: ["ignore", fd, fd], env: { ...process.env, DOCKER_HOST: `unix://${NO_ENGINE}` } });
  closeSync(fd);
  const pid = child.pid;
  if (pid === undefined) throw new Error("doze-cloud did not start");
  let exited = false;
  let clean = false;
  alive.add(pid);
  child.once("exit", (code) => {
    exited = true;
    clean = code === 0;
    alive.delete(pid);
  });
  return { pid, exited: () => exited, clean: () => clean };
}

/** Stops the process: asked first, killed when it has not ended in 10 s. */
async function end(p: Child): Promise<void> {
  if (p.exited()) return;
  process.kill(p.pid, "SIGTERM");
  if (await until("doze-cloud stopping", async () => p.exited(), 10_000).then(() => true, () => false)) return;
  process.kill(p.pid, "SIGKILL");
  await until("doze-cloud killed", async () => p.exited(), 5_000);
}

/** After a server that did not end cleanly: what it left on its engine goes, by the sweep of one more start over its data
 * directory (which lists the engine in `containers-used` until nothing is left there). It serves STS alone, so that no service of
 * ECS starts its tasks again. */
async function clearEngine(argv: string[], dataDir: string, logPath: string): Promise<void> {
  const used = join(dataDir, "containers-used");
  if (!existsSync(used)) return;
  const again = launch([...argv, "--services", "sts"], logPath);
  try {
    await until(`the engine cleared of what a killed server left (its data directory, ${dataDir}, is kept)`, async () => !existsSync(used), 60_000);
  } finally {
    await end(again);
  }
}

export const ACCOUNT = "111122223333";

async function until(what: string, probe: () => Promise<boolean>, ms = 15_000): Promise<void> {
  const end = Date.now() + ms;
  for (;;) {
    if (await probe().catch(() => false)) return;
    if (Date.now() > end) throw new Error(`${what} did not happen in ${ms} ms`);
    await new Promise((r) => setTimeout(r, 100));
  }
}

/** How long one start may take before it is tried again, and how many tries (a loaded CI runner has been seen not to answer
 * within 15 s once; the output of every try is kept so a hang is diagnosable). */
const START_MS = 30_000;
const START_TRIES = 3;

/** Linux hands 32768-60999 to outgoing connections (a browser's, a test's own), and one of those can hold a port a start wanted between
 * the probe and the bind: the ports a spec names there (they were 44690-46300) are not asked for at all. */
const EPHEMERAL = 32_768;

/** Whether both ports can be listened on now (a probe: bound on loopback, then let go). */
async function pairFree(a: number, b: number): Promise<boolean> {
  const free = (port: number) =>
    new Promise<boolean>((resolve) => {
      const probe = createServer();
      probe.once("error", () => resolve(false));
      probe.listen(port, "127.0.0.1", () => probe.close(() => resolve(true)));
    });
  return (await free(a)) && (await free(b));
}

/** Two free neighbouring ports from 20000-28999 (below the range Linux gives to outgoing connections, which once held a port a test
 * wanted), from a random place in it so that two runs seldom probe the same ones. */
async function freePair(not: readonly number[]): Promise<[number, number]> {
  for (let i = 0; i < 200; i++) {
    const a = 20_000 + Math.floor(Math.random() * 4_500) * 2;
    if (!not.includes(a) && (await pairFree(a, a + 1))) return [a, a + 1];
  }
  throw new Error("no free pair of ports between 20000 and 28999");
}

/** Starts doze-cloud with its console on the two ports and waits until both answer. `dataDir`: start again over the same
 * state (a restart); otherwise a new, empty directory that `stop` removes. A start that never answers is killed by its pid and
 * tried once more; when the last try fails the error carries what the process printed. Neither a new state nor a restart over one needs
 * these exact ports: they are tried first, and when they are taken, or a try failed, the next try is on another free pair (so read
 * `endpoint` and `console` from what is returned, never the ports asked for). */
export async function start(listenPort: number, consolePort: number, options: { dataDir?: string; args?: string[] } = {}): Promise<Running> {
  const own = options.dataDir === undefined;
  const dataDir = options.dataDir ?? mkdtempSync(join(tmpdir(), "doze-cloud-e2e-"));
  let endpoint = `http://127.0.0.1:${listenPort}`;
  let consoleUrl = `http://127.0.0.1:${consolePort}`;
  const argvFor = (l: number, c: number) => ["aws", "--listen", `127.0.0.1:${l}`, "--console", `127.0.0.1:${c}`, "--data-dir", dataDir, "--account", ACCOUNT, ...(options.args ?? [])];
  let argv = argvFor(listenPort, consolePort);
  const notes: string[] = [];
  for (let attempt = 1; attempt <= START_TRIES; attempt++) {
    if (attempt > 1 || listenPort >= EPHEMERAL || consolePort >= EPHEMERAL || !(await pairFree(listenPort, consolePort))) {
      const [l, c] = await freePair([listenPort]);
      endpoint = `http://127.0.0.1:${l}`;
      consoleUrl = `http://127.0.0.1:${c}`;
      argv = argvFor(l, c);
    }
    const logDir = mkdtempSync(join(tmpdir(), "doze-cloud-e2e-log-"));
    const logPath = join(logDir, "out.log");
    const child = launch(argv, logPath);
    const { pid, exited } = child;
    const began = Date.now();
    try {
      await ready(consoleUrl, START_MS, () => (exited() ? `it exited at start (are ports ${listenPort} and ${consolePort} free?)` : undefined));
    } catch (e) {
      notes.push(`try ${attempt} (${Date.now() - began} ms, ${exited() ? "exited" : "still running"}): ${(e as Error).message}; it printed: ${tail(logPath)}`);
      if (!exited()) {
        process.kill(pid, "SIGKILL");
        await until("doze-cloud killed", async () => exited(), 5_000).catch(() => undefined);
      }
      continue;
    }
    return {
      pid,
      endpoint: said(logPath) ?? endpoint,
      console: consoleUrl,
      dataDir,
      account: ACCOUNT,
      async stop() {
        // By its pid, never by its name: other doze-cloud processes on this machine are not this test's.
        await end(child);
        if (own) {
          if (!child.clean()) await clearEngine(argv, dataDir, logPath);
          rmSync(dataDir, { recursive: true, force: true });
        }
        rmSync(logDir, { recursive: true, force: true });
      },
    };
  }
  if (own) rmSync(dataDir, { recursive: true, force: true });
  throw new Error(`doze-cloud on ${consoleUrl} did not start in ${START_TRIES} tries:\n${notes.join("\n")}`);
}

/** Polls the console's /healthz until it answers; a probe that fails is only "not yet", but `gone` (the process is dead) ends the wait at once. */
async function ready(consoleUrl: string, ms: number, gone: () => string | undefined): Promise<void> {
  const end = Date.now() + ms;
  for (;;) {
    const why = gone();
    if (why !== undefined) throw new Error(why);
    if (await fetch(`${consoleUrl}/healthz`, { signal: AbortSignal.timeout(2_000) }).then((r) => r.ok, () => false)) return;
    if (Date.now() > end) throw new Error(`no answer from ${consoleUrl}/healthz in ${ms} ms`);
    await new Promise((r) => setTimeout(r, 100));
  }
}

/** The address it tells people (its ready block's `endpoint`), which its console shows: by the name `localhost` where that is found. */
function said(path: string): string | undefined {
  return /^ *endpoint +(http\S+)/m.exec(readFileSync(path, "utf8"))?.[1];
}

/** The last 1,500 bytes of what the process printed (its log is the only evidence a hung start leaves). */
function tail(path: string): string {
  try {
    const text = readFileSync(path, "utf8");
    return text.length === 0 ? "(nothing)" : text.slice(-1_500);
  } catch {
    return "(no log)";
  }
}

/** Fails when the binary serves another bundle than the one in web-dist (a binary built before the last `bun run build`),
 * or the placeholder: the tests would be looking at old pages. */
export async function assertCurrentBundle(consoleUrl: string): Promise<void> {
  const served = await (await fetch(`${consoleUrl}/`)).text();
  if (served.includes("is not built yet")) throw new Error("this doze-cloud serves the placeholder page: run `bun run build` in console/apps/aws, then `cargo build -p doze-cloud`");
  const built = readFileSync(join(repo, "crates/aws-console/web-dist/index.html"), "utf8");
  const scripts = (html: string) => [...html.matchAll(/assets\/[\w.-]+\.(?:js|css)/g)].map((m) => m[0]).sort();
  if (scripts(served).join() !== scripts(built).join()) throw new Error(`this doze-cloud was built before the bundle in web-dist (it serves ${scripts(served).join(", ")}): run \`cargo build -p doze-cloud\``);
}

/** One call with the real AWS CLI against `endpoint`, signed with dummy credentials (doze-cloud trusts any key by default).
 * Returns its exit code and what it printed; a call that fails is not thrown, it is a result. */
export function aws(endpoint: string, args: string[], options: { accessKey?: string; region?: string; /** Total attempts the CLI makes (retries included); 1 by default, so a test sees each call once. */ attempts?: number } = {}): { code: number; out: string } {
  const env = { ...process.env, AWS_ENDPOINT_URL: endpoint, AWS_ACCESS_KEY_ID: options.accessKey ?? "AKIADOZEE2E00000001", AWS_SECRET_ACCESS_KEY: "dummy", AWS_DEFAULT_REGION: options.region ?? "us-east-1", AWS_PAGER: "", AWS_EC2_METADATA_DISABLED: "true", AWS_MAX_ATTEMPTS: String(options.attempts ?? 1) };
  delete (env as Record<string, string | undefined>).AWS_PROFILE;
  delete (env as Record<string, string | undefined>).AWS_SESSION_TOKEN;
  try {
    return { code: 0, out: execFileSync("aws", args, { env, encoding: "utf8", stdio: ["ignore", "pipe", "pipe"], timeout: 120_000 }) };
  } catch (e) {
    const err = e as { status?: number; stdout?: string; stderr?: string; message: string };
    if (err.status === undefined || err.status === null) throw new Error(`the AWS CLI could not be run: ${err.message}`, { cause: e });
    return { code: err.status, out: `${err.stdout ?? ""}${err.stderr ?? ""}` };
  }
}
