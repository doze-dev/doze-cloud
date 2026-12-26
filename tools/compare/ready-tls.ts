// The same wait for a tool that makes its keys and certificate at its start: its health check's first "ok".
console.log("waiting"); const end = Date.now() + 60_000;
while (Date.now() < end) { try { const r = await fetch("https://127.0.0.1:9297/__admin/health", { tls: { rejectUnauthorized: false } }); if (r.status === 200) { console.log("ready " + (performance.timeOrigin + performance.now()).toFixed(2)); process.exit(0); } } catch {} await Bun.sleep(1); }
process.exit(1);
