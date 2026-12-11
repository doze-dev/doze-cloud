// The reader's right column: the message chosen in the list, as its own page shows it (views.tsx), with its summary folded to
// From, To and Sent, and the way to its own page. A message that arrives never replaces the one open here.
import { Link } from "@tanstack/react-router";
import { ExternalLinkIcon, InboxIcon } from "lucide-react";
import { ErrorBlock } from "@doze/ui/components/app/alert";
import { StatusDot } from "@doze/ui/components/app/status-dot";
import { Button } from "@doze/ui/components/ui/button";
import { Skeleton } from "@doze/ui/components/ui/skeleton";
import { HINT } from "../index-page";
import { useMessage } from "./api";
import { type Message, outcomeOf, pieces, senderOf, sizeWords } from "./model";
import { when } from "./parts";
import { Attachments, Events, LinksNote, MessageViews } from "./views";

/** A text with the search's matches marked. */
export function Marked({ text, q }: { text: string; q?: string }) {
  return (
    <>
      {pieces(text, q).map((p, i) => (i % 2 === 1 ? <mark key={i} className="rounded-[3px] bg-warn/25 px-px text-inherit" data-testid="match">{p}</mark> : p))}
    </>
  );
}

export function Pane({ id, q }: { id: string | undefined; q?: string }) {
  const message = useMessage(id ?? "", { enabled: Boolean(id) });
  if (!id) {
    return (
      <div className="flex min-h-80 flex-col items-center justify-center gap-2 p-8 text-center text-[13.5px] text-muted-foreground" data-testid="pane-none">
        <InboxIcon aria-hidden className="size-5" />
        No message is chosen: pick one from the list.
      </div>
    );
  }
  const m = message.data;
  if (message.isError && !m) {
    const gone = (message.error as { status?: number })?.status === 404;
    return gone ? (
      <p className="p-8 text-[13.5px] text-muted-foreground" data-testid="pane-gone">This message is not kept any more: it was deleted, or newer mail pushed it out.</p>
    ) : (
      <div className="p-6"><ErrorBlock what="The message could not be read" error={message.error} hint={HINT} onRetry={() => void message.refetch()} retrying={message.isFetching} /></div>
    );
  }
  if (!m || m.id !== id) return <div className="grid gap-4 p-6"><Skeleton className="h-8 w-2/3" /><Skeleton className="h-24" /><Skeleton className="h-80" /></div>;
  return <Body key={m.id} m={m} q={q} />;
}

function Body({ m, q }: { m: Message; q?: string }) {
  const o = outcomeOf(m.outcome);
  const sent = [`${when(m.timestamp)} (${m.region})`, m.api, m.template ? `template ${m.template}` : null, sizeWords(m.size)].filter(Boolean).join(" · ");
  const row = (label: string, value: React.ReactNode, mono = true) => (
    <div className="contents">
      <dt className="text-muted-foreground">{label}</dt>
      <dd className={mono ? "min-w-0 font-mono text-[13px] break-words text-bright" : "min-w-0 text-bright"}>{value}</dd>
    </div>
  );
  return (
    <article className="min-w-0" aria-label={m.subject || "(no subject)"} data-testid="pane">
      <header className="grid gap-3 border-b px-6 pt-5 pb-5">
        <div className="flex items-start justify-between gap-4">
          <h2 className="min-w-0 text-[19px] leading-7 font-semibold tracking-[-0.01em] break-words text-bright" data-testid="pane-subject">
            {m.subject ? <Marked text={m.subject} q={q} /> : <span className="text-muted-foreground">(no subject)</span>}
          </h2>
          <StatusDot tone={o.tone} className="mt-1.5" data-testid="pane-outcome">{o.word}</StatusDot>
        </div>
        <dl className="grid grid-cols-[3.5rem_minmax(0,1fr)] gap-x-3 gap-y-1.5 text-[13.5px]">
          {row("From", senderOf(m))}
          {row("To", m.to.join(", ") || "–")}
          {m.cc.length > 0 && row("Cc", m.cc.join(", "))}
          {m.bcc.length > 0 && row("Bcc", m.bcc.join(", "))}
          {row("Sent", sent, false)}
        </dl>
        <div>
          <Button asChild variant="outline" size="sm" className="bg-card">
            <Link to="/resources/$service/$kind/$name" params={{ service: "ses", kind: "sent", name: m.id }} data-testid="open-own-page">
              <ExternalLinkIcon /> Open on its own page
            </Link>
          </Button>
        </div>
      </header>
      <div className="grid gap-4 px-6 pt-1 pb-6">
        <MessageViews m={m} fit />
        <LinksNote m={m} />
        <Attachments m={m} />
      </div>
      <Events m={m} flat />
    </article>
  );
}
