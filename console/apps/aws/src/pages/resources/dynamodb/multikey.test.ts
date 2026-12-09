import { describe, expect, test } from "bun:test";
import { blankIndex, createIndexInput, indexProblems } from "./index-model";
import { type Described, tableOf } from "./model";
import { BLANK_COND, request, START, sourcesOf } from "./request";
import { parseVector, searchInput } from "./vector-model";

const DESCRIBED: Described = {
  Table: {
    TableName: "matches",
    TableStatus: "ACTIVE",
    KeySchema: [{ AttributeName: "pk", KeyType: "HASH" }],
    AttributeDefinitions: [
      { AttributeName: "pk", AttributeType: "S" },
      { AttributeName: "tid", AttributeType: "S" },
      { AttributeName: "region", AttributeType: "S" },
      { AttributeName: "bracket", AttributeType: "S" },
      { AttributeName: "round", AttributeType: "N" },
      { AttributeName: "cat", AttributeType: "S" },
    ],
    GlobalSecondaryIndexes: [
      {
        IndexName: "by-round",
        IndexStatus: "ACTIVE",
        KeySchema: [
          { AttributeName: "tid", KeyType: "HASH" },
          { AttributeName: "region", KeyType: "HASH" },
          { AttributeName: "bracket", KeyType: "RANGE" },
          { AttributeName: "round", KeyType: "RANGE" },
        ],
        Projection: { ProjectionType: "ALL" },
      },
    ],
    VectorIndexes: [{ IndexName: "by-emb", IndexStatus: "ACTIVE", VectorAttribute: { AttributeName: "emb" }, Dimensions: 3, DistanceFunction: "COSINE", SearchSchema: [{ AttributeName: "cat", SearchSchemaElementType: "HASH" }], Projection: { ProjectionType: "KEYS_ONLY" } }],
    BillingModeSummary: { BillingMode: "PAY_PER_REQUEST" },
  },
};

const t = tableOf(DESCRIBED)!;
const source = sourcesOf(t)[1]!;

describe("a multi-attribute key", () => {
  test("is read in order, every attribute with its role and type", () => {
    expect(t.global[0]!.hashes.map((k) => k.name)).toEqual(["tid", "region"]);
    expect(t.global[0]!.ranges).toEqual([{ name: "bracket", type: "S" }, { name: "round", type: "N" }]);
    expect(source.keys.map((k) => `${k.role}:${k.name}`)).toEqual(["HASH:tid", "HASH:region", "RANGE:bracket", "RANGE:round"]);
  });

  test("a query names every partition attribute, then sort attributes from the left", () => {
    const q = { ...START, mode: "query" as const, index: "by-round", pk: "t1" };
    expect(request(q, source)).toBe("Give the partition key attribute, region.");
    const both = { ...q, more: { region: { ...BLANK_COND, v: "eu" } } };
    expect(request(both, source)).toMatchObject({ input: { KeyConditionExpression: "#pk = :pk AND #pk2 = :pk2", ExpressionAttributeNames: { "#pk2": "region" } } });
    const ranged = { ...both, sk: "upper", more: { ...both.more, round: { op: ">" as const, v: "2", v2: "" } } };
    expect(request(ranged, source)).toMatchObject({ input: { KeyConditionExpression: "#pk = :pk AND #pk2 = :pk2 AND #sk = :sk AND #sk2 > :s2", ExpressionAttributeValues: { ":s2": { N: "2" } } } });
    expect(request({ ...both, more: { ...both.more, round: { op: "=", v: "2", v2: "" } } }, source)).toContain("in order");
    expect(request({ ...ranged, sortOp: ">" }, source)).toContain("Only the last sort key condition");
  });

  test("the create-index form sends every key attribute and checks them", () => {
    const f = { ...blankIndex(), name: "by-two", pk: "tid", morePk: [{ name: "zone", type: "S" as const }], sk: "round", moreSk: [{ name: "score", type: "N" as const }] };
    const input = createIndexInput(t, f) as { AttributeDefinitions: unknown[]; GlobalSecondaryIndexUpdates: { Create: { KeySchema: unknown[] } }[] };
    expect(input.GlobalSecondaryIndexUpdates[0]!.Create.KeySchema).toEqual([
      { AttributeName: "tid", KeyType: "HASH" },
      { AttributeName: "zone", KeyType: "HASH" },
      { AttributeName: "round", KeyType: "RANGE" },
      { AttributeName: "score", KeyType: "RANGE" },
    ]);
    expect(input.AttributeDefinitions).toEqual([{ AttributeName: "zone", AttributeType: "S" }, { AttributeName: "score", AttributeType: "N" }]);
    expect(indexProblems(t, { ...f, morePk: [{ name: "tid", type: "S" }] }).sk).toContain("named twice");
    expect(indexProblems(t, { ...f, sk: "" }).sk).toContain("first sort key");
  });
});

describe("a vector search", () => {
  const v = t.vectors[0]!;
  test("reads a pasted vector as JSON or as a list", () => {
    expect(parseVector("[0.1, 0.2]")).toEqual([0.1, 0.2]);
    expect(parseVector("1, 2 3")).toEqual([1, 2, 3]);
    expect(parseVector("1, x")).toBe("Element 2 is not a number.");
  });
  test("asks for every partition of the index and the right number of dimensions", () => {
    expect(searchInput("matches", v, { vector: "1,0", k: "3", hash: {} })).toContain("3 dimensions");
    expect(searchInput("matches", v, { vector: "1,0,0", k: "3", hash: {} })).toContain("Give cat");
    expect(searchInput("matches", v, { vector: "1,0,0", k: "3", hash: { cat: "toys" } })).toMatchObject({
      IndexName: "by-emb",
      TopK: 3,
      SearchVector: [{ N: "1" }, { N: "0" }, { N: "0" }],
      SearchConditionExpression: "#h0 = :h0",
      ExpressionAttributeValues: { ":h0": { S: "toys" } },
    });
    expect(searchInput("matches", v, { vector: "0,0,0", k: "3", hash: { cat: "x" } })).toContain("not all zeros");
  });
});
