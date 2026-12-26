// API Gateway's integration views for what doze-cloud runs: a REST method whose AWS integration reads S3 by path (made on the Create method
// form, shown on the integration request, its path override edited), and a WebSocket API's HTTP integration with a request template,
// a request parameter and an integration response (made on the pages, shown on Integrations and on the route), against the shared doze-cloud.
import { mkdtempSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import type { Page } from "@playwright/test";
import { CONSOLE, ENDPOINT, advance, expect, test, unique } from "./fixtures";

/** Chooses `option` in the Select whose trigger has `testId`. */
const choose = async (page: Page, testId: string, option: string) => {
  await page.getByTestId(testId).click();
  await page.getByRole("option", { name: option, exact: true }).click();
};

test("apigateway__rest-method-create, AWS service: an S3 path override with its path parameter, then the integration request says it and it reads the object", async ({ page, cli, browserName }) => {
  const bucket = unique("files", browserName).toLowerCase();
  const ok = (args: string[]) => { const r = cli(args); expect(r.code, `${args.join(" ")}: ${r.out}`).toBe(0); return r.out; };
  ok(["s3api", "create-bucket", "--bucket", bucket]);
  const body = join(mkdtempSync(join(tmpdir(), "apigw-e2e-")), "order.csv");
  writeFileSync(body, "apples,3\n");
  ok(["s3api", "put-object", "--bucket", bucket, "--key", "order-1.csv", "--body", body]);
  const api = (JSON.parse(ok(["apigateway", "create-rest-api", "--name", bucket])) as { id: string }).id;
  const root = (JSON.parse(ok(["apigateway", "get-resources", "--rest-api-id", api])) as { items: { id: string }[] }).items[0]!.id;
  const files = (JSON.parse(ok(["apigateway", "create-resource", "--rest-api-id", api, "--parent-id", root, "--path-part", "files"])) as { id: string }).id;
  const key = (JSON.parse(ok(["apigateway", "create-resource", "--rest-api-id", api, "--parent-id", files, "--path-part", "{key}"])) as { id: string }).id;

  await page.goto(`${CONSOLE}/resources/apigateway/restapis/${api}?do=create-method&key=${key}`);
  await expect(page.locator("h1")).toHaveText("Create method");
  await page.getByTestId("integration-aws").click();
  await choose(page, "method-service", "s3");
  await expect(page.getByTestId("aws-by-path-only")).toContainText("S3 has no actions here");
  await page.getByTestId("aws-path").fill(`${bucket}/{key}`);
  // The {key} of the path override is mapped from the resource's own {key}, and PutMethod declares it.
  await expect(page.getByTestId("aws-path-from-key")).toHaveValue("method.request.path.key");
  const code = page.getByTestId("call-panel-code");
  await expect(code.first()).toContainText('"method.request.path.key": true');
  await expect(code.nth(1)).toContainText(`"uri": "arn:aws:apigateway:us-east-1:s3:path/${bucket}/{key}"`);
  await expect(code.nth(1)).toContainText('"integrationHttpMethod": "GET"');
  await expect(code.nth(1)).toContainText('"integration.request.path.key": "method.request.path.key"');
  await advance(page);
  await expect(page.getByTestId("method-banner")).toContainText("Method GET /files/{key} created.");
  const made = JSON.parse(ok(["apigateway", "get-integration", "--rest-api-id", api, "--resource-id", key, "--http-method", "GET"])) as { type: string; httpMethod: string; uri: string; requestParameters: Record<string, string> };
  expect(made).toMatchObject({ type: "AWS", httpMethod: "GET", uri: `arn:aws:apigateway:us-east-1:s3:path/${bucket}/{key}`, requestParameters: { "integration.request.path.key": "method.request.path.key" } });

  // It answers: deployed, a GET of /files/order-1.csv is S3's GetObject of the object.
  ok(["apigateway", "create-deployment", "--rest-api-id", api, "--stage-name", "prod"]);
  const got = await fetch(`${ENDPOINT}/_aws/execute-api/${api}/prod/files/order-1.csv`);
  expect(await got.text()).toBe("apples,3\n");

  await page.goto(`${CONSOLE}/resources/apigateway/restapis/${api}?do=method&key=${key}&sel=GET&mode=integration`);
  const settings = page.getByTestId("integration-settings");
  await expect(settings).toContainText("AWS service");
  await expect(settings).toContainText("S3 (s3, us-east-1)");
  await expect(page.getByTestId("aws-path-shown")).toHaveText(`/${bucket}/{key}`);
  await expect(page.getByTestId("aws-path-fills")).toContainText("{key} from method.request.path.key");
  await expect(page.getByTestId("integration-paths")).toContainText("method.request.path.key");
  await expect(page.getByTestId("integration-templates")).toContainText("every directive but #parse, #include and #evaluate");
  await expect(page.getByTestId("method-tab-integration")).not.toContainText("Firehose");

  // Edit: a {bucket} placeholder is said to have no mapping until it is mapped, and the new path is a /uri patch.
  await page.getByTestId("edit-integration").click();
  const dialog = page.getByTestId("integration-dialog");
  await dialog.getByTestId("aws-path").fill("{bucket}/{key}");
  await expect(dialog.getByTestId("unfilled-paths")).toContainText("{bucket} has no path parameter");
  await dialog.getByTestId("map-unfilled").click();
  await dialog.getByTestId("param-from").last().fill(`'${bucket}'`);
  await expect(dialog.getByTestId("unfilled-paths")).toHaveCount(0);
  await dialog.getByTestId("integration-save").click();
  await expect(dialog).toBeHidden();
  await expect(page.getByTestId("aws-path-shown")).toHaveText("/{bucket}/{key}");
  const edited = JSON.parse(ok(["apigateway", "get-integration", "--rest-api-id", api, "--resource-id", key, "--http-method", "GET"])) as { uri: string; requestParameters: Record<string, string> };
  expect(edited.uri).toBe("arn:aws:apigateway:us-east-1:s3:path/{bucket}/{key}");
  expect(edited.requestParameters["integration.request.path.bucket"]).toBe(`'${bucket}'`);
  ok(["apigateway", "delete-rest-api", "--rest-api-id", api]);
});

test("apigateway__http-route-integration, WebSocket: an HTTP integration with a template and a parameter, an integration response, and the route that answers", async ({ page, cli, browserName }) => {
  const ok = (args: string[]) => { const r = cli(args); expect(r.code, `${args.join(" ")}: ${r.out}`).toBe(0); return r.out; };
  const ws = (JSON.parse(ok(["apigatewayv2", "create-api", "--name", unique("chat", browserName), "--protocol-type", "WEBSOCKET", "--route-selection-expression", "$request.body.action"])) as { ApiId: string }).ApiId;

  // A two-way route, made on the page.
  await page.goto(`${CONSOLE}/resources/apigateway/apis/${ws}?do=create-route`);
  await page.getByTestId("route-path").fill("sendMessage");
  await expect(page.getByTestId("call-panel")).toContainText('"routeResponseSelectionExpression": "$default"');
  await advance(page);
  await expect(page.getByTestId("route-banner")).toContainText("Route sendMessage created.");

  await page.goto(`${CONSOLE}/resources/apigateway/apis/${ws}?do=create-integration`);
  await expect(page.locator("h1")).toHaveText("Create integration");
  await page.getByTestId("ws-url").fill("https://chat.market.example.com/messages");
  await page.getByTestId("ws-templates-add").click();
  await page.getByTestId("ws-templates-text").fill('{"text": "$input.path(\'$.text\')"}');
  await page.getByTestId("ws-param-add").click();
  await page.getByTestId("ws-param-name").fill("X-Connection");
  await page.getByTestId("ws-param-from").fill("context.connectionId");
  await choose(page, "integration-route", "sendMessage");
  const call = page.getByTestId("call-panel");
  await expect(call).toContainText('"integrationType": "HTTP"');
  await expect(call).toContainText('"templateSelectionExpression": "\\\\$default"');
  await expect(call).toContainText('"integration.request.header.X-Connection": "context.connectionId"');
  await advance(page);
  await expect(page.getByTestId("integration-banner")).toContainText("UpdateRoute attached it to sendMessage.");

  const int = (JSON.parse(ok(["apigatewayv2", "get-integrations", "--api-id", ws])) as { Items: { IntegrationId: string; IntegrationType: string; RequestTemplates: Record<string, string>; RequestParameters: Record<string, string> }[] }).Items[0]!;
  expect(int.IntegrationType).toBe("HTTP");
  expect(int.RequestTemplates.$default).toContain("$input.path");
  expect(int.RequestParameters["integration.request.header.X-Connection"]).toBe("context.connectionId");

  const details = page.getByTestId("ws-integration");
  await expect(details.getByTestId("ws-integration-settings")).toContainText("HTTP, mapped (HTTP)");
  await expect(details.getByTestId("ws-integration-settings")).toContainText("https://chat.market.example.com/messages");
  await expect(details.getByTestId("ws-integration-routes")).toContainText("sendMessage (answers the client)");
  await expect(details.getByTestId("ws-request-templates")).toContainText("$default");
  await expect(details.getByTestId("ws-request-params")).toContainText("header.X-Connection");
  await expect(details.getByTestId("ws-no-responses")).toBeVisible();

  await details.getByTestId("ws-response-create").click();
  const dialog = page.getByTestId("ws-response-dialog");
  await dialog.getByTestId("ws-response-key").fill("ok");
  await dialog.getByTestId("ws-response-dialog-submit").click();
  await expect(dialog.getByTestId("ws-response-dialog-problem")).toContainText("a status such as 404");
  await dialog.getByTestId("ws-response-key").fill("/2\\d\\d/");
  await dialog.getByTestId("ws-response-templates-text").fill('{"sent": true}');
  await expect(dialog.getByTestId("ws-response-dialog-call")).toContainText('"integrationResponseKey": "/2\\\\d\\\\d/"');
  await dialog.getByTestId("ws-response-dialog-submit").click();
  await expect(dialog).toBeHidden();
  await expect(details.getByTestId("ws-response")).toHaveCount(1);
  await expect(details.getByTestId("ws-response")).toContainText("A status the pattern 2\\d\\d matches");
  const responses = JSON.parse(ok(["apigatewayv2", "get-integration-responses", "--api-id", ws, "--integration-id", int.IntegrationId])) as { Items: { IntegrationResponseKey: string; ResponseTemplates: Record<string, string> }[] };
  expect(responses.Items).toMatchObject([{ IntegrationResponseKey: "/2\\d\\d/", ResponseTemplates: { $default: '{"sent": true}' } }]);

  // Edit: the method is changed, and the template removed (the maps are sent whole).
  await details.getByTestId("ws-integration-edit").click();
  const edit = page.getByTestId("ws-integration-dialog");
  await choose(page, "ws-method", "PUT");
  await edit.getByRole("button", { name: "Remove template" }).click();
  await edit.getByTestId("ws-integration-dialog-submit").click();
  await expect(edit).toBeHidden();
  const after = (JSON.parse(ok(["apigatewayv2", "get-integration", "--api-id", ws, "--integration-id", int.IntegrationId])) as { IntegrationMethod: string; RequestTemplates?: Record<string, string> });
  expect(after.IntegrationMethod).toBe("PUT");
  expect(after.RequestTemplates ?? {}).toEqual({});

  await page.goto(`${CONSOLE}/resources/apigateway/apis/${ws}`);
  await page.getByTestId("route-key").filter({ hasText: "sendMessage" }).click();
  await expect(page.getByTestId("selected-route")).toContainText("(HTTP, details, change)");
  await expect(page.getByTestId("route-two-way")).toContainText("Route response selection expression: $default");
  ok(["apigatewayv2", "delete-api", "--api-id", ws]);
});
