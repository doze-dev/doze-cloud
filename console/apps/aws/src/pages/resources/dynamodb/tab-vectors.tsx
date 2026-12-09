// A table's vector indexes on its Indexes tab: each with its vector attribute, dimensions, distance function, search schema and
// status, and Search vectors, a dialog over the tab: paste a vector, choose K, and see the nearest items ranked with their scores.
// The search is exact: doze-cloud reads every item and keeps the nearest K.
import { SearchIcon } from "lucide-react";
import { useState } from "react";
import { type DataColumn, DataTable } from "@doze/ui/components/app/data-table";
import { StatusDot } from "@doze/ui/components/app/status-dot";
import { Button } from "@doze/ui/components/ui/button";
import { Dialog, DialogContent, DialogDescription, DialogHeader, DialogTitle } from "@doze/ui/components/ui/dialog";
import { Input } from "@doze/ui/components/ui/input";
import { Textarea } from "@doze/ui/components/ui/textarea";
import { CallPanel, Field } from "../../../kit";
import { Card, Refused } from "../deep/parts";
import { useOp } from "../deep/api";
import { cell } from "./json";
import { projectionWords, TYPE_WORDS, type VectorInfo } from "./model";
import { Said, tableTarget } from "./parts";
import { blankSearch, MOST_K, metricWords, type SearchForm, type SearchResult, scoreText, scoreWords, searchInput } from "./vector-model";

const status = (s: string) => <StatusDot tone={s === "ACTIVE" ? "ok" : "warn"}>{s.charAt(0) + s.slice(1).toLowerCase()}</StatusDot>;

function columns(onSearch: (v: VectorInfo) => void): DataColumn<VectorInfo>[] {
  return [
    { id: "name", header: "Index name", accessorFn: (r) => r.name, size: 200, min: 120, meta: { mono: true }, cell: (c) => <span className="font-mono text-[13px] font-medium text-bright">{c.row.original.name}</span> },
    { id: "status", header: "Status", accessorFn: (r) => r.status, size: 130, fit: 90, cell: (c) => status(c.row.original.status) },
    {
      id: "vector",
      header: "Vector",
      accessorFn: (r) => r.attribute,
      size: 220,
      min: 140,
      cell: (c) => (
        <span className="grid" data-testid={`vector-of-${c.row.original.name}`}>
          <span className="font-mono text-[13px]">{c.row.original.attribute}</span>
          <span className="text-[12.5px] text-muted-foreground">
            {c.row.original.dimensions} dimensions, {metricWords[c.row.original.metric]}
          </span>
        </span>
      ),
    },
    {
      id: "schema",
      header: "Search schema",
      accessorFn: (r) => r.search.map((s) => s.name).join(" "),
      size: 200,
      min: 130,
      cell: (c) =>
        c.row.original.search.length === 0 ? (
          <span className="text-muted-foreground">–</span>
        ) : (
          <span className="grid gap-1">
            {c.row.original.search.map((s) => (
              <span key={s.name} className="grid">
                <span className="font-mono text-[13px]">{s.name}</span>
                <span className="text-[12.5px] text-muted-foreground">{s.role === "HASH" ? `Partition, ${TYPE_WORDS[s.type]}` : "Inline filter"}</span>
              </span>
            ))}
          </span>
        ),
    },
    { id: "projection", header: "Projection", accessorFn: (r) => r.projection, size: 170, min: 100, meta: { mono: true }, cell: (c) => <span className="font-mono text-[13px]">{projectionWords(c.row.original)}</span> },
    {
      id: "search",
      header: "",
      size: 130,
      enableSorting: false,
      cell: (c) => (
        <Button variant="outline" size="sm" className="bg-card" disabled={c.row.original.status !== "ACTIVE"} onClick={() => onSearch(c.row.original)} data-testid={`vector-search-${c.row.original.name}`}>
          <SearchIcon /> Search
        </Button>
      ),
    },
  ];
}

export function VectorIndexes({ name, vectors }: { name: string; vectors: VectorInfo[] }) {
  const [open, setOpen] = useState<VectorInfo | null>(null);
  return (
    <Card title="Vector indexes" lede="Similarity search over a list-of-numbers attribute, by SearchVectors. The columns are fields of VectorIndexes in DescribeTable." testId="vector-indexes">
      <div className="grid gap-4">
        <DataTable aria-label="Vector indexes" data={vectors} columns={columns(setOpen)} rowId={(r) => r.name} />
        <Said>
          An item is in a vector index when its vector attribute is a list of exactly that many numbers. <b>The search is exact</b>: doze-cloud reads every item of {name} and keeps the nearest K.
        </Said>
      </div>
      {open && <SearchDialog table={name} v={open} onClose={() => setOpen(null)} />}
    </Card>
  );
}

