// One sent message (`/resources/ses/sent/<id>`, the address doze-aws logs for each send): who it went to, what became of it
// (its events, and the relay's copy), the message itself (HTML in a sandboxed frame, text, headers, raw) and its attachments,
// and the bounce or complaint a real mailbox could have answered with.
import { useNavigate } from "@tanstack/react-router";
import { DownloadIcon, InboxIcon } from "lucide-react";
import { useState } from "react";
import { ErrorBlock } from "@doze/ui/components/app/alert";
import { CodeBlock } from "@doze/ui/components/app/code-block";
import { EmptyState } from "@doze/ui/components/app/empty-state";
import { PageHeader } from "@doze/ui/components/app/page-header";
import { StatusDot } from "@doze/ui/components/app/status-dot";
import { Button } from "@doze/ui/components/ui/button";
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from "@doze/ui/components/ui/select";
import { Skeleton } from "@doze/ui/components/ui/skeleton";
import { Tabs, TabsList, TabsTrigger } from "@doze/ui/components/ui/tabs";
import { useServiceCrumbs } from "../../../kit";
import type { OwnProps } from "../deep/registry";
import { HINT } from "../index-page";
import { Card, Summary } from "../iam/parts";
import { attachment, useMessage, useSimulate } from "./api";
import { eventWords, type Message, outcomeOf, recipients, relayWords, sizeWords } from "./model";
import { MailFrame, when } from "./parts";

const VIEWS = [
  { id: "html", label: "HTML" },
  { id: "text", label: "Text" },
  { id: "headers", label: "Headers" },
  { id: "raw", label: "Raw" },
] as const;

export function MessagePage({ name }: OwnProps) {
  const id = name ?? "";
  const message = useMessage(id);
  const crumbs = [...useServiceCrumbs("ses"), { label: "Sent mail", to: "/resources/ses" }];
  const m = message.data;
  return (
    <>
      <PageHeader title={m ? m.subject || "(no subject)" : "Message"} crumbs={crumbs} titleExtra={m && <StatusDot tone={outcomeOf(m.outcome).tone}>{outcomeOf(m.outcome).word}</StatusDot>} sub={<span className="font-mono text-[13px]">{id}</span>} />
      {message.isError && !m ? (
        <EmptyStateOr error={message.error} retry={() => void message.refetch()} fetching={message.isFetching} />
      ) : !m ? (
        <Skeleton className="h-96 rounded-[var(--radius-card)]" />
      ) : (
        <Body m={m} />
      )}
    </>
  );
}

function EmptyStateOr({ error, retry, fetching }: { error: unknown; retry: () => void; fetching: boolean }) {
  const gone = (error as { status?: number })?.status === 404;
  if (gone) {
    return (
      <EmptyState icon={InboxIcon} title="Not kept">
        This message is not kept any more: it was deleted, or newer mail pushed it out (the newest 1,000 messages or 50 MB are kept).
      </EmptyState>
    );
  }
  return <ErrorBlock what="The message could not be read" error={error as Error} hint={HINT} onRetry={retry} retrying={fetching} />;
}

function Body({ m }: { m: Message }) {
  const [view, setView] = useState<(typeof VIEWS)[number]["id"]>(m.message.html ? "html" : "text");
  const list = (xs: string[]) => (xs.length ? <span className="font-mono text-[13px]">{xs.join(", ")}</span> : <span className="text-muted-foreground">–</span>);
  const tags = Object.entries(m.tags);
  return (
    <div className="grid gap-2">
      <Summary
        columns={2}
        facts={[
          { label: "From", value: list([m.from ?? m.source]) },
          { label: "To", value: list(m.to) },
          { label: "Cc", value: list(m.cc) },
          { label: "Bcc", value: list(m.bcc) },
          { label: "Reply to", value: list(m.replyTo) },
          { label: "Sent", value: `${when(m.timestamp)} (${m.region})` },
          { label: "Call", value: <span className="font-mono text-[13px]">{m.api}</span> },
          { label: "Template", value: m.template ? <span className="font-mono text-[13px]">{m.template}</span> : <span className="text-muted-foreground">–</span> },
          { label: "Configuration set", value: m.configurationSet ? <span className="font-mono text-[13px]">{m.configurationSet}</span> : <span className="text-muted-foreground">–</span> },
          { label: "Tags", value: tags.length ? <span className="font-mono text-[13px]">{tags.map(([k, v]) => `${k}=${v}`).join(", ")}</span> : <span className="text-muted-foreground">–</span> },
          { label: "Size", value: sizeWords(m.size) },
        ]}
      />
      <Card title="The message" testId="message-card">
        <Tabs value={view} onValueChange={(v) => setView(v as typeof view)} className="gap-0">
          <TabsList variant="line" className="h-10 w-full justify-start gap-2 rounded-none border-b p-0" aria-label="Views of the message">
            {VIEWS.map((v) => (
              <TabsTrigger key={v.id} value={v.id} disabled={v.id === "html" && !m.message.html} className="h-10 flex-none px-3 text-[14px] after:bottom-[-1px]" data-testid={`view-${v.id}`}>{v.label}</TabsTrigger>
            ))}
          </TabsList>
        </Tabs>
        {view === "html" && <MailFrame id={m.id} html={m.message.html} />}
        {view === "text" && <CodeBlock text={m.message.text ?? "(no text part)"} testId="mail-text" />}
        {view === "headers" && <CodeBlock text={m.message.headers.map((h) => `${h.name}: ${h.value}`).join("\n")} testId="mail-headers" />}
        {view === "raw" && <CodeBlock text={m.raw} testId="mail-raw" />}
        {m.message.attachments.length > 0 && <Attachments m={m} />}
      </Card>
      <Events m={m} />
    </div>
  );
}

