// The Global tables card of a table's Overview: the replicas DescribeTable lists. They are kept and described; no item is copied
// to another Region locally, and the card says so.
import { DataTable } from "@doze/ui/components/app/data-table";
import { StatusDot } from "@doze/ui/components/app/status-dot";
import { LocalStatus } from "../../../kit/local-status";
import { Card } from "../deep/parts";
import { classWords, consistencyWords, type Replica, type Replicas } from "./replicas";
import { Facts } from "./tab-parts";

export function ReplicasCard({ r }: { r: Replicas }) {
  return (
    <Card title={`Replicas (${r.replicas.length})`} lede="The Regions this table is a global table in. The columns are fields of Replicas in DescribeTable." testId="table-replicas">
      <DataTable<Replica> aria-label="Replicas" data={r.replicas} rowId={(x) => x.region} maxHeight={280} empty="No replicas."
        columns={[
          { id: "region", header: "Region", accessorFn: (x) => x.region, meta: { mono: true } },
          { id: "status", header: "Replication status", size: 200, accessorFn: (x) => x.status, cell: (c) => <StatusDot tone={c.row.original.status === "ACTIVE" ? "ok" : "warn"}>{c.row.original.status.charAt(0) + c.row.original.status.slice(1).toLowerCase()}</StatusDot> },
          { id: "class", header: "Table class", size: 160, accessorFn: (x) => classWords(x.tableClass) },
        ]} />
      <div className="mt-4">
        <Facts rows={([["Multi-Region consistency", consistencyWords(r.consistency)], ["Witness Region", r.witnesses.length ? <span className="font-mono text-[13.5px]" key="w">{r.witnesses.join(", ")}</span> : null], ["Settings replication", r.settingsMode ? (r.settingsMode === "ENABLED" ? "On" : "Off") : null]] as [string, React.ReactNode][]).filter(([, v]) => v !== null)} />
      </div>
      <LocalStatus state="unreplicated" className="mt-3" reason="The replicas are kept and described, and no item is copied to another Region. Each Region's own table can still be used on its own." />
    </Card>
  );
}