function SearchDialog({ table, v, onClose }: { table: string; v: VectorInfo; onClose: () => void }) {
  const [f, setF] = useState<SearchForm>(blankSearch);
  const search = useOp<{ SearchResults?: SearchResult[] }>(tableTarget(table), "SearchVectors", { keep: true });
  const set = (patch: Partial<SearchForm>) => setF((x) => ({ ...x, ...patch }));
  const input = searchInput(table, v, f);
  const problem = typeof input === "string" ? input : null;
  const results = search.data?.SearchResults ?? [];
  const hashes = v.search.filter((s) => s.role === "HASH");
  return (
    <Dialog open onOpenChange={(o) => !o && onClose()}>
      <DialogContent className="max-h-[90vh] overflow-y-auto sm:max-w-[820px]" data-testid="vector-search-dialog">
        <DialogHeader>
          <DialogTitle className="text-[21px] font-semibold">Search vectors in {v.name}</DialogTitle>
          <DialogDescription>
            {v.dimensions} dimensions on <span className="font-mono">{v.attribute}</span>. {scoreWords(v.metric)}
          </DialogDescription>
        </DialogHeader>
        <form className="grid gap-4" onSubmit={(e) => (e.preventDefault(), typeof input !== "string" && search.mutate(input))}>
          <Field label="Search vector" hint={`A JSON array, or ${v.dimensions} numbers separated by commas.`} error={f.vector.trim() && problem && !problem.startsWith("K ") && !problem.startsWith("Give ") ? problem : undefined}>
            {(id) => <Textarea id={id} value={f.vector} onChange={(e) => set({ vector: e.target.value })} rows={3} spellCheck={false} placeholder={`[${Array.from({ length: Math.min(v.dimensions, 4) }, (_, i) => (i + 1) / 10).join(", ")}${v.dimensions > 4 ? ", …" : ""}]`} className="bg-card font-mono text-[13px]" data-testid="vector-input" />}
          </Field>
          <div className="grid gap-4 sm:grid-cols-[10rem_minmax(0,1fr)]">
            <Field label="K" hint={`1 to ${MOST_K} nearest items.`}>
              {(id) => <Input id={id} inputMode="numeric" value={f.k} onChange={(e) => set({ k: e.target.value })} className="bg-card font-mono" data-testid="vector-k" />}
            </Field>
            {hashes.map((h) => (
              <Field key={h.name} label={<>Partition: <span className="font-mono">{h.name}</span></>} hint={`${TYPE_WORDS[h.type]}. A search reads one partition of the index.`}>
                {(id) => <Input id={id} value={f.hash[h.name] ?? ""} onChange={(e) => set({ hash: { ...f.hash, [h.name]: e.target.value } })} className="bg-card font-mono" autoComplete="off" data-testid={`vector-hash-${h.name}`} />}
              </Field>
            ))}
          </div>
          <div className="flex items-center gap-3">
            <Button type="submit" disabled={problem !== null || search.isPending} data-testid="vector-run">
              <SearchIcon /> {search.isPending ? "Searching…" : "Search"}
            </Button>
            {problem && f.vector.trim() && <span className="text-[13px] text-muted-foreground" data-testid="vector-problem">{problem}</span>}
          </div>
        </form>
        {search.error ? <Refused operation="SearchVectors" error={search.error} testId="vector-refused" /> : null}
        {search.isSuccess && <Results results={results} vector={v.attribute} />}
        <CallPanel request={typeof input === "string" ? null : { service: "dynamodb", operation: "SearchVectors", input }} testId="vector-call" />
      </DialogContent>
    </Dialog>
  );
}

type Row = { rank: number; score: number | undefined; item: NonNullable<SearchResult["Item"]> };

/** The ranked items: the rank and score, then up to four attributes by name, the vector last. */
function Results({ results, vector }: { results: SearchResult[]; vector: string }) {
  if (results.length === 0) return <p className="text-[13.5px] text-muted-foreground" data-testid="vector-none">No item in the index matched.</p>;
  const rows: Row[] = results.map((r, i) => ({ rank: i + 1, score: r.Score, item: r.Item ?? {} }));
  const all = [...new Set(rows.flatMap((r) => Object.keys(r.item)))].sort();
  const names = [...all.filter((n) => n !== vector).slice(0, 3), ...all.filter((n) => n === vector)];
  const cols: DataColumn<Row>[] = [
    { id: "rank", header: "#", accessorFn: (r) => r.rank, size: 56, fit: 48, meta: { numeric: true }, cell: (c) => <span className="font-mono text-[13px] tabular-nums">{c.row.original.rank}</span> },
    { id: "score", header: "Score", accessorFn: (r) => r.score ?? 0, size: 120, fit: 90, meta: { numeric: true }, cell: (c) => <span className="font-mono text-[13px] tabular-nums">{scoreText(c.row.original.score)}</span> },
    ...names.map((n): DataColumn<Row> => ({ id: `a-${n}`, header: n, accessorFn: (r) => cell(r.item[n]), size: 160, min: 90, meta: { mono: true }, cell: (c) => <span className="block truncate font-mono text-[13px]">{cell(c.row.original.item[n])}</span> })),
  ];
  return (
    <div className="grid gap-2" data-testid="vector-results">
      <DataTable aria-label="Nearest items" data={rows} columns={cols} rowId={(r) => String(r.rank)} />
    </div>
  );
}
