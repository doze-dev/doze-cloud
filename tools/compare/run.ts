// run.ts OUT ROUNDS N: each tool in turn, alone, in a container of its own; the client shares its network, so every call is loopback.
const [out, rounds, N] = [process.argv[2], +process.argv[3], process.argv[4]];
const sh = async (a: string[], ok = true) => { const p = Bun.spawn(a, { stdout: "pipe", stderr: "pipe", env: process.env }); const [o, e] = await Promise.all([new Response(p.stdout).text(), new Response(p.stderr).text()]); if (await p.exited && ok) throw new Error(`${a.join(" ")}\n${o}${e}`); return (o + (ok ? "" : e)).trim(); };
const d = (...a: string[]) => sh(["docker", ...a]);
const SOCK = ["-v", "/var/run/docker.sock:/var/run/docker.sock"];
const plain = ["-e", "AWS_ENDPOINT_URL=http://127.0.0.1:4566", "-e", "AWS_ACCESS_KEY_ID=test", "-e", "AWS_SECRET_ACCESS_KEY=test"];
const KEYS = "/k/.aws/emulator/9297";
const tools: Record<string, { run: string[]; client: string[] }> = {
  "doze-cloud": { run: ["doze-cloud-beside"], client: plain },
  "floci": { run: [...SOCK, "-u", "root", "floci/floci:2.7.0"], client: plain },
  "floci, keeping data": { run: [...SOCK, "-u", "root", "-e", "FLOCI_STORAGE_MODE=persistent", "floci/floci:2.7.0"], client: plain },
  "aws-emulator": { run: ["-e", "HOME=/k", "-v", "beside-keys:/k", "-u", "root", "aws-emulator", "-p", "9297", "--telemetry", "off"], client: ["-v", "beside-keys:/k", "-e", "AWS_ENDPOINT_URL=https://127.0.0.1:9297", "-e", `AWS_SHARED_CREDENTIALS_FILE=${KEYS}/emulator_credentials`, "-e", `AWS_CONFIG_FILE=${KEYS}/config`, "-e", `NODE_EXTRA_CA_CERTS=${KEYS}/ca.pem`, "-e", `AWS_CA_BUNDLE=${KEYS}/ca.pem`] },
};
const only = process.env.ONLY?.split(";"), order = Object.keys(tools).filter((k) => !only || only.includes(k));
const cg = async () => { // the tool is process 1 of its container; its own figures, from its own Linux
  const s = await d("exec", "tool", "sh", "-c", "cat /proc/1/status /proc/1/stat /sys/fs/cgroup/memory.stat; echo current $(cat /sys/fs/cgroup/memory.current)");
  const g = (k: string) => { const m = s.match(new RegExp("^" + k + ":?\\s+(\\d+)", "m")); if (!m) throw new Error("no " + k); return +m[1]; };
  const st = s.match(/^1 \(.*\) (.*)$/m)![1].split(" ");
  return { rss: g("VmRSS") * 1024, rss_anon: g("RssAnon") * 1024, peak: g("VmHWM") * 1024, cgroup_anon: g("anon"), cgroup: g("current"), threads: g("Threads"), cpu_ms: (+st[11] + +st[12]) * 10 };
};
await sh(["docker", "rm", "-f", "peek", "tool", "net"], false);
const bun = (extra: string[], file: string, name?: string) => ["run", ...(name ? ["-d", "--name", name] : ["--rm"]), "--network", "container:net", "-v", `${import.meta.dir}:/c:ro`, "-w", "/c", ...extra, "-e", `N=${N}`, "oven/bun:1-slim", "bun", file];
for (let r = 1; r <= rounds; r++) for (let j = 0; j < order.length; j++) {
  const t = order[(j + r - 1) % order.length], { run, client } = tools[t];
  try {
    await sh(["docker", "volume", "rm", "-f", "beside-keys"], false);
    await d("run", "-d", "--name", "net", "debian:13-slim", "sleep", "infinity");
    const tls = t === "aws-emulator"; { await d(...bun(tls ? [] : client, tls ? "ready-tls.ts" : "ready.ts", "ready")); while (!(await d("logs", "ready")).includes("waiting")) await Bun.sleep(50); await Bun.sleep(300); }
    await d("create", "--name", "tool", "--network", "container:net", ...run); await d("start", "tool");
    // The process's start by the kernel's clock, against the first right answer by the same kernel's clock.
    let ready: number | null = null;
    { await d("wait", "ready"); ready = +(await d("logs", "ready")).match(/ready ([\d.]+)/)![1]; await d("rm", "-f", "ready"); }
    const at = await d("exec", "tool", "sh", "-c", "s=$(cat /proc/1/stat); s=${s##*) }; set -- $s; read u x < /proc/uptime; echo ${20} $u $(date +%s.%N)");
    const [ticks, up, now] = at.split(" ").map(Number), started = (now - up + ticks / 100) * 1000;
    await Bun.sleep(8000); const a = await cg(); await Bun.sleep(20000); const b = await cg();
    const load = +(await sh(["sysctl", "-n", "vm.loadavg"])).split(" ")[1];
    const work = JSON.parse((await d(...bun(client, "client.ts"))).split("\n").pop()!); await Bun.sleep(5000); const c = await cg();
    const row = { round: r, tool: t, load, ready_ms: ready && +(ready - started).toFixed(0), idle: a, idle_cpu_ms_per_min: +((b.cpu_ms - a.cpu_ms) * 3).toFixed(0), after: c, work_cpu_s: +((c.cpu_ms - b.cpu_ms) / 1000).toFixed(2), work };
    console.log(JSON.stringify(row)); await sh(["bash", "-c", 'printf "%s\\n" "$1" >> "$2"', "_", JSON.stringify(row), out]);
  } catch (e) { console.log(t, "FAILED", String(e).slice(0, 900), (await sh(["docker", "logs", "--tail", "8", "tool"], false)).slice(-900)); }
  await sh(["docker", "rm", "-f", "-v", "tool", "ready", "net"], false);
}
