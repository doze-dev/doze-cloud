import { describe, expect, test } from "bun:test";
import type { HttpIntegration } from "./types";
import { emptyWs, emptyWsResponse, fromWs, responseFor, responsesInOrder, wsCreateInput, wsProblem, wsResponseInput, wsResponseProblem, wsType, wsUpdateInput } from "./ws-model";

const c = { region: "us-east-1", account: "111122223333" };

describe("a WebSocket integration's calls", () => {
  test("HTTP, mapped: the method, the URL, the template selection expression, the templates, passthrough and the parameters", () => {
    const f = { ...emptyWs, url: "https://chat.market.example.com/messages", method: "PUT", selection: "$request.body.action", templates: [{ id: 1, key: "$default", text: '{"text": "$input.path(\'$.text\')"}' }], params: [{ id: 2, where: "header" as const, name: "X-Connection", from: "context.connectionId" }], timeout: "5000" };
    expect(wsProblem(f)).toBeNull();
    expect(wsCreateInput("w1", f, c)).toEqual({
      ApiId: "w1",
      integrationType: "HTTP",
      integrationMethod: "PUT",
      integrationUri: "https://chat.market.example.com/messages",
      timeoutInMillis: 5000,
      templateSelectionExpression: "$request.body.action",
      requestTemplates: { $default: '{"text": "$input.path(\'$.text\')"}' },
      passthroughBehavior: "WHEN_NO_MATCH",
      requestParameters: { "integration.request.header.X-Connection": "context.connectionId" },
    });
  });
  test("HTTP proxy has no templates; AWS by path is called with its verb; a function is AWS_PROXY", () => {
    const proxy = wsCreateInput("w1", { ...emptyWs, proxy: true, url: "https://x/y", templates: [{ id: 1, key: "$default", text: "t" }] }, c);
    expect(proxy).toEqual({ ApiId: "w1", integrationType: "HTTP_PROXY", integrationMethod: "POST", integrationUri: "https://x/y" });
    const s3 = wsCreateInput("w1", { ...emptyWs, kind: "aws", aws: { ...emptyWs.aws, service: "s3", awsBy: "path", path: "chat-log/{key}", awsMethod: "PUT" }, role: "gw" }, c);
    expect(s3).toMatchObject({ integrationType: "AWS", integrationMethod: "PUT", integrationUri: "arn:aws:apigateway:us-east-1:s3:path/chat-log/{key}", credentialsArn: "arn:aws:iam::111122223333:role/gw" });
    expect(wsCreateInput("w1", { ...emptyWs, kind: "aws" }, c)).toMatchObject({ integrationMethod: "POST", integrationUri: "arn:aws:apigateway:us-east-1:sqs:action/SendMessage" });
    expect(wsCreateInput("w1", { ...emptyWs, kind: "lambda", fn: "chat" }, c)).toEqual({ ApiId: "w1", integrationType: "AWS_PROXY", integrationUri: "arn:aws:lambda:us-east-1:111122223333:function:chat" });
    expect(wsType({ kind: "http", proxy: false })).toBe("HTTP");
  });
  test("an integration read back is the same form, and an update sends the maps whole", () => {
    const i: HttpIntegration = { integrationId: "i9", integrationType: "HTTP", integrationMethod: "POST", integrationUri: "https://x/y", templateSelectionExpression: "\\$default", requestTemplates: { $default: "{}" }, passthroughBehavior: "NEVER", requestParameters: { "integration.request.querystring.room": "route.request.body.room" }, timeoutInMillis: 29000 };
    const f = fromWs(i);
    expect(f).toMatchObject({ kind: "http", proxy: false, url: "https://x/y", selection: "\\$default", passthrough: "NEVER", timeout: "" });
    expect(f.params).toMatchObject([{ where: "querystring", name: "room", from: "route.request.body.room" }]);
    expect(wsUpdateInput("w1", "i9", { ...f, templates: [] }, c)).toMatchObject({ ApiId: "w1", IntegrationId: "i9", requestTemplates: {}, requestParameters: { "integration.request.querystring.room": "route.request.body.room" } });
    const s3 = fromWs({ integrationId: "i8", integrationType: "AWS", integrationMethod: "GET", integrationUri: "arn:aws:apigateway:us-east-1:s3:path/b/{key}" });
    expect(s3.aws).toMatchObject({ service: "s3", awsBy: "path", path: "b/{key}", awsMethod: "GET" });
  });
  test("what is wrong", () => {
    expect(wsProblem(emptyWs)).toContain("endpoint URL");
    const ok = { ...emptyWs, url: "https://x" };
    expect(wsProblem({ ...ok, timeout: "10" })).toContain("50 to 29,000");
    expect(wsProblem({ ...ok, templates: [{ id: 1, key: "a", text: "" }, { id: 2, key: "a", text: "" }] })).toBe("Each key has one request template.");
    expect(wsProblem({ ...ok, params: [{ id: 1, where: "header", name: "", from: "x" }] })).toContain("name");
    expect(wsProblem({ ...emptyWs, kind: "aws", aws: { ...emptyWs.aws, awsBy: "path", path: "" } })).toContain("path override");
  });
});

describe("a WebSocket integration's responses", () => {
  test("a key is $default, a status or a pattern between slashes", () => {
    const f = emptyWsResponse();
    expect(wsResponseProblem(f, [])).toBeNull();
    expect(wsResponseProblem(f, ["$default"])).toBe("The integration already has the $default response.");
    expect(wsResponseProblem({ ...f, key: "/4\\d\\d/" }, [])).toBeNull();
    expect(wsResponseProblem({ ...f, key: "/(/" }, [])).toContain("not a regular expression");
    expect(wsResponseProblem({ ...f, key: "ok" }, [])).toContain("a status such as 404");
    expect(wsResponseInput("w1", "i9", { key: "/2\\d\\d/", selection: "", templates: [{ id: 1, key: "$default", text: '{"ok": true}' }] })).toEqual({ ApiId: "w1", IntegrationId: "i9", integrationResponseKey: "/2\\d\\d/", responseTemplates: { $default: '{"ok": true}' } });
  });
  test("they are tried a status or pattern first and $default last, as doze-cloud picks them", () => {
    const all = [{ integrationResponseId: "a", integrationResponseKey: "$default" }, { integrationResponseId: "b", integrationResponseKey: "/4\\d\\d/" }, { integrationResponseId: "c", integrationResponseKey: "404" }];
    expect(responsesInOrder(all).map((r) => r.integrationResponseKey)).toEqual(["/4\\d\\d/", "404", "$default"]);
    expect(responseFor(all, 404)?.integrationResponseId).toBe("b");
    expect(responseFor(all, 200)?.integrationResponseId).toBe("a");
  });
});
