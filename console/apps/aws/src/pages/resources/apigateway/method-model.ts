// A method's form and the calls it makes: PutMethod, PutIntegration, and for a non-proxy integration a 200 method response and a 200
// integration response (what the console adds to every method it creates, so the method can answer).
import { placeholders, restLambdaUri } from "./words";

export type IntegrationKind = "lambda" | "http" | "mock" | "aws";
/** How an AWS service integration names what it calls: an action (`action/SendMessage`), or a path override (`path/<bucket>/<key>`). */
export type AwsBy = "action" | "path";
export type MethodForm = {
  method: string;
  kind: IntegrationKind;
  proxy: boolean;
  fn: string | null;
  url: string;
  httpMethod: string;
  service: string;
  awsBy: AwsBy;
  action: string;
  /** The path override, after `path/`: `market-uploads/{key}`. */
  path: string;
  /** The verb the service is called with by path; the method's own when empty. */
  awsMethod: string;
  /** Where each `{name}` of the path override is mapped from, as typed (`method.request.path.key`); a name not here takes the default. */
  pathMaps: Record<string, string>;
  role: string | null;
  authorization: "NONE" | "AWS_IAM" | "CUSTOM";
  authorizer: string | null;
  apiKey: boolean;
  operation: string;
};
export const METHODS = ["GET", "POST", "PUT", "PATCH", "DELETE", "HEAD", "OPTIONS", "ANY"] as const;
/** The verbs a service is called with by path. */
export const AWS_METHODS = ["GET", "PUT", "POST", "DELETE", "HEAD", "PATCH"] as const;
/** The services an AWS service integration can call here, by the prefix in the integration's URI. S3 is called by path only. */
export const SERVICES = ["s3", "sqs", "sns", "dynamodb", "kinesis", "states", "events"] as const;
/** The services called by path only (no action form). */
export const PATH_ONLY: readonly string[] = ["s3"];
export const emptyMethod: MethodForm = { method: "GET", kind: "lambda", proxy: true, fn: null, url: "", httpMethod: "", service: "sqs", awsBy: "action", action: "SendMessage", path: "", awsMethod: "", pathMaps: {}, role: null, authorization: "NONE", authorizer: null, apiKey: false, operation: "" };

/** The path override as the URI takes it: no leading slash. */
export const cleanPath = (p: string): string => p.trim().replace(/^\/+/, "");
/** The verb a path integration calls the service with. */
export const awsVerb = (f: Pick<MethodForm, "awsMethod" | "method">): string => f.awsMethod || (f.method === "ANY" ? "GET" : f.method);

/** Where a `{name}` of the path override comes from: what was typed, else the method's own path parameter of that name when the
 * resource has one (`/files/{key}` gives `method.request.path.key`), else nothing yet. */
export function pathSource(f: Pick<MethodForm, "pathMaps">, name: string, resourcePath: string): string {
  const typed = f.pathMaps[name];
  if (typed !== undefined) return typed.trim();
  return placeholders(resourcePath).includes(name) ? `method.request.path.${name}` : "";
}
/** The `integration.request.path.*` mappings of a path override, one per `{name}`. */
export function pathMappings(f: Pick<MethodForm, "path" | "pathMaps">, resourcePath: string): Record<string, string> {
  return Object.fromEntries(placeholders(f.path).map((n) => [`integration.request.path.${n}`, pathSource(f, n, resourcePath)]));
}

export function methodProblem(f: MethodForm, taken: readonly string[], resourcePath = "/"): string | null {
  if (taken.includes(f.method)) return `The resource already has a ${f.method} method.`;
  if (f.kind === "lambda" && !f.fn) return "Choose the Lambda function.";
  if (f.kind === "http" && !/^https?:\/\/\S+$/.test(f.url.trim())) return "Enter the endpoint URL, starting with https:// or http://.";
  if (f.kind === "aws" && f.awsBy === "action" && f.action.trim() === "") return "Enter the action to call.";
  if (f.kind === "aws" && f.awsBy === "path") {
    if (cleanPath(f.path) === "") return "Enter the path override, such as market-uploads/{key}.";
    if (/\s/.test(cleanPath(f.path))) return "A path override has no spaces.";
    const unmapped = placeholders(f.path).find((n) => pathSource(f, n, resourcePath) === "");
    if (unmapped) return `Say where {${unmapped}} is mapped from, such as method.request.path.${unmapped}.`;
  }
  if (f.authorization === "CUSTOM" && !f.authorizer) return "Choose the authorizer.";
  return null;
}

