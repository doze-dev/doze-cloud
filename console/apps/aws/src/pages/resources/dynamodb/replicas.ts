// A table's replicas (global tables version 2019.11.21) as DescribeTable says them. Pure: no calls here.

export type Replica = { region: string; status: string; tableClass: string | null };
export type Replicas = { replicas: Replica[]; consistency: "EVENTUAL" | "STRONG"; witnesses: string[]; settingsMode: string | null };

type Raw = {
  Replicas?: { RegionName?: string; ReplicaStatus?: string; ReplicaTableClassSummary?: { TableClass?: string } }[];
  MultiRegionConsistency?: string;
  GlobalTableWitnesses?: { RegionName?: string }[];
  GlobalTableSettingsReplicationMode?: string;
};

/** The replicas of a described table; null when it has none (a table of one Region). */
export function replicasOf(table: Raw | undefined): Replicas | null {
  const list = (table?.Replicas ?? []).filter((r) => r.RegionName);
  const witnesses = (table?.GlobalTableWitnesses ?? []).map((w) => w.RegionName ?? "").filter(Boolean);
  if (list.length === 0 && witnesses.length === 0) return null;
  return {
    replicas: list.map((r) => ({ region: r.RegionName!, status: r.ReplicaStatus ?? "ACTIVE", tableClass: r.ReplicaTableClassSummary?.TableClass ?? null })),
    consistency: table?.MultiRegionConsistency === "STRONG" ? "STRONG" : "EVENTUAL",
    witnesses,
    settingsMode: table?.GlobalTableSettingsReplicationMode ?? null,
  };
}

/** `Eventual consistency (MREC)`, as AWS's console names the modes. */
export const consistencyWords = (c: Replicas["consistency"]): string => (c === "STRONG" ? "Strong consistency (MRSC)" : "Eventual consistency (MREC)");

/** `Standard`, `Standard-IA`. */
export const classWords = (c: string | null): string => (c === "STANDARD_INFREQUENT_ACCESS" ? "Standard-IA" : "Standard");
