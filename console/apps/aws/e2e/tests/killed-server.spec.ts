// The tests' own servers leave nothing on a container engine, one that was killed included: `stop` (e2e/server.ts) starts it once
// more over its data directory, and what it left goes before the directory does. The engine here is a stand-in on a socket of the
// test's own, holding one network the server made and one a person made.
import { existsSync, mkdtempSync, realpathSync, rmSync, writeFileSync } from "node:fs";
import { createServer } from "node:http";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { expect, test } from "./fixtures";
import { LISTEN_PORT } from "../global-setup";
import { start } from "../server";

/** The scope label of a server on `dataDir` (crates/doze-cloud/src/wire/engine.rs: FNV-1a of its real path). */
function scopeOf(dataDir: string): string {
  let h = 0xcbf29ce484222325n;
  for (const b of Buffer.from(realpathSync(dataDir))) h = ((h ^ BigInt(b)) * 0x100000001b3n) & 0xffffffffffffffffn;
  return h.toString(16).padStart(16, "0");
}

test("a server that was killed is cleared from its engine when the test stops it", async () => {
  test.skip(process.platform === "win32", "an engine is a Unix socket");
  const dir = mkdtempSync(join(tmpdir(), "doze-e2e-engine-"));
  const socket = join(dir, "docker.sock");
  let networks: { Id: string; Name: string; Labels: Record<string, string> }[] = [{ Id: "theirs", Name: "theirs", Labels: {} }];
  const answers: Record<string, (() => unknown) | undefined> = {
    "/version": () => ({ Version: "stand-in", ApiVersion: "1.54", Os: "linux", Arch: "arm64" }),
    "/info": () => ({ OperatingSystem: "stand-in", SecurityOptions: [] }),
    "/containers/json": () => [],
    "/networks": () => networks,
    "/volumes": () => ({ Volumes: [] }),
  };
  const engine = createServer((req, res) => {
    const path = (req.url ?? "").split("?")[0] ?? "";
    if (req.method === "DELETE") {
      networks = networks.filter((n) => `/networks/${n.Id}` !== path);
      res.writeHead(204).end();
      return;
    }
    if (path === "/_ping") {
      res.writeHead(200).end("OK");
      return;
    }
    const answer = answers[path];
    res.writeHead(answer ? 200 : 404, { "content-type": "application/json" }).end(JSON.stringify(answer?.() ?? { message: "not here" }));
  });
  await new Promise<void>((resolve) => engine.listen(socket, resolve));
  try {
    const server = await start(LISTEN_PORT + 6, LISTEN_PORT + 7, { args: ["--containers-socket", socket] });
    // As its first task would have left it: the engine noted, the cluster's network made.
    writeFileSync(join(server.dataDir, "containers-used"), `${socket}\n`);
    networks.push({ Id: "ours", Name: "doze-ecs-shop", Labels: { "dev.doze.owner": "aws/standalone", "dev.doze.aws.scope": scopeOf(server.dataDir) } });
    process.kill(server.pid, "SIGKILL");
    await server.stop();
    expect(networks.map((n) => n.Id)).toEqual(["theirs"]);
    expect(existsSync(server.dataDir)).toBe(false);
  } finally {
    engine.close();
    rmSync(dir, { recursive: true, force: true });
  }
});
