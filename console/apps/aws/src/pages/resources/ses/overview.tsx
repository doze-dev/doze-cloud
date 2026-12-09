// SES's own page (`/resources/ses`): the mail the app sent, newest first, read again every few seconds, with filters and a way to
// clear it; the account (sending, sandbox, quota, suppression) under its own tab; and the ways to the identities, templates,
// configuration sets and suppression list.
import { Link, useNavigate, useSearch } from "@tanstack/react-router";
import { FileTextIcon, InboxIcon, MailIcon, SettingsIcon, ShieldOffIcon, Trash2Icon } from "lucide-react";
import { useState } from "react";
import { ErrorBlock } from "@doze/ui/components/app/alert";
import { type DataColumn, DataTable } from "@doze/ui/components/app/data-table";
import { EmptyState } from "@doze/ui/components/app/empty-state";
import { PageHeader } from "@doze/ui/components/app/page-header";
import { StatStrip } from "@doze/ui/components/app/stat";
import { StatusDot } from "@doze/ui/components/app/status-dot";
import { Button } from "@doze/ui/components/ui/button";
import { Input } from "@doze/ui/components/ui/input";
import { Skeleton } from "@doze/ui/components/ui/skeleton";
import { Tabs, TabsList, TabsTrigger } from "@doze/ui/components/ui/tabs";
import { useServiceCrumbs } from "../../../kit";
import { HINT } from "../index-page";
import { AccountTab } from "./account";
import { useForgetSent, useSent, useSettings } from "./api";
import { type Filter, outcomeOf, recipients, type Sent } from "./model";
import { when } from "./parts";

const KINDS = [
  { id: "identities", label: "Identities", icon: MailIcon, words: "who may send" },
  { id: "templates", label: "Templates", icon: FileTextIcon, words: "messages with placeholders" },
  { id: "configuration-sets", label: "Configuration sets", icon: SettingsIcon, words: "where events go" },
  { id: "suppressed", label: "Suppression list", icon: ShieldOffIcon, words: "addresses not sent to" },
] as const;

export function Overview() {
  const search = useSearch({ strict: false }) as { tab?: string };
  const navigate = useNavigate();
  const tab = search.tab === "account" ? "account" : "sent";
  const go = (t: string) => void navigate({ to: "/resources/$service", params: { service: "ses" }, search: (t === "sent" ? {} : { tab: t }) as never });
  return (
    <>
      <PageHeader title="SES" crumbs={useServiceCrumbs("ses")} sub="Email your app sends, kept here to read: nothing is delivered unless you set up the relay." />
      <nav className="mb-8 grid gap-3 sm:grid-cols-2 xl:grid-cols-4" aria-label="SES resources">
        {KINDS.map((k) => (
          <Link key={k.id} to="/resources/$service/$second" params={{ service: "ses", second: k.id }} search={{}} className="grid gap-1 rounded-xl border bg-card p-4 outline-none hover:bg-accent focus-visible:ring-[3px] focus-visible:ring-ring/50" data-testid={`ses-${k.id}`}>
            <span className="flex items-center gap-2 text-[14.5px] font-medium text-bright"><k.icon aria-hidden className="size-4 text-muted-foreground" />{k.label}</span>
            <span className="text-[13px] text-muted-foreground">{k.words}</span>
          </Link>
        ))}
      </nav>
      <Tabs value={tab} onValueChange={go} className="mb-6 gap-0">
        <TabsList variant="line" className="h-11 w-full justify-start gap-2 rounded-none border-b p-0" aria-label="SES">
          <TabsTrigger value="sent" className="h-11 flex-none px-3 text-[14px] after:bottom-[-1px]" data-testid="tab-sent">Sent mail</TabsTrigger>
          <TabsTrigger value="account" className="h-11 flex-none px-3 text-[14px] after:bottom-[-1px]" data-testid="tab-account">Account</TabsTrigger>
        </TabsList>
      </Tabs>
      {tab === "sent" ? <SentMail /> : <AccountTab />}
    </>
  );
}

