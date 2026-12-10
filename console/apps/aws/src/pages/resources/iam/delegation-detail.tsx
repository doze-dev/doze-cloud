// A delegation request's page: IAM's summary of it, where it stands in its steps and what comes next, who asks and who owns and
// approves it, the permissions it asks for, and the messages it carries. The owner's actions are buttons in the header, each a dialog
// over the page (delegation-action.tsx).
import { useState } from "react";
import { type DataColumn, DataTable } from "@doze/ui/components/app/data-table";
import { CopyButton } from "@doze/ui/components/app/copy-button";
import { RefreshControl } from "@doze/ui/components/app/refresh-control";
import { Stepper } from "@doze/ui/components/app/stepper";
import { Button } from "@doze/ui/components/ui/button";
import { Skeleton } from "@doze/ui/components/ui/skeleton";
import { useUrlParam } from "@doze/ui/hooks/use-url-param";
import { cn } from "@doze/ui/lib/utils";
import { useAbout } from "../../../api/queries";
import type { ResourceDetail } from "../../../api/types/ResourceDetail";
import { RecentCalls, ResourcePage } from "../../../kit";
import { DELEGATIONS, useRead } from "./api";
import { DelegationAction } from "./delegation-action";
import { type Action, actionsFor, type Delegation, delegationArn, nextWords, type PolicyParameter, stateLabel, stateTone, stepsOf, utc } from "./delegation-model";
import { Entity } from "./entity";
import { sessionWords } from "./model";
import { Breakable, Card, Note, Say, Summary } from "./parts";

export function DelegationDetail({ name }: { service: string; kind: string; name: string }) {
  return <Entity kind="delegation-requests" name={name} render={(d, t) => <DelegationView d={d} {...t} />} />;
}

const none = <span className="text-muted-foreground">None</span>;
const arnOr = (v: string | null | undefined, empty: React.ReactNode = none) => (v ? <Breakable text={v} /> : empty);

