// Writes docs/aws/COMPATIBILITY.md: what doze-cloud does of each AWS API, from three sources that cannot drift apart:
//   - the binary itself (`doze-cloud aws compat`): every operation in AWS's model, and whether this build serves it, holds it
//     (accepted and stored, not active) or refuses it by name;
//   - the last conformance scores (`conformance/results.tsv`): how many recorded checks match real AWS exactly;
//   - docs/aws/compatibility-notes.toml: deliberate differences, and why an operation is not planned.
//
//   bun tools/compat/generate.ts [--bin target/release-aws/doze-cloud] [--check]
//
// --check exits 1 when the page on disk differs from what would be written.

import { $ } from "bun";
import { readFileSync, writeFileSync, existsSync } from "node:fs";
import { join } from "node:path";

const root = join(import.meta.dir, "..", "..");
const args = process.argv.slice(2);
const flag = (name: string) => {
  const i = args.indexOf(name);
  return i >= 0 ? args[i + 1] : undefined;
};
const bin = flag("--bin") ?? join(root, "target/debug/doze-cloud");
const check = args.includes("--check");

type Op = { name: string; built: boolean; held: boolean };
type Api = { sdk_id: string; signing_name: string; ops: Op[] };
type NotPlanned = { why: string; ops?: string[]; families?: string[] };
type Notes = {
  global: { differences: string[] };
  api: Record<string, { differences?: string[]; not_planned?: NotPlanned[]; refuse?: string[]; held_as?: Record<string, string>; held_key?: Record<string, string>; held_missing?: Record<string, string> }>;
};

if (!existsSync(bin)) {
  console.error(`no binary at ${bin}: build it (cargo build -p doze-cloud) or pass --bin`);
  process.exit(2);
}
const compat = JSON.parse(await $`${bin} aws compat`.quiet().text()) as { version: string; apis: Api[] };
const notes = Bun.TOML.parse(readFileSync(join(root, "docs/aws/compatibility-notes.toml"), "utf8")) as Notes;

// Conformance modules by the API they score (an API's checks can span several modules; their scores are added).
const MODULE: Record<string, string[]> = {
  IAM: ["iam", "iam_credentials"], STS: ["sts"], SQS: ["sqs"], SSM: ["ssm"], "Secrets Manager": ["secretsmanager"], KMS: ["kms"],
  SNS: ["sns"], DynamoDB: ["dynamodb"], S3: ["s3"], Kinesis: ["kinesis"], "CloudWatch Logs": ["logs", "logs_insights"],
  CloudWatch: ["cloudwatch"], EventBridge: ["eventbridge"], Scheduler: ["scheduler"], Lambda: ["lambda", "lambda_durable"],
  SFN: ["stepfunctions"], CloudFormation: ["cloudformation"], "API Gateway": ["apigateway"],
  ECR: ["ecr"], ECS: ["ecs"], SES: ["ses"], SESv2: ["sesv2"],
};
// Names a person knows the APIs by.
const TITLE: Record<string, string> = {
  SFN: "Step Functions", SSM: "SSM (Parameter Store and Documents)", Scheduler: "EventBridge Scheduler",
  ApiGatewayV2: "API Gateway v2 (HTTP and WebSocket APIs)", "API Gateway": "API Gateway (REST APIs)",
  ApiGatewayManagementApi: "API Gateway Management API (@connections)",
  SES: "SES (v1, the email API)", SESv2: "SES v2",
};

type Score = { labels: number; exact: number; wording: number; behaviour: number; unverified: number; scored: string };
const scores = new Map<string, Score>();
const tsv = join(root, "conformance/results.tsv");
if (existsSync(tsv)) {
  for (const line of readFileSync(tsv, "utf8").split("\n")) {
    if (!line || line.startsWith("#")) continue;
    const [m, labels, exact, wording, behaviour, unverified, scored] = line.split("\t");
    scores.set(m, { labels: +labels, exact: +exact, wording: +wording, behaviour: +behaviour, unverified: +unverified, scored });
  }
}

