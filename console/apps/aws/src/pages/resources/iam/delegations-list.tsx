// IAM's delegation requests: the requests someone in this account has taken, each with its state, and the way to a request that nobody
// has taken yet (ListDelegationRequests leaves those out: a new request is reached by the link its provider sends).
import { useNavigate } from "@tanstack/react-router";
import { HandshakeIcon } from "lucide-react";
import { useState } from "react";
import { type DataColumn, DataTable } from "@doze/ui/components/app/data-table";
import { EmptyState } from "@doze/ui/components/app/empty-state";
import { PageHeader } from "@doze/ui/components/app/page-header";
import { RefreshControl } from "@doze/ui/components/app/refresh-control";
import { StatusDot } from "@doze/ui/components/app/status-dot";
import { Button } from "@doze/ui/components/ui/button";
import { Input } from "@doze/ui/components/ui/input";
import { dateTimeUtc } from "@doze/ui/lib/format";
import { DELEGATIONS, useRead, useRefresh } from "./api";
import { type Delegation, delegationsSentence, requestIdOf, stateLabel, stateTone } from "./delegation-model";
import { ListError, ListLoading, SearchBox } from "./list-parts";
import { KINDS, listCrumbs, Say, To } from "./parts";

type Listed = { DelegationRequests: Delegation[]; isTruncated?: boolean };

const DOT = { good: "ok", warn: "warn", bad: "bad", info: "info", neutral: "idle" } as const;

/** A request's state as a word with a dot of its tone. */
export function StateDot({ state, testId }: { state: string; testId?: string }) {
  return <StatusDot tone={DOT[stateTone(state)]} data-testid={testId} data-state={state}>{stateLabel(state)}</StatusDot>;
}

export function DelegationsList() {
  const navigate = useNavigate();
  const refreshAll = useRefresh();
  const list = useRead<Listed>(DELEGATIONS, "ListDelegationRequests", { MaxItems: 1000 });
  const [typed, setTyped] = useState("");
  const all = list.data?.DelegationRequests ?? [];
  const t = typed.trim().toLowerCase();
  const rows = all.filter((r) => !t || [r.DelegationRequestId, r.Description ?? "", r.RequestorId ?? "", stateLabel(r.State)].some((x) => x.toLowerCase().includes(t)));
  const refresh = () => {
    void list.refetch();
    refreshAll();
  };
  // At 1024 px every column gives up width down to its min and Description, which takes the rest, keeps 160: the table fits its box and
  // never scrolls sideways. A cut cell has its whole value in its tooltip.
  const columns: DataColumn<Delegation>[] = [
    { id: "id", header: "Request ID", size: 330, min: 170, accessorFn: (r) => r.DelegationRequestId, cell: (c) => <To kind="delegation-requests" name={c.row.original.DelegationRequestId} /> },
    { id: "state", header: "State", size: 170, min: 150, accessorFn: (r) => stateLabel(r.State), cell: (c) => <StateDot state={c.row.original.State} /> },
    { id: "requestor", header: "Requestor", size: 150, min: 125, accessorFn: (r) => r.RequestorId ?? "", cell: (c) => <span className="font-mono text-[13px]">{c.row.original.RequestorId ?? "–"}</span> },
    { id: "description", header: "Description", min: 160, accessorFn: (r) => r.Description ?? "" },
    { id: "created", header: "Created", size: 190, min: 160, accessorFn: (r) => r.CreateDate ?? 0, cell: (c) => (c.row.original.CreateDate ? dateTimeUtc(c.row.original.CreateDate * 1000) : "–") },
  ];
  return (
    <>
      <PageHeader
        title="Delegation requests"
        crumbs={listCrumbs(KINDS["delegation-requests"])}
        sub="Temporary access a product provider asks of this account. Someone here takes a request, accepts or rejects it, and sends the token the provider trades for credentials."
        refresh={<RefreshControl updatedAt={list.dataUpdatedAt} fetching={list.isFetching} onRefresh={refresh} interval={false} />}
      />
      <OpenById onOpen={(id) => void navigate({ to: "/resources/$service/$kind/$name", params: { service: "iam", kind: "delegation-requests", name: id } })} />
      {list.isError && !list.data ? (
        <ListError what="The delegation requests could not be listed" error={list.error} retry={refresh} retrying={list.isFetching} />
      ) : !list.data ? (
        <ListLoading />
      ) : all.length === 0 ? (
        <div data-testid="list-empty">
          <EmptyState icon={HandshakeIcon} title="No delegation requests owned here">
            ListDelegationRequests lists only the requests someone in this account has taken. A new request is Unassigned: open it from the link its provider sends you, or paste that link or the request ID above.
          </EmptyState>
        </div>
      ) : (
        <>
          <Say text={delegationsSentence(all)} bold={[/^\d+ delegation requests?/, /\b\d+ waits?\b/]} className="mb-6" testId="list-sentence" />
          <div className="mb-3"><SearchBox value={typed} onChange={setTyped} noun="requests" /></div>
          <DataTable aria-label="Delegation requests" data={rows} columns={columns} rowId={(r) => r.DelegationRequestId} maxHeight={680} empty={`No request matches “${typed}”.`} />
          <p className="mt-4 text-right text-[13px] text-muted-foreground" data-testid="page-line">{list.data.isTruncated ? `The first ${all.length} requests; IAM holds more.` : `${all.length} ${all.length === 1 ? "request" : "requests"}. Unassigned requests are not listed until someone takes them.`}</p>
        </>
      )}
    </>
  );
}

/** The field that opens a request by its ID or its link: the way to one nobody has taken. */
function OpenById({ onOpen }: { onOpen: (id: string) => void }) {
  const [text, setText] = useState("");
  const [tried, setTried] = useState(false);
  const id = requestIdOf(text);
  return (
    <form
      className="mb-8 grid max-w-[46rem] gap-1.5"
      onSubmit={(e) => {
        e.preventDefault();
        setTried(true);
        if (id) onOpen(id);
      }}
      data-testid="open-request"
    >
      <label htmlFor="open-request-id" className="text-[13.5px] font-medium text-bright">Open a request by its ID or link</label>
      <div className="flex gap-2">
        <Input id="open-request-id" value={text} onChange={(e) => setText(e.target.value)} placeholder="dr-… or the ConsoleDeepLink" autoComplete="off" spellCheck={false} className="bg-card font-mono" data-testid="open-request-input" />
        <Button type="submit" variant="outline" className="bg-card" data-testid="open-request-go">Open</Button>
      </div>
      <p className={tried && !id ? "text-[13px] text-bad" : "text-[13px] text-muted-foreground"}>
        {tried && !id ? "That is not a request ID (dr-…) or a request's link." : "CreateDelegationRequest answers a ConsoleDeepLink; opened in a browser, it comes to the request's page here."}
      </p>
    </form>
  );
}
