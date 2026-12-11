// What a sent message shows wherever it is read (the reader's pane and its own page): its views (HTML in a sandboxed frame, text,
// headers, raw), its attachments, and what became of it (its events, the relay's copy, and the bounce or complaint a real mailbox
// could have answered with).
import { DownloadIcon, ExternalLinkIcon, PaperclipIcon } from "lucide-react";
import { useState } from "react";
import { ErrorBlock } from "@doze/ui/components/app/alert";
import { CodeBlock } from "@doze/ui/components/app/code-block";
import { StatusDot } from "@doze/ui/components/app/status-dot";
import { Button } from "@doze/ui/components/ui/button";
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from "@doze/ui/components/ui/select";
import { Tabs, TabsList, TabsTrigger } from "@doze/ui/components/ui/tabs";
import { cn } from "@doze/ui/lib/utils";
import { Card } from "../iam/parts";
import { attachment, useSimulate } from "./api";
import { eventWords, firstLink, type Message, outcomeOf, recipients, relayWords, sizeWords } from "./model";
import { MailFrame, when } from "./parts";

const VIEWS = [
  { id: "html", label: "HTML" },
  { id: "text", label: "Text" },
  { id: "headers", label: "Headers" },
  { id: "raw", label: "Raw" },
] as const;
type View = (typeof VIEWS)[number]["id"];

/** The message itself: the four views as tabs, and the one chosen. `frame` sizes the HTML's frame. */
export function MessageViews({ m, frame, fit, className }: { m: Message; frame?: string; /** The frame as tall as the message draws. */ fit?: boolean; className?: string }) {
  const [view, setView] = useState<View>(m.message.html ? "html" : "text");
  return (
    <div className={cn("grid gap-4", className)}>
      <Tabs value={view} onValueChange={(v) => setView(v as View)} className="gap-0">
        <TabsList variant="line" className="h-10 w-full justify-start gap-2 rounded-none border-b p-0" aria-label="Views of the message">
          {VIEWS.map((v) => (
            <TabsTrigger key={v.id} value={v.id} disabled={v.id === "html" && !m.message.html} className="h-10 flex-none px-3 text-[14px] after:bottom-[-1px]" data-testid={`view-${v.id}`}>{v.label}</TabsTrigger>
          ))}
        </TabsList>
      </Tabs>
      {view === "html" && <MailFrame id={m.id} html={m.message.html} className={frame} fit={fit} />}
      {view === "text" && <CodeBlock text={m.message.text ?? "(no text part)"} testId="mail-text" />}
      {view === "headers" && <CodeBlock text={m.message.headers.map((h) => `${h.name}: ${h.value}`).join("\n")} testId="mail-headers" />}
      {view === "raw" && <CodeBlock text={m.raw} testId="mail-raw" />}
    </div>
  );
}

/** Where a click on the message's first link goes: a new tab, with no referrer, and the message stays open here. */
export function LinksNote({ m }: { m: Message }) {
  const link = firstLink(m.message.html);
  if (!link) return null;
  const href = link.href.length > 44 ? `${link.href.slice(0, 43)}…` : link.href;
  return (
    <p className="flex items-start gap-2.5 rounded-[var(--radius-field)] border bg-well px-3.5 py-2.5 text-[13px] leading-5 text-muted-foreground" data-testid="links-note">
      <ExternalLinkIcon aria-hidden className="mt-0.5 size-4 shrink-0 text-link" />
      <span>
        <strong className="font-semibold text-bright">Links open in a new tab.</strong> {link.text} goes to <span className="font-mono text-[12.5px] text-foreground" title={link.href}>{href}</span> in a new tab, with no referrer; this message stays open here.
      </span>
    </p>
  );
}