// The summed score of an API's modules, or undefined when none is scored.
function scoreOf(sdk: string): Score | undefined {
  const found = (MODULE[sdk] ?? []).map((m) => scores.get(m)).filter((s): s is Score => !!s);
  if (!found.length) return undefined;
  const add = (k: "labels" | "exact" | "wording" | "behaviour" | "unverified") => found.reduce((n, s) => n + s[k], 0);
  return { labels: add("labels"), exact: add("exact"), wording: add("wording"), behaviour: add("behaviour"),
           unverified: add("unverified"), scored: found.map((s) => s.scored).sort().pop() ?? "" };
}

const problems: string[] = [];

function notPlanned(api: Api): Map<string, string> {
  const out = new Map<string, string>();
  const names = new Set(api.ops.map((o) => o.name));
  for (const group of notes.api[api.sdk_id]?.not_planned ?? []) {
    for (const op of group.ops ?? []) {
      if (!names.has(op)) problems.push(`${api.sdk_id}: ${op} is not an operation of this API`);
      out.set(op, group.why);
    }
    for (const fam of group.families ?? []) {
      const hits = api.ops.filter((o) => o.name.includes(fam));
      if (hits.length === 0) problems.push(`${api.sdk_id}: no operation name contains "${fam}"`);
      for (const o of hits) out.set(o.name, group.why);
    }
  }
  for (const [op] of out) {
    if (api.ops.find((o) => o.name === op)?.built) out.delete(op);
  }
  return out;
}

const title = (id: string) => TITLE[id] ?? id;
const pct = (n: number, d: number) => (d === 0 ? "—" : `${Math.floor((n * 100) / d)}%`);
for (const id of Object.keys(notes.api)) {
  if (!compat.apis.some((a) => a.sdk_id === id)) problems.push(`notes name an API this build does not have: ${id}`);
}

let md = `# doze-cloud compatibility

What doze-cloud does of each AWS API it answers, measured, not claimed:

- **Built** counts the operations in AWS's own model of the API that this build serves.
- **Accepted, not active** counts the operations it does not build but accepts: the request is checked against AWS's model, answered 200 with an answer the model allows, and what it was given is kept under \`--data-dir\`, so a later Get, Describe or List finds it and a Delete removes it (a Terraform apply and refresh see no drift). The service's own tag operations keep the tags of a held resource, named by its ARN or id. Nothing acts on it: a held maintenance window never runs. The answer carries the header \`X-Doze-Held: stored, not active\`, and doze-cloud logs a warning once per operation. IAM does not judge a held call (under \`--iam enforce\` too), and \`doze-cloud aws data\` does not list what is held.
- **Refused** counts the operations refused by name (HTTP 501, header \`X-Doze-Not-Built\`): those whose answer is data an app acts on, where an empty answer would mislead (\`refuse\` in \`docs/aws/compatibility-notes.toml\`), and those whose input or output is a stream.
- **Matches AWS** is how many recorded checks give exactly the answer real AWS gave when the same calls were made against an AWS account (status, error code, message and response shape, after removing ids and times). *Not yet recorded* checks exist in the test suite but have not been run against AWS yet.
- Every operation not built is listed below as accepted or refused, and as *planned* or *not planned*, with the reason.
- A service AWS has and doze-cloud does not run (Cognito, EC2, RDS...) is answered HTTP 501 \`NotImplemented\` in that service's own protocol, with the header \`X-Doze-Not-Built: service\`, naming the service and, where the request says it, the operation; an SDK then reports a missing service, not bad credentials. A signing name no AWS service has is refused 400.

This page is generated by \`bun tools/compat/generate.ts\` from doze-cloud ${compat.version}. Do not edit it by hand: change \`docs/aws/compatibility-notes.toml\` or the code.

## Summary

| API | Built | Accepted, not active | Refused | Recorded checks | Matches AWS | Not yet recorded |
|---|---|---|---|---|---|---|
`;