function Attachments({ m }: { m: Message }) {
  const save = async (index: number, name: string) => {
    const url = URL.createObjectURL(await attachment(m.id, index));
    const a = document.createElement("a");
    a.href = url;
    a.download = name;
    a.click();
    setTimeout(() => URL.revokeObjectURL(url), 1000);
  };
  return (
    <ul className="grid gap-2" aria-label="Attachments" data-testid="attachments">
      {m.message.attachments.map((a) => {
        const name = a.filename ?? `attachment-${a.index}`;
        return (
          <li key={a.index} className="flex items-center gap-3 text-[13.5px]">
            <span className="font-mono">{name}</span>
            <span className="text-muted-foreground">{a.contentType ?? "application/octet-stream"}, {sizeWords(a.size)}{a.inline ? ", inline" : ""}</span>
            <Button size="sm" variant="outline" className="ml-auto bg-card" onClick={() => void save(a.index, name)}><DownloadIcon /> Download</Button>
          </li>
        );
      })}
    </ul>
  );
}

function Events({ m }: { m: Message }) {
  const people = recipients(m);
  const [who, setWho] = useState(people[0] ?? "");
  const simulate = useSimulate(m.id);
  const navigate = useNavigate();
  const relay = relayWords(m.relay);
  const act = (what: "bounce" | "complaint", bounceType?: string) => simulate.mutate({ what, recipient: who, bounceType }, { onSuccess: () => void navigate({ to: ".", replace: true }) });
  return (
    <Card
      title="What became of it"
      lede="Each event went to the configuration set's destinations and the identity's topics, as SES sends them."
      testId="events"
      actions={
        people.length > 0 && (
          <span className="flex flex-wrap items-center gap-2">
            <Select value={who} onValueChange={setWho}>
              <SelectTrigger size="sm" className="bg-card font-mono text-[13px]" aria-label="Recipient" data-testid="simulate-who"><SelectValue /></SelectTrigger>
              <SelectContent>{people.map((p) => <SelectItem key={p} value={p} className="font-mono text-[13px]">{p}</SelectItem>)}</SelectContent>
            </Select>
            <Button size="sm" variant="outline" className="bg-card" disabled={simulate.isPending} onClick={() => act("bounce", "Permanent")} data-testid="simulate-bounce">Bounce</Button>
            <Button size="sm" variant="outline" className="bg-card" disabled={simulate.isPending} onClick={() => act("complaint")} data-testid="simulate-complaint">Complaint</Button>
          </span>
        )
      }
    >
      {simulate.isError && <ErrorBlock what="That could not be done" error={simulate.error} />}
      <ol className="grid gap-3" data-testid="event-list">
        {m.events.map((e, i) => (
          <li key={`${e.type}-${i}`} className="grid gap-0.5 border-l-2 pl-3.5">
            <span className="flex flex-wrap items-center gap-3 text-[13.5px]">
              <StatusDot tone={outcomeOf(e.type).tone}>{e.type}</StatusDot>
              <span className="font-mono text-[13px]">{e.recipients.join(", ")}</span>
              <span className="text-muted-foreground tabular-nums">{when(e.timestamp)}</span>
            </span>
            {eventWords(e) && <span className="text-[13px] text-muted-foreground">{eventWords(e)}</span>}
            {e.publishedTo.length > 0 && <span className="text-[13px] text-muted-foreground">Published to <span className="font-mono">{e.publishedTo.join(", ")}</span></span>}
          </li>
        ))}
      </ol>
      {relay && <p className="text-[13.5px]" data-testid="relay-outcome">{relay}</p>}
    </Card>
  );
}
