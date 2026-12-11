// A WebSocket API's integrations, as forms and the calls they make (CreateIntegration, UpdateIntegration, CreateIntegrationResponse).
// A message reaches a Lambda function (`AWS_PROXY`), an HTTP endpoint as it is (`HTTP_PROXY`) or mapped first (`HTTP`), or a service doze-cloud
// runs (`AWS`: an action, or a path such as S3's). A mapped integration picks its request template by `templateSelectionExpression`
// (`$default` when nothing else fits), maps headers and querystrings from the route request (`requestParameters`), and maps the answer
// through the integration response whose `integrationResponseKey` fits the status (`/2\d\d/`, `404`, `$default`).
import type { AwsTargetValue } from "./aws-target-fields";
import { cleanPath } from "./method-model";
import type { HttpIntegration, WsIntegrationResponse } from "./types";
import { awsTarget, lambdaArnOf } from "./words";

export type WsKind = "lambda" | "http" | "aws";
export type KeyText = { id: number; key: string; text: string };
export type WsParam = { id: number; where: "header" | "querystring"; name: string; from: string };
export const WS_PASSTHROUGH = ["WHEN_NO_MATCH", "WHEN_NO_TEMPLATES", "NEVER"] as const;
export type WsPassthrough = (typeof WS_PASSTHROUGH)[number];
export const WS_METHODS = ["POST", "GET", "PUT", "PATCH", "DELETE", "HEAD", "OPTIONS"] as const;
export const DEFAULT_TIMEOUT = 29_000;

export type WsForm = {
  kind: WsKind;
  /** `HTTP_PROXY` over `HTTP`. */
  proxy: boolean;
  fn: string | null;
  url: string;
  method: string;
  aws: AwsTargetValue;
  role: string | null;
  selection: string;
  templates: KeyText[];
  passthrough: WsPassthrough;
  params: WsParam[];
  timeout: string;
};

let next = 0;
export const rowId = (): number => ++next;

export const emptyWs: WsForm = {
  kind: "http",
  proxy: false,
  fn: null,
  url: "",
  method: "POST",
  aws: { service: "sqs", awsBy: "action", action: "SendMessage", path: "", awsMethod: "", pathMaps: {} },
  role: null,
  selection: "\\$default",
  templates: [],
  passthrough: "WHEN_NO_MATCH",
  params: [],
  timeout: "",
};

/** Whether the form maps the message (templates, passthrough): `HTTP` and `AWS`; a proxy and a function take it as it is. */
export const mapsMessage = (f: Pick<WsForm, "kind" | "proxy">): boolean => f.kind === "aws" || (f.kind === "http" && !f.proxy);
/** The integration type the form makes. */
export const wsType = (f: Pick<WsForm, "kind" | "proxy">): string => (f.kind === "lambda" ? "AWS_PROXY" : f.kind === "aws" ? "AWS" : f.proxy ? "HTTP_PROXY" : "HTTP");

const PARAM = /^integration\.request\.(header|querystring)\.(.+)$/;
const timeoutProblem = (t: string): string | null => (t.trim() === "" ? null : /^\d+$/.test(t.trim()) && Number(t) >= 50 && Number(t) <= DEFAULT_TIMEOUT ? null : "A timeout is 50 to 29,000 milliseconds, or empty for the default.");

export function wsProblem(f: WsForm): string | null {
  if (f.kind === "lambda" && !f.fn) return "Choose the Lambda function.";
  if (f.kind === "http" && !/^https?:\/\/\S+$/.test(f.url.trim())) return "Enter the endpoint URL, starting with https:// or http://.";
  if (f.kind === "aws" && f.aws.awsBy === "action" && f.aws.action.trim() === "") return "Enter the action to call.";
  if (f.kind === "aws" && f.aws.awsBy === "path" && cleanPath(f.aws.path) === "") return "Enter the path override, such as market-uploads/{key}.";
  const t = timeoutProblem(f.timeout);
  if (t) return t;
  if (mapsMessage(f)) {
    const keys = f.templates.map((x) => x.key.trim());
    if (keys.some((k) => k === "")) return "Give each request template its key, such as $default.";
    if (new Set(keys).size !== keys.length) return "Each key has one request template.";
  }
  if (f.params.some((p) => p.name.trim() === "" || p.from.trim() === "")) return "Give each parameter its name and where it is mapped from, such as route.request.body.id.";
  const names = f.params.map((p) => `${p.where}.${p.name.trim().toLowerCase()}`);
  return new Set(names).size === names.length ? null : "A parameter is mapped once.";
}

/** The members the integration has, as CreateIntegration and UpdateIntegration take them. `region` names the service of an AWS one. */
function members(f: WsForm, c: { region: string; account: string }): Record<string, unknown> {
  const out: Record<string, unknown> = { integrationType: wsType(f) };
  if (f.kind === "lambda") out.integrationUri = f.fn ? `arn:aws:lambda:${c.region}:${c.account}:function:${f.fn}` : "<function>";
  if (f.kind === "http") Object.assign(out, { integrationMethod: f.method, integrationUri: f.url.trim() || "<endpoint URL>" });
  if (f.kind === "aws") {
    const a = f.aws;
    const path = a.awsBy === "path";
    Object.assign(out, { integrationMethod: path ? a.awsMethod || "GET" : "POST", integrationUri: `arn:aws:apigateway:${c.region}:${a.service}:${path ? `path/${cleanPath(a.path) || "<path>"}` : `action/${a.action.trim() || "<action>"}`}` });
    if (f.role) out.credentialsArn = `arn:aws:iam::${c.account}:role/${f.role}`;
  }
  if (f.timeout.trim()) out.timeoutInMillis = Number(f.timeout);
  if (mapsMessage(f)) {
    if (f.selection.trim()) out.templateSelectionExpression = f.selection.trim();
    out.requestTemplates = Object.fromEntries(f.templates.map((t) => [t.key.trim(), t.text]));
    out.passthroughBehavior = f.passthrough;
  }
  if (f.kind !== "lambda") out.requestParameters = Object.fromEntries(f.params.map((p) => [`integration.request.${p.where}.${p.name.trim()}`, p.from.trim()]));
  return out;
}