function SentMail() {
  const [filter, setFilter] = useState<Filter>({});
  const sent = useSent(filter);
  const settings = useSettings();
  const forget = useForgetSent();
  const [sure, setSure] = useState(false);
  const rows = sent.data?.messages ?? [];
  const filtered = Boolean(filter.to?.trim() || filter.from?.trim() || filter.subject?.trim());
  const s = settings.data;
  const columns: DataColumn<Sent>[] = [
    { id: "when", header: "Sent", size: 150, cell: (c) => <span className="tabular-nums text-muted-foreground">{when(c.row.original.timestamp)}</span> },
    {
      id: "subject",
      header: "Subject",
      min: 220,
      cell: (c) => (
        <Link to="/resources/$service/$kind/$name" params={{ service: "ses", kind: "sent", name: c.row.original.id }} className="font-medium text-link hover:underline" data-testid="sent-link">
          {c.row.original.subject || <span className="text-muted-foreground">(no subject)</span>}
        </Link>
      ),
    },
    { id: "from", header: "From", size: 220, min: 140, meta: { mono: true }, cell: (c) => <span className="font-mono text-[13px]">{c.row.original.from ?? c.row.original.source}</span> },
    { id: "to", header: "To", size: 240, min: 140, meta: { mono: true }, cell: (c) => <span className="font-mono text-[13px]">{recipients(c.row.original).join(", ")}</span> },
    {
      id: "outcome",
      header: "Outcome",
      size: 150,
      cell: (c) => {
        const o = outcomeOf(c.row.original.outcome);
        return <StatusDot tone={o.tone}>{o.word}</StatusDot>;
      },
    },
  ];
  return (
    <section aria-label="Sent mail" className="grid gap-5">
      {s && (
        <StatStrip
          dense
          stats={[
            { label: "Kept", value: String(s.kept), unit: `of ${s.maxMessages.toLocaleString("en-GB")}`, ch: 6 },
            { label: "Sandbox", value: s.sandbox ? "On" : "Off", unit: s.sandbox ? "verified recipients, 200 a day" : "any recipient", ch: 3 },
            { label: "Relay", value: s.relay ? "On" : "Off", unit: s.relay ? `${s.relay.host}:${s.relay.port}` : "nothing leaves this machine", ch: 3 },
          ]}
        />
      )}
      <div className="flex flex-wrap items-end gap-3">
        {(["to", "from", "subject"] as const).map((k) => (
          <label key={k} className="grid gap-1.5 text-[13px] text-muted-foreground">
            {k === "to" ? "To" : k === "from" ? "From" : "Subject contains"}
            <Input className="h-9 w-56 bg-card" value={filter[k] ?? ""} placeholder={k === "subject" ? "verify" : "*@example.com"} onChange={(e) => setFilter({ ...filter, [k]: e.target.value })} data-testid={`filter-${k}`} />
          </label>
        ))}
        <div className="ml-auto flex items-center gap-2">
          {sure ? (
            <>
              <span className="text-[13px] text-muted-foreground">{filtered ? "Delete the messages shown?" : "Delete every kept message?"}</span>
              <Button variant="destructive" size="sm" disabled={forget.isPending} onClick={() => forget.mutate(filter, { onSettled: () => setSure(false) })} data-testid="forget-confirm">Delete</Button>
              <Button variant="outline" size="sm" className="bg-card" onClick={() => setSure(false)}>Cancel</Button>
            </>
          ) : (
            <Button variant="outline" size="sm" className="bg-card" disabled={rows.length === 0} onClick={() => setSure(true)} data-testid="forget">
              <Trash2Icon /> {filtered ? "Delete these" : "Delete all"}
            </Button>
          )}
        </div>
      </div>
      {sent.isError && !sent.data ? (
        <ErrorBlock what="The sent mail could not be read" error={sent.error} hint={HINT} onRetry={() => void sent.refetch()} retrying={sent.isFetching} />
      ) : !sent.data ? (
        <Skeleton className="h-64 rounded-[var(--radius-card)]" />
      ) : rows.length === 0 ? (
        <EmptyState icon={InboxIcon} title={filtered ? "No message matches" : "Nothing sent yet"}>
          {filtered ? "No kept message matches these filters." : "Mail your app sends through SES shows here as it is sent. Try aws sesv2 send-email."}
        </EmptyState>
      ) : (
        <DataTable aria-label="Sent mail" data={rows} columns={columns} rowId={(r) => r.id} maxHeight={680} />
      )}
    </section>
  );
}
