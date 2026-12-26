// Waits for the first right answer to a real call, and prints the clock then, in ns.
import { S3Client, ListBucketsCommand } from "@aws-sdk/client-s3";
const s3 = new S3Client({ region: "us-east-1", maxAttempts: 1, forcePathStyle: true });
console.log("waiting"); const end = Date.now() + 60_000;
while (Date.now() < end) { try { await s3.send(new ListBucketsCommand({})); console.log("ready " + (performance.timeOrigin + performance.now()).toFixed(2)); process.exit(0); } catch { await Bun.sleep(1); } }
process.exit(1);