export type Where = { api: string; resource: string; region: string; account: string; /** The resource's path, for the path parameters it has. */ path?: string };
export type Call = { operation: string; input: Record<string, unknown> };

/** The method request's path parameters a path override's mappings read (`method.request.path.key`): declared on the method, as AWS asks. */
function declaredPaths(f: MethodForm, w: Where): Record<string, boolean> {
  if (f.kind !== "aws" || f.awsBy !== "path") return {};
  const used = Object.values(pathMappings(f, w.path ?? "/")).filter((s) => s.startsWith("method.request.path."));
  return Object.fromEntries(used.map((s) => [s, true]));
}

/** The method's own request: what a caller must carry. */
export function methodInput(f: MethodForm, w: Where): Record<string, unknown> {
  const paths = declaredPaths(f, w);
  return {
    restApiId: w.api,
    resourceId: w.resource,
    httpMethod: f.method,
    authorizationType: f.authorization,
    ...(f.authorization === "CUSTOM" && f.authorizer ? { authorizerId: f.authorizer } : {}),
    ...(f.apiKey ? { apiKeyRequired: true } : {}),
    ...(f.operation.trim() ? { operationName: f.operation.trim() } : {}),
    ...(Object.keys(paths).length > 0 ? { requestParameters: paths } : {}),
  };
}

/** An AWS service integration: an action called with POST, or a path override called with its verb and its path mappings. */
function awsInput(f: MethodForm, w: Where): Record<string, unknown> {
  const role = f.role ? { credentials: `arn:aws:iam::${w.account}:role/${f.role}` } : {};
  if (f.awsBy === "action") return { type: "AWS", httpMethod: "POST", uri: `arn:aws:apigateway:${w.region}:${f.service}:action/${f.action.trim() || "<action>"}`, ...role };
  const maps = pathMappings(f, w.path ?? "/");
  return {
    type: "AWS",
    httpMethod: awsVerb(f),
    uri: `arn:aws:apigateway:${w.region}:${f.service}:path/${cleanPath(f.path) || "<path>"}`,
    ...role,
    ...(Object.keys(maps).length > 0 ? { requestParameters: Object.fromEntries(Object.entries(maps).map(([k, v]) => [k, v || "<mapped from>"])) } : {}),
  };
}

/** What the integration is, by kind: a Lambda function is always called with POST, whatever the method is. */
export function integrationInput(f: MethodForm, w: Where): Record<string, unknown> {
  const at = { restApiId: w.api, resourceId: w.resource, requestHttpMethod: f.method };
  switch (f.kind) {
    case "lambda":
      return { ...at, type: f.proxy ? "AWS_PROXY" : "AWS", httpMethod: "POST", uri: restLambdaUri(w.region, f.fn ? `arn:aws:lambda:${w.region}:${w.account}:function:${f.fn}` : "<function>") };
    case "http":
      return { ...at, type: f.proxy ? "HTTP_PROXY" : "HTTP", httpMethod: f.httpMethod || (f.method === "ANY" ? "POST" : f.method), uri: f.url.trim() || "<endpoint URL>" };
    case "mock":
      return { ...at, type: "MOCK", requestTemplates: { "application/json": '{"statusCode": 200}' } };
    case "aws":
      return { ...at, ...awsInput(f, w) };
  }
}

/** Every call the form makes, in order. */
export function methodCalls(f: MethodForm, w: Where): Call[] {
  const calls: Call[] = [{ operation: "PutMethod", input: methodInput(f, w) }, { operation: "PutIntegration", input: integrationInput(f, w) }];
  const proxy = (f.kind === "lambda" || f.kind === "http") && f.proxy;
  if (!proxy) {
    const at = { restApiId: w.api, resourceId: w.resource, httpMethod: f.method, statusCode: "200" };
    calls.push({ operation: "PutMethodResponse", input: at }, { operation: "PutIntegrationResponse", input: at });
  }
  return calls;
}

export const settingsSummary = (f: MethodForm): string => `${f.authorization === "NONE" ? "None" : f.authorization === "AWS_IAM" ? "IAM" : "Lambda authorizer"}, API key ${f.apiKey ? "required" : "not required"}.`;
