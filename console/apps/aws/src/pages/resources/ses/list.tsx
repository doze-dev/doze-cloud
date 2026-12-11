// The reader's middle column: the chosen list's messages, newest first, in days; each with its subject, who it went to (or, for one
// recipient, who sent it), its time and its outcome. A message this browser has not seen has a dot. One that arrives slides 6 px
// down into the top and is tinted for 2 s (with reduced motion, the tint alone); a list scrolled down gets a chip instead.
import { ArrowUpIcon } from "lucide-react";
import { StatusDot } from "@doze/ui/components/app/status-dot";
import { Button } from "@doze/ui/components/ui/button";
import { Skeleton } from "@doze/ui/components/ui/skeleton";
import { cn } from "@doze/ui/lib/utils";
import { byDay, outcomeOf, recipients, type Sent, senderOf, timeWords } from "./model";
import { Marked } from "./pane";

type Props = {
  rows: readonly Sent[] | undefined;
  to: string | undefined;
  q: string | undefined;
  total: number;
  selected: string | undefined;
  pick: (id: string) => void;
  fresh: (m: Sent) => boolean;
  arrived: ReadonlySet<string>;
  above: number;
  top: () => void;
  scroller: React.RefObject<HTMLDivElement | null>;
  openLatest: () => void;
  /** The recipient picker, shown above the list below 1280 px. */
  picker: React.ReactNode;
};

export function MessageList({ rows, to, q, total, selected, pick, fresh, arrived, above, top, scroller, openLatest, picker }: Props) {
  const heading = q ? (
    <span className="flex min-w-0 items-baseline gap-2" data-testid="list-heading">
      <span className="text-[14px] font-semibold text-bright">{total} {total === 1 ? "result" : "results"}</span>
      <span className="truncate text-[13px] text-muted-foreground">for “{q}”</span>
    </span>
  ) : (
    <span className="flex min-w-0 items-baseline gap-2" data-testid="list-heading">
      <span className={cn("truncate text-[14px] font-semibold text-bright", to && "font-mono text-[13px]")}>{to ?? "Everyone"}</span>
      <span className="shrink-0 text-[13px] text-muted-foreground tabular-nums">{to ? total : `${total} ${total === 1 ? "message" : "messages"}`}</span>
    </span>
  );
  // Above the list below 1280 px, in its header from there: one of the two shows.
  const latest = (wide: boolean) => (
    <Button size="sm" variant={to ? "default" : "outline"} className={cn(!to && "bg-card")} disabled={!rows?.length} onClick={openLatest} data-testid={wide ? "open-latest" : "open-latest-narrow"}>
      Open latest
    </Button>
  );
  return (
    <div className="flex min-h-0 flex-col" data-testid="message-list">
      <div className="grid shrink-0 gap-3 border-b bg-muted/40 px-4 py-3 xl:hidden">
        {picker}
        {!q && <div>{latest(false)}</div>}
      </div>
      {/* Below 1280 px the picker names the list: this line shows only for a search's results. */}
      <div className={cn("h-[52px] shrink-0 items-center justify-between gap-3 border-b px-4", q ? "flex" : "hidden xl:flex")}>
        {heading}
        {!q && <span className="hidden xl:block">{latest(true)}</span>}
      </div>
      <div className="relative flex min-h-0 flex-1 flex-col">
      {above > 0 && (
        <button type="button" onClick={top} className="absolute top-9 left-1/2 z-10 flex -translate-x-1/2 items-center gap-1.5 rounded-full bg-primary px-3 py-1 text-[12.5px] font-semibold text-primary-foreground shadow-md" data-testid="new-chip">
          <ArrowUpIcon aria-hidden className="size-3.5" /> {above} new {above === 1 ? "message" : "messages"}
        </button>
      )}
      <div ref={scroller} className="min-h-0 flex-1 overflow-y-auto" data-testid="message-scroll">
        {!rows ? (
          <div className="grid gap-2 p-4">{[0, 1, 2].map((i) => <Skeleton key={i} className="h-14" />)}</div>
        ) : rows.length === 0 ? (
          <p className="p-5 text-[13.5px] text-muted-foreground" data-testid="list-none">{q ? "No message matches." : "No message is kept for this recipient."}</p>
        ) : (
          byDay(rows).map((g) => (
            <section key={g.day} aria-label={g.day}>
              <h3 className="sticky top-0 z-[1] border-b bg-muted px-4 py-1.5 text-[12.5px] font-medium text-muted-foreground">{g.day}</h3>
              <ul>
                {g.rows.map((m) => (
                  <Row key={m.id} m={m} to={to} q={q} active={m.id === selected} isNew={fresh(m)} arrived={arrived.has(m.id)} pick={pick} />
                ))}
              </ul>
            </section>
          ))
        )}
        {q && rows && <p className="border-b px-4 py-3 text-[12.5px] leading-5 text-muted-foreground" data-testid="search-note">Searches subjects, senders and recipients. The text of a message is not searched.</p>}
      </div>
      </div>
    </div>
  );
}

function Row({ m, to, q, active, isNew, arrived, pick }: { m: Sent; to: string | undefined; q: string | undefined; active: boolean; isNew: boolean; arrived: boolean; pick: (id: string) => void }) {
  const o = outcomeOf(m.outcome);
  const who = to ? senderOf(m) : `to ${recipients(m).join(", ")}`;
  return (
    <li className={cn(arrived && "ses-arrived")}>
      <button
        type="button"
        onClick={() => pick(m.id)}
        aria-current={active ? "true" : undefined}
        className={cn(
          "grid w-full grid-cols-[minmax(0,1fr)] gap-1 border-b border-l-[3px] border-l-transparent py-2.5 pr-4 pl-[13px] text-left outline-none transition-colors hover:bg-accent focus-visible:bg-accent",
          active && "border-l-primary bg-pick/60 hover:bg-pick/60",
        )}
        data-message={m.id}
        data-new={isNew ? "true" : undefined}
        data-testid="message-row"
      >
        <span className="flex items-baseline justify-between gap-3">
          <span className={cn("flex min-w-0 items-center gap-2 truncate text-[14px] text-bright", isNew && "font-semibold")}>
            {isNew && <span aria-label="new" className="size-1.5 shrink-0 rounded-full bg-primary" data-testid="new-dot" />}
            <span className="truncate">{m.subject ? <Marked text={m.subject} q={q} /> : <span className="text-muted-foreground">(no subject)</span>}</span>
          </span>
          <span className={cn("shrink-0 text-[12.5px] tabular-nums", isNew ? "font-medium text-link" : "text-muted-foreground")}>{timeWords(m.timestamp)}</span>
        </span>
        <span className="flex items-center justify-between gap-3">
          <span className="min-w-0 truncate font-mono text-[12.5px] text-muted-foreground"><Marked text={who} q={q} /></span>
          <StatusDot tone={o.tone} className="shrink-0 text-[12.5px]">{o.word}</StatusDot>
        </span>
      </button>
    </li>
  );
}
