// SNS's Text messaging (SMS): the account's place in the SMS sandbox and its origination numbers, then the sandbox's destination phone
// numbers, each with its status and, since no SMS is sent locally, the one-time password AWS would have texted it. A number is chosen
// with its radio; Verify phone number and Delete act on it, as dialogs over this page.
import { useQuery } from "@tanstack/react-query";
import { useNavigate, useSearch } from "@tanstack/react-router";
import { BadgeCheckIcon, MessageSquareTextIcon, PlusIcon, TrashIcon } from "lucide-react";
import { useCallback, useMemo, useState } from "react";
import { ErrorBlock } from "@doze/ui/components/app/alert";
import { Callout } from "@doze/ui/components/app/callout";
import { CopyButton } from "@doze/ui/components/app/copy-button";
import { type DataColumn, DataTable } from "@doze/ui/components/app/data-table";
import { EmptyState } from "@doze/ui/components/app/empty-state";
import { PageHeader } from "@doze/ui/components/app/page-header";
import { RefreshControl } from "@doze/ui/components/app/refresh-control";
import { ResultBanner } from "@doze/ui/components/app/result-banner";
import { StatusDot } from "@doze/ui/components/app/status-dot";
import { Button } from "@doze/ui/components/ui/button";
import { Skeleton } from "@doze/ui/components/ui/skeleton";
import { client } from "../../../api/client";
import { useAbout } from "../../../api/queries";
import { useDelete, useResourceList } from "../../../api/resources";
import type { SmsSandbox } from "../../../api/types/SmsSandbox";
import { useKindOpRead } from "../../../kit";
import { HINT } from "../index-page";
import { Block, RadioRows, radioColumn, Rich, ServiceTabs } from "./parts";
import { AddNumber, DeleteNumber, SANDBOX, VerifyNumber } from "./sms-dialogs";
import { languageName, sandboxRows, sandboxSentence, sandboxWords, type SandboxRow } from "./sms-model";

/** The passwords, read from SNS's doze-only view through the console's API. Keyed under the kind's list, so what makes the list stale
 * (an add, a verify, a delete) makes them stale too. */
function useCodes() {
  return useQuery({ queryKey: ["resources", "list", SANDBOX.service, SANDBOX.kind, "codes"], queryFn: ({ signal }) => client.api<SmsSandbox>("/api/v1/sns/sms-sandbox", {}, signal), retry: false });
}

const RADIO = radioColumn<SandboxRow>((r) => r.number, "phone number");

const COLUMNS: DataColumn<SandboxRow>[] = [
  RADIO,
  { id: "number", header: "Phone number", size: 220, accessorFn: (r) => r.number, meta: { mono: true }, cell: (c) => <span className="font-mono text-[13px] font-medium text-bright">{c.row.original.number}</span> },
  { id: "status", header: "Status", size: 140, accessorFn: (r) => (r.verified ? "Verified" : "Pending"), cell: (c) => (c.row.original.verified ? <StatusDot tone="ok">Verified</StatusDot> : <StatusDot tone="warn">Pending</StatusDot>) },
  {
    id: "code",
    header: "One-time password",
    size: 240,
    enableSorting: false,
    cell: (c) => {
      const r = c.row.original;
      if (r.verified) return <span className="text-[13px] text-muted-foreground">Used</span>;
      if (!r.code) return <span className="text-[13px] text-muted-foreground">Not read yet</span>;
      return (
        <span className="inline-flex items-center gap-1.5" data-testid={`code-${r.number}`}>
          <span className="font-mono text-[14px] font-semibold tracking-[0.12em] text-bright">{r.code}</span>
          <CopyButton text={r.code} what="Password copied" iconOnly variant="ghost" label={`Copy the password for ${r.number}`} />
        </span>
      );
    },
  },
  { id: "language", header: "Message language", accessorFn: (r) => languageName(r.language), cell: (c) => <span className="text-[13.5px]">{languageName(c.row.original.language) || "–"}</span> },
];

