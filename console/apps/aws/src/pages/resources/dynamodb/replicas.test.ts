import { describe, expect, test } from "bun:test";
import { classWords, consistencyWords, replicasOf } from "./replicas";

describe("a table's replicas", () => {
  test("a table of one Region has none", () => {
    expect(replicasOf({})).toBeNull();
    expect(replicasOf(undefined)).toBeNull();
  });

  test("replicas, witnesses and the consistency mode are read", () => {
    const r = replicasOf({
      Replicas: [{ RegionName: "eu-west-1", ReplicaStatus: "ACTIVE", ReplicaTableClassSummary: { TableClass: "STANDARD_INFREQUENT_ACCESS" } }, { RegionName: "us-west-2" }],
      MultiRegionConsistency: "STRONG",
      GlobalTableWitnesses: [{ RegionName: "us-east-2" }],
    })!;
    expect(r.replicas).toEqual([{ region: "eu-west-1", status: "ACTIVE", tableClass: "STANDARD_INFREQUENT_ACCESS" }, { region: "us-west-2", status: "ACTIVE", tableClass: null }]);
    expect(r.witnesses).toEqual(["us-east-2"]);
    expect(consistencyWords(r.consistency)).toBe("Strong consistency (MRSC)");
    expect(classWords(r.replicas[0]!.tableClass)).toBe("Standard-IA");
  });
});
