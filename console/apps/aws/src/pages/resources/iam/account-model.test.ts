import { describe, expect, test } from "bun:test";
import { audiencesOf, byNamespace, decodeJwt, issuerLinks, propertiesInput, propertiesProblem, tokenProblem } from "./account-model";

const b64url = (o: object) => btoa(JSON.stringify(o)).replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/, "");

describe("outbound federation", () => {
  test("the issuer's discovery and keys are under its URL", () => {
    expect(issuerLinks("http://127.0.0.1:4566/_doze/sts/issuer/abc/")).toEqual({ discovery: "http://127.0.0.1:4566/_doze/sts/issuer/abc/.well-known/openid-configuration", jwks: "http://127.0.0.1:4566/_doze/sts/issuer/abc/.well-known/jwks.json" });
  });
  test("a token reads back into its header and claims, and anything else is not one", () => {
    const token = `${b64url({ alg: "ES384", kid: "k1", typ: "JWT" })}.${b64url({ sub: "arn:aws:iam::1:root", aud: "my-service", "https://sts.amazonaws.com/": { aws_account: "1" } })}.sig`;
    expect(decodeJwt(token)).toEqual({ header: { alg: "ES384", kid: "k1", typ: "JWT" }, claims: { sub: "arn:aws:iam::1:root", aud: "my-service", "https://sts.amazonaws.com/": { aws_account: "1" } } });
    expect(decodeJwt("a.b")).toBeNull();
    expect(decodeJwt("!!.??.x")).toBeNull();
  });
  test("a token request needs an audience and a duration the model allows", () => {
    expect(audiencesOf("my-service, other\nmy-service\n ")).toEqual(["my-service", "other"]);
    expect(tokenProblem([], 300)).toContain("audience");
    expect(tokenProblem(["a"], 30)).toContain("60 to 3600");
    expect(tokenProblem(["a"], 300)).toBeNull();
    expect(tokenProblem(Array.from({ length: 11 }, (_, i) => `a${i}`), 300)).toContain("10");
  });
});

describe("account properties", () => {
  test("they are grouped by namespace and sorted", () => {
    expect(byNamespace({ "billing/team": "market", "billing/contact": "ops@example.com", "security/owner": "sre" })).toEqual([
      { namespace: "billing", rows: [{ name: "contact", value: "ops@example.com" }, { name: "team", value: "market" }] },
      { namespace: "security", rows: [{ name: "owner", value: "sre" }] },
    ]);
  });
  test("one save keeps to one namespace, each name once and without a slash", () => {
    expect(propertiesProblem("", [{ name: "a", value: "1" }])).toContain("namespace");
    expect(propertiesProblem("bill/ing", [{ name: "a", value: "1" }])).toContain("slash");
    expect(propertiesProblem("billing", [{ name: "", value: "" }])).toContain("at least one");
    expect(propertiesProblem("billing", [{ name: "", value: "x" }])).toContain("needs a name");
    expect(propertiesProblem("billing", [{ name: "a/b", value: "x" }])).toContain("slash");
    expect(propertiesProblem("billing", [{ name: "a", value: "1" }, { name: "a", value: "2" }])).toContain("same name");
    expect(propertiesProblem("billing", [{ name: "a", value: "1" }, { name: "", value: "" }])).toBeNull();
    expect(propertiesInput(" billing ", [{ name: " team ", value: "market" }, { name: "", value: "" }])).toEqual({ Properties: { "billing/team": "market" } });
  });
});