/** The account's side of the sandbox: in it or not, and its origination numbers (a local account has none). */
function Account({ region }: { region: string }) {
  const status = useKindOpRead<{ IsInSandbox?: boolean }>(SANDBOX, "GetSMSSandboxAccountStatus", {});
  const origination = useKindOpRead<{ PhoneNumbers?: unknown[] }>(SANDBOX, "ListOriginationNumbers", {});
  const inSandbox = status.data?.IsInSandbox;
  const count = origination.data?.PhoneNumbers?.length;
  const rows: [string, React.ReactNode][] = [
    ["Account status", <span key="s" className="grid gap-1"><StatusDot tone={inSandbox === false ? "ok" : "warn"} data-testid="sms-status">{status.isError ? "Could not be read" : sandboxWords(inSandbox)}</StatusDot><span className="text-[13px] text-muted-foreground">GetSMSSandboxAccountStatus says so, as it does for every new AWS account: on AWS such an account may text only the numbers below once they are verified. doze-cloud sends no SMS to any number.</span></span>],
    ["Origination numbers", <span key="o" className="grid gap-1" data-testid="sms-origination"><span className="font-semibold">{origination.isError ? "Could not be read" : count === undefined ? "Reading…" : count === 0 ? "None" : String(count)}</span><span className="text-[13px] text-muted-foreground">ListOriginationNumbers lists none: a local account has no phone numbers of its own to send from, and none can be bought here.</span></span>],
    ["Region", <span key="r" className="font-mono">{region}</span>],
  ];
  return (
    <section className="rounded-[var(--radius-card)] border bg-card px-6 py-2 lg:px-7" aria-label="Account information" data-testid="sms-account">
      <dl className="grid grid-cols-[minmax(9rem,13rem)_minmax(0,1fr)] [&>div:last-child>*]:border-b-0">
        {rows.map(([l, v]) => (
          <div key={l} className="contents">
            <dt className="border-b py-3.5 pr-4 text-[13.5px] text-muted-foreground">{l}</dt>
            <dd className="min-w-0 border-b py-3.5 text-[13.5px] break-words text-bright">{v}</dd>
          </div>
        ))}
      </dl>
    </section>
  );
}

