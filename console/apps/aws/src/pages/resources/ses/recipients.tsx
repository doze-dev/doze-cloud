// The reader's left column: Everyone, then one row per address the kept mail went to (To, Cc and Bcc), with how many messages, the
// newest one's time and this browser's new count. Below 1280 px it is a picker above the list.
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from "@doze/ui/components/ui/select";
import { cn } from "@doze/ui/lib/utils";
import { latestWords, type Recipient, simulated } from "./model";
import { EVERYONE } from "./seen";

/** `2 new`, in the theme's primary: this browser's count of messages newer than its last look and not opened. */
export function NewCount({ n, testId }: { n: number; testId?: string }) {
  if (n <= 0) return null;
  return (
    <span className="shrink-0 rounded-full bg-primary px-2 py-px text-[11.5px] font-semibold text-primary-foreground tabular-nums" data-testid={testId}>
      {n} new
    </span>
  );
}

type Props = { rows: readonly Recipient[]; total: number; searching: boolean; to: string | undefined; pick: (to: string | undefined) => void; counts: ReadonlyMap<string, number> };

export function RecipientColumn({ rows, total, searching, to, pick, counts }: Props) {
  const chosen = to?.toLowerCase();
  const row = (key: string, active: boolean, body: React.ReactNode, onClick: () => void, testId: string) => (
    <li key={key}>
      <button
        type="button"
        onClick={onClick}
        aria-current={active ? "true" : undefined}
        className={cn(
          "grid w-full grid-cols-[minmax(0,1fr)] gap-0.5 border-b border-l-[3px] border-l-transparent px-4 py-2.5 text-left outline-none transition-colors hover:bg-accent focus-visible:bg-accent",
          active && "border-l-primary bg-pick/60 hover:bg-pick/60",
        )}
        data-testid={testId}
      >
        {body}
      </button>
    </li>
  );
  return (
    <nav aria-label="Recipients" className="flex min-h-0 flex-col border-r" data-testid="recipients">
      <h2 className="flex h-[52px] shrink-0 items-center border-b px-4 text-[14px] font-semibold text-bright">{searching ? "Recipients in results" : "Recipients"}</h2>
      <ul className="min-h-0 flex-1 overflow-y-auto">
        {row(
          EVERYONE,
          !chosen,
          <span className="flex items-center justify-between gap-2">
            <span className="grid">
              <span className="text-[14px] font-medium text-bright">Everyone</span>
              <span className="text-[12.5px] text-muted-foreground">{total.toLocaleString("en-GB")} {total === 1 ? "message" : "messages"}</span>
            </span>
            <NewCount n={searching ? 0 : (counts.get(EVERYONE) ?? 0)} testId="new-everyone" />
          </span>,
          () => pick(undefined),
          "recipient-everyone",
        )}
        {rows.map((r) => {
          const key = r.address.toLowerCase();
          return row(
            key,
            chosen === key,
            <span className="flex items-center justify-between gap-2">
              <span className="grid min-w-0">
                <span className="truncate font-mono text-[13px] text-bright" title={r.address}>{r.address}</span>
                <span className="truncate text-[12.5px] text-muted-foreground">{simulated(r.address) ? "mailbox simulator, " : ""}latest {latestWords(r.latest)}</span>
              </span>
              <span className="grid shrink-0 justify-items-end gap-1">
                <span className="text-[12.5px] text-muted-foreground tabular-nums">{r.count}</span>
                <NewCount n={searching ? 0 : (counts.get(key) ?? 0)} testId={`new-${key}`} />
              </span>
            </span>,
            () => pick(r.address),
            `recipient-${key}`,
          );
        })}
      </ul>
    </nav>
  );
}

/** The same choice as a picker, above the list, where the window is narrower than 1280 px. */
export function RecipientPicker({ rows, total, to, pick, counts }: Props) {
  const value = to?.toLowerCase() ?? EVERYONE;
  return (
    <div className="grid gap-2" data-testid="recipient-picker">
      <p className="flex items-baseline gap-2 text-[13px]">
        <span className="font-semibold text-bright">Recipient</span>
        <span className="text-muted-foreground">Everyone is the first choice</span>
      </p>
      <Select value={value} onValueChange={(v) => pick(v === EVERYONE ? undefined : rows.find((r) => r.address.toLowerCase() === v)?.address)}>
        <SelectTrigger className="w-full bg-card font-mono text-[13px] [&>[data-slot=select-value]]:w-full" aria-label="Recipient" data-testid="recipient-select">
          <SelectValue />
        </SelectTrigger>
        <SelectContent>
          <SelectItem value={EVERYONE}>
            <span className="flex w-full items-center justify-between gap-3 font-sans"><span>Everyone</span><span className="flex items-center gap-2">{(counts.get(EVERYONE) ?? 0) > 0 && <NewCount n={counts.get(EVERYONE) ?? 0} />}<span className="text-muted-foreground tabular-nums">{total}</span></span></span>
          </SelectItem>
          {rows.map((r) => (
            <SelectItem key={r.address} value={r.address.toLowerCase()} className="font-mono text-[13px]">
              <span className="flex w-full items-center justify-between gap-3"><span className="truncate">{r.address}</span><span className="flex items-center gap-2">{(counts.get(r.address.toLowerCase()) ?? 0) > 0 && <NewCount n={counts.get(r.address.toLowerCase()) ?? 0} />}<span className="text-muted-foreground tabular-nums">{r.count}</span></span></span>
            </SelectItem>
          ))}
        </SelectContent>
      </Select>
    </div>
  );
}
