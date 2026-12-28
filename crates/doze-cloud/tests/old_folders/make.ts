#!/usr/bin/env bun
// Makes a data folder as a released version leaves it, for tests/old_folders.rs: one thing named `kept` in every service that version
// has. Each file is gzipped into <version>/ here.
//
//   bun crates/doze-cloud/tests/old_folders/make.ts <version> <the program of that version>
//
// Run it once for a version whose files hold something no folder here has: a service that is new, or a record that changed shape.
// It starts the program on a folder of its own and a free port, and talks to nothing else. Needs the `aws` CLI.

import { mkdtempSync, mkdirSync, readdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { gzipSync } from "node:zlib";

const [version, program] = process.argv.slice(2);
if (!version || !program) throw new Error("make.ts <version> <program>");
const into = join(import.meta.dir, version);
const work = mkdtempSync(join(tmpdir(), "old-folder-"));
const data = join(work, "data");
const port = 20_000 + Math.floor(Math.random() * 20_000);
const at = `http://127.0.0.1:${port}`;

// Before 0.3.16 the program was `doze-aws` and took its flags without the word `aws`.
const flags = ["--listen", `127.0.0.1:${port}`, "--console", "off", "--data-dir", data];
const words = program.endsWith("doze-cloud") ? ["aws"] : [];
const server = Bun.spawn([program, ...words, ...flags], { cwd: work, env: { PATH: process.env.PATH ?? "", HOME: work, DOCKER_HOST: "unix:///nowhere" }, stdout: "ignore", stderr: Bun.file(join(work, "stderr")) });
for (let i = 0; ; i++) {
  if (await fetch(`${at}/_doze/health`).then((r) => r.ok, () => false)) break;
  if (i > 100) throw new Error(`the program does not answer: ${readFileSync(join(work, "stderr"), "utf8")}`);
  await Bun.sleep(100);
}

const env = { PATH: process.env.PATH ?? "", HOME: work, AWS_ACCESS_KEY_ID: "test", AWS_SECRET_ACCESS_KEY: "test", AWS_REGION: "us-east-1", AWS_ENDPOINT_URL: at, AWS_PAGER: "" };
let refused = 0;
/** One call; what it printed. A service the version does not have yet is said and passed over. */
function aws(...args: string[]): string {
  const r = Bun.spawnSync(["aws", ...args, "--output", "text"], { cwd: work, env });
  if (r.exitCode !== 0) {
    refused++;
    console.log(`not made: aws ${args.slice(0, 2).join(" ")}: ${r.stderr.toString().trim().slice(0, 200)}`);
  }
  return r.stdout.toString().trim();
}

const trust = JSON.stringify({ Version: "2012-10-17", Statement: [{ Effect: "Allow", Principal: { Service: "lambda.amazonaws.com" }, Action: "sts:AssumeRole" }] });
const role = aws("iam", "create-role", "--role-name", "kept", "--assume-role-policy-document", trust, "--query", "Role.Arn");
const topic = aws("sns", "create-topic", "--name", "kept", "--query", "TopicArn");
const queue = aws("sqs", "create-queue", "--queue-name", "kept", "--query", "QueueUrl");
aws("sqs", "set-queue-attributes", "--queue-url", queue, "--attributes", "MessageRetentionPeriod=1209600");
const queueArn = "arn:aws:sqs:us-east-1:000000000000:kept";
aws("sns", "subscribe", "--topic-arn", topic, "--protocol", "sqs", "--notification-endpoint", queueArn);
aws("dynamodb", "create-table", "--table-name", "kept", "--billing-mode", "PAY_PER_REQUEST", "--attribute-definitions", "AttributeName=id,AttributeType=S", "--key-schema", "AttributeName=id,KeyType=HASH");
aws("dynamodb", "put-item", "--table-name", "kept", "--item", '{"id":{"S":"kept"}}');
writeFileSync(join(work, "note"), "kept");
aws("s3api", "create-bucket", "--bucket", "kept");
aws("s3api", "put-object", "--bucket", "kept", "--key", "note", "--body", "note");
aws("kinesis", "create-stream", "--stream-name", "kept", "--shard-count", "1");
aws("logs", "create-log-group", "--log-group-name", "kept");
aws("logs", "put-retention-policy", "--log-group-name", "kept", "--retention-in-days", "3653");
aws("logs", "create-log-stream", "--log-group-name", "kept", "--log-stream-name", "kept");
aws("logs", "put-log-events", "--log-group-name", "kept", "--log-stream-name", "kept", "--log-events", `timestamp=${Date.now()},message=kept`);
aws("cloudwatch", "put-metric-alarm", "--alarm-name", "kept", "--namespace", "kept", "--metric-name", "kept", "--period", "60", "--evaluation-periods", "1", "--threshold", "1", "--comparison-operator", "GreaterThanThreshold", "--statistic", "Sum");
aws("secretsmanager", "create-secret", "--name", "kept", "--secret-string", "kept");
aws("ssm", "put-parameter", "--name", "kept", "--type", "SecureString", "--value", "kept");
const key = aws("kms", "create-key", "--description", "kept", "--query", "KeyMetadata.KeyId");
aws("kms", "create-alias", "--alias-name", "alias/kept", "--target-key-id", key);
aws("events", "put-rule", "--name", "kept", "--event-pattern", '{"source":["kept"]}');
aws("events", "put-targets", "--rule", "kept", "--targets", `Id=kept,Arn=${queueArn}`);
aws("scheduler", "create-schedule", "--name", "kept", "--schedule-expression", "at(2099-01-01T00:00:00)", "--flexible-time-window", "Mode=OFF", "--target", `Arn=${queueArn},RoleArn=${role}`);
aws("stepfunctions", "create-state-machine", "--name", "kept", "--role-arn", role, "--definition", '{"StartAt":"a","States":{"a":{"Type":"Pass","End":true}}}');
aws("sesv2", "create-email-identity", "--email-identity", "kept.example");
aws("apigateway", "create-rest-api", "--name", "kept");
aws("cloudformation", "create-stack", "--stack-name", "kept", "--template-body", '{"Resources":{"P":{"Type":"AWS::SSM::Parameter","Properties":{"Name":"from-stack","Type":"String","Value":"kept"}}}}');
aws("ecr", "create-repository", "--repository-name", "kept");
aws("ecs", "create-cluster", "--cluster-name", "kept");
aws("ecs", "register-task-definition", "--family", "kept", "--container-definitions", '[{"name":"kept","image":"kept","memory":64}]');
// The smallest package Lambda takes: one stored file, as `zip -0` writes it.
writeFileSync(join(work, "index.js"), "exports.handler = async () => 'kept';\n");
if (Bun.spawnSync(["zip", "-q", "-X", "-0", "code.zip", "index.js"], { cwd: work }).exitCode !== 0) throw new Error("zip");
aws("lambda", "create-function", "--function-name", "kept", "--runtime", "nodejs22.x", "--role", role, "--handler", "index.handler", "--zip-file", "fileb://code.zip");
aws("cloudformation", "wait", "stack-create-complete", "--stack-name", "kept");

// A stop closes the files, which leaves them compacted.
server.kill("SIGTERM");
await server.exited;

rmSync(into, { recursive: true, force: true });
let bytes = 0;
function pack(from: string, to: string) {
  for (const e of readdirSync(from, { withFileTypes: true })) {
    const [a, b] = [join(from, e.name), join(to, e.name)];
    if (e.isDirectory()) pack(a, b);
    else if (e.isFile() && e.name !== "lock") {
      mkdirSync(dirname(b), { recursive: true });
      const z = gzipSync(readFileSync(a), { level: 9 });
      bytes += z.length;
      writeFileSync(`${b}.gz`, z);
    }
  }
}
pack(data, into);
rmSync(work, { recursive: true, force: true });
console.log(`${into}: ${(bytes / 1024).toFixed(0)} KB, ${refused} calls refused`);