/** CreateIntegration: empty maps are left out. */
export function wsCreateInput(api: string, f: WsForm, c: { region: string; account: string }): Record<string, unknown> {
  const m = members(f, c);
  for (const k of ["requestTemplates", "requestParameters"]) if (Object.keys((m[k] as object | undefined) ?? {}).length === 0) delete m[k];
  return { ApiId: api, ...m };
}
/** UpdateIntegration: the maps are sent whole, so a removed template or parameter is gone. */
export const wsUpdateInput = (api: string, id: string, f: WsForm, c: { region: string; account: string }): Record<string, unknown> => ({ ApiId: api, IntegrationId: id, ...members(f, c) });

/** The form of an integration that exists, for Edit. */
export function fromWs(i: HttpIntegration): WsForm {
  const t = awsTarget(i.integrationUri);
  const kind: WsKind = i.integrationType === "AWS_PROXY" ? "lambda" : i.integrationType === "AWS" ? "aws" : "http";
  const fn = /function:([A-Za-z0-9_-]+)/.exec(lambdaArnOf(i.integrationUri) ?? i.integrationUri ?? "")?.[1] ?? null;
  const pass = (WS_PASSTHROUGH as readonly string[]).includes(i.passthroughBehavior ?? "") ? (i.passthroughBehavior as WsPassthrough) : "WHEN_NO_MATCH";
  return {
    ...emptyWs,
    kind,
    proxy: i.integrationType === "HTTP_PROXY",
    fn,
    url: kind === "http" ? (i.integrationUri ?? "") : "",
    method: i.integrationMethod ?? "POST",
    aws: t ? { service: t.service, awsBy: t.by, action: t.by === "action" ? t.target : "", path: t.by === "path" ? t.target : "", awsMethod: i.integrationMethod ?? "GET", pathMaps: {} } : emptyWs.aws,
    role: /role\/(.+)$/.exec(i.credentialsArn ?? "")?.[1] ?? null,
    selection: i.templateSelectionExpression ?? "",
    templates: Object.entries(i.requestTemplates ?? {}).map(([key, text]) => ({ id: rowId(), key, text })),
    passthrough: pass,
    params: Object.entries(i.requestParameters ?? {}).flatMap(([k, from]) => {
      const m = PARAM.exec(k);
      return m ? [{ id: rowId(), where: m[1] as WsParam["where"], name: m[2]!, from }] : [];
    }),
    timeout: i.timeoutInMillis === undefined || i.timeoutInMillis === DEFAULT_TIMEOUT ? "" : String(i.timeoutInMillis),
  };
}

/** An integration response's form. */
export type WsResponseForm = { key: string; selection: string; templates: KeyText[] };
export const emptyWsResponse = (): WsResponseForm => ({ key: "$default", selection: "", templates: [{ id: rowId(), key: "$default", text: "" }] });

/** A key is `$default`, a status (`404`) or a regex between slashes (`/2\d\d/`), and one of each per integration. */
export function wsResponseProblem(f: WsResponseForm, have: readonly string[]): string | null {
  const k = f.key.trim();
  if (k === "") return "Enter the response key: $default, a status such as 404, or a pattern such as /4\\d\\d/.";
  if (have.includes(k)) return `The integration already has the ${k} response.`;
  const pattern = /^\/(.+)\/$/.exec(k);
  if (pattern) {
    try { new RegExp(pattern[1]!); } catch { return "The pattern between the slashes is not a regular expression."; }
  } else if (k !== "$default" && !/^[1-5]\d\d$/.test(k)) return "A response key is $default, a status such as 404, or a pattern between slashes such as /4\\d\\d/.";
  const keys = f.templates.map((t) => t.key.trim());
  if (keys.some((x) => x === "")) return "Give each response template its key, such as $default.";
  return new Set(keys).size === keys.length ? null : "Each key has one response template.";
}

export function wsResponseInput(api: string, integration: string, f: WsResponseForm): Record<string, unknown> {
  const templates = Object.fromEntries(f.templates.map((t) => [t.key.trim(), t.text]));
  return {
    ApiId: api,
    IntegrationId: integration,
    integrationResponseKey: f.key.trim() || "<key>",
    ...(f.selection.trim() ? { templateSelectionExpression: f.selection.trim() } : {}),
    ...(Object.keys(templates).length > 0 ? { responseTemplates: templates } : {}),
  };
}

/** The responses in the order they are tried: a status or a pattern first, `$default` last. */
export const responsesInOrder = (all: readonly WsIntegrationResponse[]): WsIntegrationResponse[] => [...all].sort((a, b) => Number(a.integrationResponseKey === "$default") - Number(b.integrationResponseKey === "$default") || a.integrationResponseKey.localeCompare(b.integrationResponseKey));

/** What a status gets: the response whose key fits it (`$default` when none does), as doze-cloud picks it. */
export function responseFor(all: readonly WsIntegrationResponse[], status: number): WsIntegrationResponse | undefined {
  const s = String(status);
  const fits = (k: string) => {
    const p = /^\/(.+)\/$/.exec(k);
    if (!p) return k === s;
    try { return new RegExp(`^(?:${p[1]})$`).test(s); } catch { return false; }
  };
  return all.find((r) => r.integrationResponseKey !== "$default" && fits(r.integrationResponseKey)) ?? all.find((r) => r.integrationResponseKey === "$default");
}
