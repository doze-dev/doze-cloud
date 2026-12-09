import { describe, expect, test } from "bun:test";
import { emptyMethod, methodCalls, methodProblem, pathMappings, settingsSummary } from "./method-model";

const w = { api: "k3x", resource: "r8w", region: "us-east-1", account: "111122223333" };

describe("a method's calls", () => {
  test("a Lambda proxy is PutMethod and PutIntegration (the function is always called with POST), as the board's calls show", () => {
    const calls = methodCalls({ ...emptyMethod, method: "POST", fn: "resize-product-image" }, w);
    expect(calls.map((c) => c.operation)).toEqual(["PutMethod", "PutIntegration"]);
    expect(calls[0]!.input).toEqual({ restApiId: "k3x", resourceId: "r8w", httpMethod: "POST", authorizationType: "NONE" });
    expect(calls[1]!.input).toEqual({ restApiId: "k3x", resourceId: "r8w", requestHttpMethod: "POST", type: "AWS_PROXY", httpMethod: "POST", uri: "arn:aws:apigateway:us-east-1:lambda:path/2015-03-31/functions/arn:aws:lambda:us-east-1:111122223333:function:resize-product-image/invocations" });
  });
  test("a non-proxy integration gets the 200 responses the console adds", () => {
    expect(methodCalls({ ...emptyMethod, kind: "mock" }, w).map((c) => c.operation)).toEqual(["PutMethod", "PutIntegration", "PutMethodResponse", "PutIntegrationResponse"]);
    expect(methodCalls({ ...emptyMethod, kind: "lambda", proxy: false, fn: "f" }, w)[1]!.input).toMatchObject({ type: "AWS" });
  });
  test("HTTP uses the method's own verb unless told otherwise; an AWS service names its action", () => {
    expect(methodCalls({ ...emptyMethod, kind: "http", url: "https://catalog.market.example.com/v1/products" }, w)[1]!.input).toMatchObject({ type: "HTTP_PROXY", httpMethod: "GET" });
    expect(methodCalls({ ...emptyMethod, kind: "aws", service: "sqs", action: "SendMessage", role: "gw" }, w)[1]!.input).toMatchObject({ type: "AWS", uri: "arn:aws:apigateway:us-east-1:sqs:action/SendMessage", credentials: "arn:aws:iam::111122223333:role/gw" });
  });
  test("an S3 path override is called with its own verb, its {name}s mapped from the method's path parameters, which PutMethod declares", () => {
    const f = { ...emptyMethod, method: "PUT", kind: "aws" as const, service: "s3", awsBy: "path" as const, path: "/market-uploads/{key}" };
    const calls = methodCalls(f, { ...w, path: "/files/{key}" });
    expect(calls[0]!.input).toMatchObject({ requestParameters: { "method.request.path.key": true } });
    expect(calls[1]!.input).toEqual({ restApiId: "k3x", resourceId: "r8w", requestHttpMethod: "PUT", type: "AWS", httpMethod: "PUT", uri: "arn:aws:apigateway:us-east-1:s3:path/market-uploads/{key}", requestParameters: { "integration.request.path.key": "method.request.path.key" } });
    expect(calls.map((c) => c.operation)).toEqual(["PutMethod", "PutIntegration", "PutMethodResponse", "PutIntegrationResponse"]);
    // A verb chosen for the service, a bucket taken from a querystring, and a constant are kept as typed.
    const g = { ...f, path: "{bucket}/{key}", awsMethod: "HEAD", pathMaps: { bucket: "method.request.querystring.b" } };
    expect(methodCalls(g, { ...w, path: "/files/{key}" })[1]!.input).toMatchObject({ httpMethod: "HEAD", requestParameters: { "integration.request.path.bucket": "method.request.querystring.b", "integration.request.path.key": "method.request.path.key" } });
    expect(pathMappings({ path: "{a}/{b+}", pathMaps: { a: "'fixed'" } }, "/x/{b}")).toEqual({ "integration.request.path.a": "'fixed'", "integration.request.path.b": "method.request.path.b" });
  });
  test("a path override needs a path, and a source for each {name}", () => {
    const f = { ...emptyMethod, kind: "aws" as const, service: "s3", awsBy: "path" as const };
    expect(methodProblem(f, [])).toBe("Enter the path override, such as market-uploads/{key}.");
    expect(methodProblem({ ...f, path: "uploads/{key}" }, [], "/files")).toBe("Say where {key} is mapped from, such as method.request.path.key.");
    expect(methodProblem({ ...f, path: "uploads/{key}" }, [], "/files/{key}")).toBeNull();
    expect(methodProblem({ ...f, path: "a b" }, [])).toBe("A path override has no spaces.");
  });
  test("what is wrong, first", () => {
    expect(methodProblem(emptyMethod, ["GET"])).toBe("The resource already has a GET method.");
    expect(methodProblem({ ...emptyMethod, method: "POST" }, ["GET"])).toBe("Choose the Lambda function.");
    expect(methodProblem({ ...emptyMethod, kind: "http", url: "x" }, [])).toContain("Enter the endpoint URL");
    expect(methodProblem({ ...emptyMethod, kind: "mock" }, [])).toBeNull();
    expect(settingsSummary({ ...emptyMethod, authorization: "AWS_IAM", apiKey: true })).toBe("IAM, API key required.");
  });
});