export function Attachments({ m }: { m: Message }) {
  if (m.message.attachments.length === 0) return null;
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
          <li key={a.index} className="flex min-w-0 items-center gap-3 text-[13.5px]">
            <PaperclipIcon aria-hidden className="size-4 shrink-0 text-muted-foreground" />
            <span className="truncate font-mono">{name}</span>
            <span className="shrink-0 text-muted-foreground">{a.contentType ?? "application/octet-stream"}, {sizeWords(a.size)}{a.inline ? ", inline" : ""}</span>
            <Button size="sm" variant="outline" className="ml-auto bg-card" onClick={() => void save(a.index, name)}><DownloadIcon /> Download</Button>
          </li>
        );
      })}
    </ul>
  );
}

/** What became of the message: its events, the relay's copy, and a bounce or complaint made to happen. `flat` is the pane's
 * section (a rule above it); otherwise a card of its own page. */
export function Events({ m, flat = false }: { m: Message; flat?: boolean }) {
  const people = recipients(m);
  const [who, setWho] = useState(people[0] ?? "");
  const simulate = useSimulate(m.id);
  const relay = relayWords(m.relay);
  const act = (what: "bounce" | "complaint", bounceType?: string) => simulate.mutate({ what, recipient: who, bounceType });
  const actions = people.length > 0 && (
    <span className="flex flex-wrap items-center justify-end gap-2">
      <Select value={who} onValueChange={setWho}>
        <SelectTrigger size="sm" className="max-w-48 min-w-0 bg-card font-mono text-[12.5px] [&>[data-slot=select-value]]:truncate" aria-label="Recipient" data-testid="simulate-who"><SelectValue /></SelectTrigger>
        <SelectContent>{people.map((p) => <SelectItem key={p} value={p} className="font-mono text-[13px]">{p}</SelectItem>)}</SelectContent>
      </Select>
      <Button size="sm" variant="outline" className="bg-card" disabled={simulate.isPending} onClick={() => act("bounce", "Permanent")} data-testid="simulate-bounce">Bounce</Button>
      <Button size="sm" variant="outline" className="bg-card" disabled={simulate.isPending} onClick={() => act("complaint")} data-testid="simulate-complaint">Complaint</Button>
    </span>
  );
  const body = (
    <>
      {simulate.isError && <ErrorBlock what="That could not be done" error={simulate.error} />}
      <ol className="grid gap-2.5" data-testid="event-list">
        {m.events.map((e, i) => (
          <li key={`${e.type}-${i}`} className="grid gap-0.5 border-l-2 pl-3.5">
            <span className="flex flex-wrap items-center gap-x-3 gap-y-1 text-[13.5px]">
              <StatusDot tone={outcomeOf(e.type).tone}>{outcomeOf(e.type).word}</StatusDot>
              <span className="font-mono text-[13px]">{e.recipients.join(", ")}</span>
              <span className="text-muted-foreground tabular-nums">{flat ? new Date(e.timestamp).toLocaleTimeString("en-GB", { hour12: false }) : when(e.timestamp)}</span>
            </span>
            {eventWords(e) && <span className="text-[13px] text-muted-foreground">{eventWords(e)}</span>}
            {e.publishedTo.length > 0 && <span className="text-[13px] text-muted-foreground">Published to <span className="font-mono">{e.publishedTo.join(", ")}</span></span>}
          </li>
        ))}
      </ol>
      {relay && <p className="text-[13.5px] text-muted-foreground" data-testid="relay-outcome">{relay}</p>}
    </>
  );
  if (!flat) {
    return (
      <Card title="What became of it" lede="Each event went to the configuration set's destinations and the identity's topics, as SES sends them." testId="events" actions={actions}>
        {body}
      </Card>
    );
  }
  return (
    <section aria-label="What became of it" className="grid gap-3 border-t px-6 py-5" data-testid="events">
      <div className="flex flex-wrap items-center justify-between gap-x-3 gap-y-2">
        <h3 className="shrink-0 text-[14.5px] font-semibold text-bright">What became of it</h3>
        {actions}
      </div>
      {body}
    </section>
  );
}