export function SmsList({ service, kind }: { service: string; kind: string }) {
  const navigate = useNavigate();
  const search = useSearch({ strict: false }) as { gone?: string };
  const [verified, setVerified] = useState<string | null>(null);
  const region = useAbout().data?.region ?? "this Region";
  const list = useResourceList(service, kind);
  const codes = useCodes();
  const del = useDelete(service, kind);
  const [chosen, setChosen] = useState<string | null>(null);
  const [adding, setAdding] = useState(false);
  const [verifying, setVerifying] = useState<string | null>(null);
  const [deleting, setDeleting] = useState(false);
  const { refetch } = list;
  const refresh = useCallback(() => {
    void refetch();
    void codes.refetch();
  }, [refetch, codes]);
  const first = list.data?.pages[0];
  const rows = useMemo(() => sandboxRows(list.data?.pages.flatMap((p) => p.rows) ?? [], codes.data?.numbers), [list.data, codes.data]);
  const pick = rows.find((r) => r.number === chosen) ?? null;
  const verifyRow = rows.find((r) => r.number === verifying) ?? null;
  const land = (to: { gone?: string }) => void navigate({ to: "/resources/$service/$second", params: { service, second: kind }, search: to });
  const add = <Button onClick={() => setAdding(true)} data-testid="sms-add"><PlusIcon /> Add phone number</Button>;
  return (
    <>
      <PageHeader
        title="Text messaging (SMS)"
        crumbs={[{ label: "Resources", to: "/resources" }, ...(first ? [{ label: first.service_title, to: `/resources/${service}` }] : [])]}
        sub="Text messages sent by Amazon SNS, and the SMS sandbox a new account starts in."
        refresh={<RefreshControl updatedAt={list.dataUpdatedAt} fetching={list.isFetching || codes.isFetching} onRefresh={refresh} interval={false} />}
        actions={add}
      />
      <ServiceTabs active="sms-sandbox" />
      {verified && <ResultBanner className="mb-6" title={`${verified} verified.`} returned="VerifySMSSandboxPhoneNumber answered, and the number is Verified." left="On AWS the account may now text it while in the sandbox. Locally nothing is sent either way." onDismiss={() => setVerified(null)} testId="sms-verified-banner" />}
      {search.gone && <ResultBanner className="mb-6" title={`${search.gone} deleted.`} returned="DeleteSMSSandboxPhoneNumber answered, and the number is gone from the list." left="Adding it again gives it a new one-time password." onDismiss={() => land({})} testId="sms-deleted-banner" />}
      <div className="grid gap-10">
        <Block title="Account information" lede="What the account is allowed to text, and from which numbers." testId="sms-account-block">
          <Account region={region} />
        </Block>
        <Block
          title="Sandbox destination phone numbers"
          lede="The numbers the account may text while it is in the SMS sandbox, once each is verified."
          testId="sms-numbers"
          actions={rows.length > 0 && (
            <div className="flex flex-wrap items-center gap-2" data-testid="sms-actions">
              <Button type="button" variant="outline" className="bg-card" disabled={!pick || pick.verified} onClick={() => pick && setVerifying(pick.number)} data-testid="sms-verify"><BadgeCheckIcon /> Verify phone number</Button>
              <Button type="button" variant="outline" className="border-bad/40 bg-card text-bad hover:text-bad" disabled={!pick} onClick={() => setDeleting(true)} data-testid="sms-delete"><TrashIcon /> Delete</Button>
            </div>
          )}
        >
          {list.isError && !first ? (
            <ErrorBlock what="The sandbox phone numbers could not be listed" error={list.error} hint={HINT} onRetry={refresh} retrying={list.isFetching} testId="list-error" />
          ) : !first ? (
            <div className="grid gap-3" data-testid="list-loading"><Skeleton className="h-6 w-96" /><Skeleton className="h-40 rounded-xl" /></div>
          ) : rows.length === 0 ? (
            <div data-testid="list-empty">
              <Rich parts={sandboxSentence(rows, region)} className="mb-6" testId="list-sentence" />
              <EmptyState icon={MessageSquareTextIcon} title="No sandbox phone numbers" action={<Button variant="outline" className="bg-card" onClick={() => setAdding(true)}><PlusIcon /> Add phone number</Button>}>
                Add a number to verify it with its one-time password, as a developer does on AWS before the first test text.
              </EmptyState>
            </div>
          ) : (
            <>
              <Rich parts={sandboxSentence(rows, region)} className="mb-2" testId="list-sentence" />
              <RadioRows value={chosen} onChange={setChosen}>
                <DataTable aria-label="Sandbox destination phone numbers" data={rows} columns={COLUMNS} rowId={(r) => r.number} rowClassName={(r) => (r.number === chosen ? "[&>td]:bg-accent" : undefined)} onRowClick={(r) => setChosen(r.number)} />
              </RadioRows>
              {codes.isError && <p className="text-[13px] text-bad" role="alert" data-testid="codes-error">The one-time passwords could not be read from SNS.</p>}
            </>
          )}
          <Callout tone="note" lead="No SMS is sent." className="mt-2 max-w-[52rem]" testId="sms-note">
            AWS would text each number its one-time password; doze-cloud keeps it instead, and this page reads it. A test reads the same at <span className="font-mono text-[13px] whitespace-nowrap">GET {codes.data?.address ?? "/_doze/sns/DozeSmsSandbox"}</span> on the gateway's port.
          </Callout>
        </Block>
      </div>
      <AddNumber open={adding} onOpenChange={setAdding} onAdded={(n) => { setChosen(n); setVerifying(n); }} />
      <VerifyNumber row={verifyRow} onClose={() => setVerifying(null)} onVerified={(n) => { setVerifying(null); setVerified(n); }} />
      <DeleteNumber row={pick} open={deleting && pick !== null} pending={del.isPending}
        onOpenChange={(o) => { setDeleting(o); if (!o) del.reset(); }} error={del.error}
        onConfirm={() => pick && del.mutate(pick.number, { onSuccess: () => { setDeleting(false); setChosen(null); setVerified(null); land({ gone: pick.number }); } })} />
    </>
  );
}