const apis = [...compat.apis].sort((a, b) => title(a.sdk_id).localeCompare(title(b.sdk_id)));
for (const api of apis) {
  const built = api.ops.filter((o) => o.built).length;
  const s = scoreOf(api.sdk_id);
  const recorded = s ? s.labels - s.unverified : 0;
  const held = api.ops.filter((o) => o.held).length;
  const refused = api.ops.length - built - held;
  md += `| ${title(api.sdk_id)} | ${built} of ${api.ops.length} | ${held} | ${refused} | ${s ? recorded : "—"} | ${s ? `${s.exact} (${pct(s.exact, recorded)})` : "—"} | ${s ? s.unverified : "—"} |\n`;
}

md += `\n## Everywhere\n\n${notes.global.differences.map((d) => `- ${d}`).join("\n")}\n`;

for (const api of apis) {
  const built = api.ops.filter((o) => o.built);
  const skip = notPlanned(api);
  const planned = api.ops.filter((o) => o.held && !skip.has(o.name)).map((o) => o.name);
  const s = scoreOf(api.sdk_id);
  md += `\n## ${title(api.sdk_id)}\n\n`;
  const held = api.ops.filter((o) => o.held).length;
  const refused = api.ops.filter((o) => !o.built && !o.held);
  md += `**${built.length} of ${api.ops.length} operations built**; ${held} accepted, not active; ${refused.length} refused.`;
  if (s) {
    const recorded = s.labels - s.unverified;
    md += ` ${s.exact} of ${recorded} recorded checks match AWS exactly`;
    const off = [s.wording ? `${s.wording} differ in message wording only` : "", s.behaviour ? `${s.behaviour} differ in behaviour` : ""].filter(Boolean);
    md += off.length ? ` (${off.join(", ")})` : "";
    md += `; ${s.unverified} not yet recorded. Scored ${s.scored}.`;
  } else {
    md += " No recorded checks yet.";
  }
  md += "\n";
  const diffs = notes.api[api.sdk_id]?.differences ?? [];
  if (diffs.length) md += `\nDifferences from AWS, on purpose:\n\n${diffs.map((d) => `- ${d}`).join("\n")}\n`;
  if (planned.length) md += `\nAccepted, not active; planned: ${planned.map((n) => `\`${n}\``).join(", ")}.\n`;
  if (refused.length) md += `\nRefused by name (501): ${refused.map((o) => `\`${o.name}\``).join(", ")}.\n`;
  const byWhy = new Map<string, string[]>();
  for (const [op, why] of skip) byWhy.set(why, [...(byWhy.get(why) ?? []), op]);
  for (const [why, ops] of byWhy) md += `\nNot planned: ${why} (${ops.sort().map((n) => `\`${n}\``).join(", ")})\n`;
  for (const op of [...(notes.api[api.sdk_id]?.refuse ?? []), ...Object.keys(notes.api[api.sdk_id]?.held_as ?? {}), ...Object.keys(notes.api[api.sdk_id]?.held_key ?? {}), ...Object.keys(notes.api[api.sdk_id]?.held_missing ?? {})]) {
    if (!api.ops.some((o) => o.name === op)) problems.push(`${api.sdk_id}: ${op} (refuse, held_as, held_key or held_missing) is not an operation of this API`);
  }
}

// `--wanted FILE`: every operation built or planned, by API, for the recorder's permission audit (`tools/aws-rec/permission-audit.ts
// --wanted FILE`), so the recording policy covers the roadmap and not only today's scenarios.
const wantedFile = flag("--wanted");
if (wantedFile) {
  const wanted: Record<string, string[]> = {};
  for (const api of apis) {
    const skip = notPlanned(api);
    wanted[api.sdk_id] = api.ops.filter((o) => o.built || !skip.has(o.name)).map((o) => o.name);
  }
  writeFileSync(wantedFile, JSON.stringify(wanted, null, 1));
}

if (problems.length) {
  console.error(problems.join("\n"));
  process.exit(1);
}
const out = join(root, "docs/aws/COMPATIBILITY.md");
if (check) {
  const now = existsSync(out) ? readFileSync(out, "utf8") : "";
  if (now !== md) {
    console.error("docs/aws/COMPATIBILITY.md is out of date: run bun tools/compat/generate.ts");
    process.exit(1);
  }
} else {
  writeFileSync(out, md);
  console.log(`wrote ${out}`);
}
