import { describe, expect, test } from "bun:test";
import type { ParamSpec } from "../../api/types/ParamSpec";
import { choicesOf } from "./list-params";
import { listParams, paramValues, resourceSearch } from "./search";

const cluster = (value: string | null, names: string[]): ParamSpec => ({ key: "cluster", label: "Cluster", input: "select", value, options: names.map((n) => ({ value: n, label: n, count: null })) });

describe("a list's selectors", () => {
  test("the choices are what the server listed, with the value it holds first when it listed no such choice", () => {
    expect(choicesOf(cluster("market", ["market", "shop"])).map((c) => c.value)).toEqual(["market", "shop"]);
    expect(choicesOf(cluster("default", ["market"])).map((c) => c.value)).toEqual(["default", "market"]);
    expect(choicesOf(cluster(null, []))).toEqual([]);
  });

  test("the address keeps p.<key> selectors and no other key, and the list call takes them by key", () => {
    const s = { "p.cluster": "market", "p.status": "STOPPED", "p.Bad": "x", "p.long": "y".repeat(300), "p.n": 3, q: "web" };
    expect(listParams(s)).toEqual({ "p.cluster": "market", "p.status": "STOPPED" });
    expect(paramValues(s)).toEqual({ cluster: "market", status: "STOPPED" });
    expect(resourceSearch(s)).toEqual({ q: "web", "p.cluster": "market", "p.status": "STOPPED" });
  });
});
