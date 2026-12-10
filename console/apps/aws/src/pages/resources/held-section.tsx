// What operations doze-cloud does not build were given for one service: accepted and stored, not active locally. Shown apart from
// the service's live resources, under them and quieter, so a developer sees what a Terraform apply made that nothing runs.
import { ArchiveIcon } from "lucide-react";
import { useMemo } from "react";
import { type DataColumn, DataTable } from "@doze/ui/components/app/data-table";
import { dateTimeUtc, number } from "@doze/ui/lib/format";
import { useHeld } from "../../api/queries";
import type { HeldRow } from "../../api/types/HeldRow";
import { ago } from "../../people";

function columns(now: number): DataColumn<HeldRow>[] {
  return [
    { id: "kind", header: "Kind", size: 190, min: 130, accessorKey: "kind" },
    { id: "name", header: "Name", size: 240, min: 140, accessorKey: "name", meta: { mono: true }, cell: (c) => <span className="text-foreground">{c.getValue<string>()}</span> },
    { id: "ref", header: "ARN or id", size: 360, min: 160, accessorFn: (r) => r.arn ?? r.id ?? "", meta: { mono: true }, cell: (c) => (c.getValue<string>() ? <span title={c.getValue<string>()}>{c.getValue<string>()}</span> : <span className="text-muted-foreground">None</span>) },
    { id: "made", header: "Made by", size: 220, min: 140, accessorFn: (r) => r.made_by ?? "", meta: { mono: true } },
    { id: "created", header: "Stored", size: 130, min: 100, sortDescFirst: true, accessorKey: "created_ms", cell: (c) => <span title={dateTimeUtc(c.row.original.created_ms)}>{ago(c.row.original.created_ms, now)}</span> },
  ];
}

/** The service's held resources, when it has any (nothing is drawn when it has none). */
export function HeldSection({ service }: { service: string }) {
  const held = useHeld();
  const rows = useMemo(() => held.data?.rows.filter((r) => r.service === service) ?? [], [held.data, service]);
  // "Stored 3 min ago" as of the read: rows are drawn only once there is one.
  const now = held.dataUpdatedAt;
  const cols = useMemo(() => columns(now), [now]);
  if (rows.length === 0) return null;
  return (
    <section className="mt-10 border-t pt-6" aria-labelledby="held-h" data-testid="held-section">
      <div className="flex items-start gap-3">
        <ArchiveIcon aria-hidden className="mt-0.5 size-4 shrink-0 text-muted-foreground" />
        <div className="min-w-0">
          <h2 id="held-h" className="text-[15px] leading-6 font-semibold text-foreground">
            Stored, not active locally <span className="font-normal text-muted-foreground">· {number(rows.length)}</span>
          </h2>
          <p className="mt-0.5 max-w-[72ch] text-[13px] text-muted-foreground" data-testid="held-lede">
            Made by operations doze-cloud does not build. Each was checked against AWS's model and stored, so a Get, Describe or List finds it and a Delete removes it; nothing runs it.
          </p>
        </div>
      </div>
      <div className="mt-4 opacity-90">
        <DataTable aria-label="Stored, not active locally" data={rows} columns={cols} rowId={(r) => `${r.api}/${r.kind}/${r.name}`} maxRows={8} />
      </div>
    </section>
  );
}

/** `2 stored, not active` for a service's card; `null` when it holds none. */
export function heldWords(rows: readonly HeldRow[] | undefined, service: string): string | null {
  const n = rows?.filter((r) => r.service === service).length ?? 0;
  return n > 0 ? `${number(n)} stored, not active` : null;
}