function DelegationView({ d, updatedAt, fetching, refresh }: { d: ResourceDetail; updatedAt: number; fetching: boolean; refresh: () => void }) {
  const id = d.name;
  const account = useAbout().data?.account ?? "";
  const [tab, setTab] = useUrlParam("tab");
  const [doing, setDoing] = useState<Action | null>(null);
  const read = useRead<{ DelegationRequest: Delegation }>(DELEGATIONS, "GetDelegationRequest", { DelegationRequestId: id });
  const summary = useRead<{ SummaryContent?: string }>(DELEGATIONS, "GetHumanReadableSummary", { EntityArn: delegationArn(account, id) }, account !== "");
  const r = read.data?.DelegationRequest;
  const state = r?.State ?? "";
  const actions = actionsFor(state);
  const shown = { ...d, sentence: null, wired: [], verbs: [], badges: r ? [{ text: stateLabel(state), tone: stateTone(state) }] : [] };
  const again = () => {
    refresh();
    void read.refetch();
    void summary.refetch();
  };
  const params = r?.Permissions?.Parameters ?? [];
  const paramColumns: DataColumn<PolicyParameter>[] = [
    { id: "name", header: "Parameter", size: 240, accessorFn: (p) => p.Name ?? "", cell: (c) => <span className="font-mono text-[13px] text-bright">{c.row.original.Name}</span> },
    { id: "values", header: "Values", size: 420, accessorFn: (p) => (p.Values ?? []).join(", "), cell: (c) => <span className="grid gap-0.5">{(c.row.original.Values ?? []).map((v) => <Breakable key={v} text={v} />)}</span> },
    { id: "type", header: "Type", accessorFn: (p) => p.Type ?? "", cell: (c) => c.row.original.Type ?? "–" },
  ];
  const tabs = [
    {
      id: "permissions",
      label: "Permissions",
      render: () => (
        <Card title="Permissions asked for" lede="The policy template the provider registered, filled with the parameters of this request." testId="permissions-card">
          <div className="grid gap-1 text-[13.5px]" data-testid="fact-template"><span className="text-muted-foreground">Policy template</span><span className="text-bright">{arnOr(r?.Permissions?.PolicyTemplateArn)}</span></div>
          {params.length > 0 ? <DataTable aria-label="Template parameters" data={params} columns={paramColumns} rowId={(p) => p.Name ?? ""} maxHeight={320} /> : <p className="text-[13.5px] text-muted-foreground" data-testid="no-parameters">The request gives the template no parameters.</p>}
          <Note testId="permissions-note">Locally no partner is onboarded and no template is registered: <b>the template is kept, not resolved</b>. The credentials the provider gets act with every permission of the approver.</Note>
        </Card>
      ),
    },
    {
      id: "messages",
      label: "Messages",
      render: () => (
        <Summary title="Messages" facts={[
          { label: "Description", value: r?.Description ?? none, testId: "fact-description" },
          { label: "Request message", value: r?.RequestMessage ?? none, testId: "fact-message" },
          { label: "Notes", value: r?.Notes ?? none, testId: "fact-notes" },
          { label: "Rejection reason", value: r?.RejectionReason ?? none, testId: "fact-rejection" },
        ]} />
      ),
    },
  ];
  return (
    <>
      <ResourcePage
        detail={shown}
        title={r?.Description?.trim() || "Delegation request"}
        mono={false}
        meta={<HeadingMeta id={d.name} asked={r?.CreateDate ? `Asked by account ${r.RequestorId ?? "unknown"} on ${utc(r.CreateDate)}.` : undefined} />}
        refresh={<RefreshControl updatedAt={updatedAt} fetching={fetching} onRefresh={again} interval={false} />}
        after={actions.map((a, i) => (
          <Button key={a.id} type="button" variant={i === 0 ? "default" : "outline"} className={cn(i > 0 && "bg-card", a.danger && "border-bad/40 text-bad hover:bg-bad/10 hover:text-bad")} onClick={() => setDoing(a)} data-testid={`act-${a.id}`}>
            {a.label}
          </Button>
        ))}
        overview={
          !r ? <Skeleton className="h-64 rounded-[var(--radius-card)]" /> : (
            <div className="grid gap-8">
              {summary.data?.SummaryContent ? <Say text={summary.data.SummaryContent} names={[r.RequestorId ?? "", r.Permissions?.PolicyTemplateArn ?? ""].filter(Boolean)} testId="detail-summary" /> : <Skeleton className="h-6 w-2/3" />}
              <Card title="Where it stands" lede={nextWords(r)} testId="state-card">
                <div data-testid="detail-state" data-state={state}><Stepper steps={stepsOf(r).steps} current={stepsOf(r).current} className="overflow-x-auto pb-1" /></div>
              </Card>
              <Summary columns={2} className="mb-0" facts={[
                { label: "Request ID", value: <IdValue id={r.DelegationRequestId} />, testId: "fact-id" },
                { label: "Requestor", value: <span className="font-mono">{r.RequestorId ?? "–"}</span>, testId: "fact-requestor" },
                { label: "Owner account", value: r.OwnerAccountId ? <span className="font-mono">{r.OwnerAccountId}</span> : <span className="text-muted-foreground">Any account that takes it</span>, testId: "fact-owner-account" },
                { label: "Owner", value: arnOr(r.OwnerId, <span className="text-muted-foreground">Nobody yet</span>), testId: "fact-owner" },
                { label: "Approver", value: arnOr(r.ApproverId, <span className="text-muted-foreground">Nobody yet</span>), testId: "fact-approver" },
                { label: "Session", value: sessionWords(r.SessionDuration ?? 3600), testId: "fact-session" },
                { label: "Created", value: r.CreateDate ? utc(r.CreateDate) : "–", testId: "fact-created" },
                { label: "Last change", value: r.UpdatedTime ? utc(r.UpdatedTime) : "–", testId: "fact-updated" },
                { label: state === "EXPIRED" ? "Expired" : "Expires", value: r.ExpirationTime ? utc(r.ExpirationTime) : "–", testId: "fact-expires" },
                { label: "Token sent by", value: r.OnlySendByOwner ? "The owner only" : "Anyone in the account", testId: "fact-sender" },
                { label: "Redirect URL", value: arnOr(r.RedirectUrl), testId: "fact-redirect" },
              ]} />
            </div>
          )
        }
        tabs={r ? tabs : []}
        tab={tab ?? "permissions"}
        onTab={(t) => setTab(t === "permissions" ? undefined : t)}
        details={false}
        testId="delegation-page"
      />
      <div className="mt-12"><RecentCalls calls={d.calls} noun="request" title="Recent calls" /></div>
      {r && <DelegationAction action={doing} d={r} onOpenChange={(o) => !o && setDoing(null)} />}
    </>
  );
}

/** Under the request's description: its ID, whole and copyable (it never wraps mid-ID; a narrow page cuts it with the whole in a
 * tooltip), then who asked and when. */
function HeadingMeta({ id, asked }: { id: string; asked?: string }) {
  return (
    <span className="grid gap-1">
      <IdValue id={id} testId="detail-id" />
      {asked && <span>{asked}</span>}
    </span>
  );
}

/** A request ID on one line: cut with an ellipsis when there is no room, the whole of it in the tooltip and the copy button. */
function IdValue({ id, testId }: { id: string; testId?: string }) {
  return (
    <span className="flex min-w-0 items-center gap-1.5">
      <span className="min-w-0 truncate font-mono" title={id} data-testid={testId}>{id}</span>
      <CopyButton text={id} what="Request ID" iconOnly variant="ghost" size="icon-sm" className="shrink-0" />
    </span>
  );
}
