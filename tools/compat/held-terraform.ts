// Applies tools/compat/held-terraform/main.tf to a doze-cloud of its own and checks that held resources (operations doze-cloud
// accepts and stores, not active) see no drift: `terraform apply`, then `terraform plan -detailed-exitcode` (a refresh and a plan,
// which must find nothing to change), then `terraform destroy`. Run by hand; it needs terraform and network access to fetch the
// AWS provider the first time.
//
//   bun tools/compat/held-terraform.ts [--bin target/debug/doze-cloud] [--terraform terraform] [--work DIR] [--keep]
//
// The server listens on a free port of 127.0.0.1 with its own data directory under --work (a fresh temporary one by default),
// and is stopped by its own pid when the script ends, whatever happens. Exit 0 only when every step passed.

import { $ } from "bun";
import { cpSync, mkdirSync, mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

const root = join(import.meta.dir, "..", "..");
const args = process.argv.slice(2);
const flag = (name: string) => {
  const i = args.indexOf(name);
  return i >= 0 ? args[i + 1] : undefined;
};
const bin = flag("--bin") ?? join(root, "target/debug/doze-cloud");
const terraform = flag("--terraform") ?? "terraform";
const work = flag("--work") ?? mkdtempSync(join(tmpdir(), "doze-held-terraform-"));
const keep = args.includes("--keep");
mkdirSync(work, { recursive: true });

// A free port: bind to 0, read it, let it go.
const probe = Bun.listen({ hostname: "127.0.0.1", port: 0, socket: { data() {} } });
const port = probe.port;
probe.stop(true);
// By the name: the provider puts the account in front of the host for S3 Control, which an address has no place for.
const endpoint = `http://localhost:${port}`;

const server = Bun.spawn([bin, "aws", "--listen", `127.0.0.1:${port}`, "--data-dir", join(work, "data"), "--no-console"], {
  stdout: Bun.file(join(work, "doze-cloud.log")),
  stderr: Bun.file(join(work, "doze-cloud.err")),
});
const stop = () => {
  if (server.exitCode === null) server.kill();
};
process.on("exit", stop);
process.on("SIGINT", () => process.exit(130));

let failed = false;
try {
  for (let i = 0; ; i++) {
    const up = await fetch(`${endpoint}/_doze/health`).then((r) => r.ok).catch(() => false);
    if (up) break;
    if (i > 100 || server.exitCode !== null) throw new Error(`doze-cloud did not start (log in ${work})`);
    await Bun.sleep(100);
  }
  const tf = join(work, "tf");
  cpSync(join(import.meta.dir, "held-terraform"), tf, { recursive: true });
  const env = { ...process.env, TF_VAR_endpoint: endpoint, TF_IN_AUTOMATION: "1", CHECKPOINT_DISABLE: "1" };
  const step = async (name: string, cmd: string[], ok: number[] = [0]) => {
    const r = await $`${terraform} ${cmd}`.cwd(tf).env(env).nothrow().quiet();
    const out = r.stdout.toString() + r.stderr.toString();
    await Bun.write(join(work, `${name}.log`), out);
    const passed = ok.includes(r.exitCode);
    console.log(`${passed ? "ok  " : "FAIL"} ${name} (exit ${r.exitCode})`);
    if (!passed) {
      console.log(out.split("\n").filter((l) => /Error|error|~|\+|-/.test(l)).slice(0, 60).join("\n"));
      failed = true;
    }
    return r.exitCode;
  };
  await step("init", ["init", "-no-color", "-input=false"]);
  if (!failed) await step("apply", ["apply", "-no-color", "-input=false", "-auto-approve"]);
  // 0: no change after a refresh. 2 would be drift.
  if (!failed) await step("refresh-plan", ["plan", "-no-color", "-input=false", "-detailed-exitcode"]);
  if (!failed) await step("destroy", ["destroy", "-no-color", "-input=false", "-auto-approve"]);
  const logs = await Promise.all(["doze-cloud.log", "doze-cloud.err"].map((f) => Bun.file(join(work, f)).text().catch(() => "")));
  const held = logs.join("\n");
  console.log(`warnings for held operations: ${held.split("\n").filter((l) => l.includes("accepted and stored, not active")).length}`);
} catch (e) {
  console.error(String(e));
  failed = true;
} finally {
  stop();
  await server.exited;
  if (!keep && !failed && !flag("--work")) rmSync(work, { recursive: true, force: true });
  else console.log(`kept: ${work}`);
}
process.exit(failed ? 1 : 0);
