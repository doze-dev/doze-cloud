// Sent mail as a reader: the recipients (Everyone, then each address), the messages of the one chosen newest first by day, and the
// message chosen. One search box over subjects, senders and recipients (never bodies). New mail shows within 3 seconds and arrives
// gently; "new" is this browser's own count (seen.ts). `j`/`k` move through the list, `/` goes to the search. The recipient, the
// search and the message are in the address (`?to=`, `?q=`, `?m=`), so a link opens the same view.
import { useNavigate, useSearch } from "@tanstack/react-router";
import { SearchIcon, Trash2Icon } from "lucide-react";
import { useEffect, useMemo, useRef, useState } from "react";
import { ErrorBlock } from "@doze/ui/components/app/alert";
import { Button } from "@doze/ui/components/ui/button";
import { Input } from "@doze/ui/components/ui/input";
import { Skeleton } from "@doze/ui/components/ui/skeleton";
import { useDebounced } from "../../../kit/debounce";
import { useKeyHint } from "../../../kit/key-hints";
import { HINT } from "../index-page";
import { useForgetSent, useRecipients, useSent, useSettings } from "./api";
import { EmptyMail } from "./empty";
import { MessageList } from "./list";
import type { Filter } from "./model";
import { Pane } from "./pane";
import { useArrivals, useSeen } from "./reader-state";
import { RecipientColumn, RecipientPicker } from "./recipients";
import { listKey } from "./seen";

type Search = { tab?: string; to?: string; q?: string; m?: string };

/** Whether a key press is the person typing (in a field), not a command to the page. */
const typing = (e: KeyboardEvent) => {
  const t = e.target as HTMLElement | null;
  return e.metaKey || e.ctrlKey || e.altKey || Boolean(t?.closest("input, textarea, select, [contenteditable=true], [role=combobox], [role=listbox], [role=dialog]"));
};

export function SentMail() {
  // The router reads a value that looks like a number or JSON as one (`?q=1042`): each is text here.
  const raw = useSearch({ strict: false }) as unknown as Record<string, unknown>;
  const text = (v: unknown) => (v === undefined || v === null || v === "" ? undefined : String(v));
  const search: Search = { tab: text(raw.tab), to: text(raw.to), q: text(raw.q), m: text(raw.m) };
  const navigate = useNavigate();
  const set = (next: Partial<Search>) => void navigate({ to: ".", search: (s: Search) => ({ ...s, ...next }) as never, replace: true });
  const [typed, setTyped] = useState(search.q ?? "");
  const debounced = useDebounced(typed, 250);
  const q = debounced.value.trim() || undefined;
  useEffect(() => {
    if ((search.q ?? "") !== (q ?? "")) set({ q });
    // eslint-disable-next-line react-hooks/exhaustive-deps -- the address follows the box, not the other way round
  }, [q]);
  const to = search.to || undefined;
  const filter: Filter = { to, q };
  const everyone = useSent({});
  const sent = useSent(filter);
  const people = useRecipients(filter);
  const settings = useSettings();
  const list = listKey(to);
  const seen = useSeen(list, everyone.data?.messages ?? []);
  const rows = sent.data?.messages;
  const arrivals = useArrivals(`${list}|${q ?? ""}`, rows);
  const selected = search.m;
  const pick = (id: string) => set({ m: id });

  // The message open is opened (it is not new any more); with none chosen, or one this list does not hold, the newest is.
  useEffect(() => {
    if (!rows) return;
    if (rows.length > 0 && (!selected || (!rows.some((r) => r.id === selected) && !sent.isPlaceholderData))) set({ m: rows[0]?.id });
    // eslint-disable-next-line react-hooks/exhaustive-deps -- once the list (not each refetch's identity) says so
  }, [rows, selected]);
  useEffect(() => {
    if (selected) seen.open(selected);
    // eslint-disable-next-line react-hooks/exhaustive-deps -- open once each message is chosen
  }, [selected]);

  const box = useRef<HTMLInputElement>(null);
  useKeyHint(["j", "k"], "move", Boolean(rows?.length));
  useEffect(() => {
    const keys = (e: KeyboardEvent) => {
      if (e.key === "/" && !typing(e)) {
        e.preventDefault();
        box.current?.focus();
        return;
      }
      if ((e.key !== "j" && e.key !== "k") || typing(e) || !rows?.length) return;
      e.preventDefault();
      const at = rows.findIndex((r) => r.id === selected);
      const next = rows[Math.min(rows.length - 1, Math.max(0, at + (e.key === "j" ? 1 : -1)))];
      if (next) {
        pick(next.id);
        document.querySelector(`[data-message="${CSS.escape(next.id)}"]`)?.scrollIntoView({ block: "nearest" });
      }
    };
    document.addEventListener("keydown", keys);
    return () => document.removeEventListener("keydown", keys);
  });

  if (everyone.isError && !everyone.data) return <ErrorBlock what="The sent mail could not be read" error={everyone.error} hint={HINT} onRetry={() => void everyone.refetch()} retrying={everyone.isFetching} />;
  if (!everyone.data) return <Skeleton className="h-96 rounded-[var(--radius-card)]" />;
  if (everyone.data.messages.length === 0 && !q) return <EmptyMail sandbox={settings.data?.sandbox} />;

  const recipients = people.data?.recipients ?? [];
  const total = people.data?.messages ?? 0;
  const pickTo = (address: string | undefined) => set({ to: address, m: undefined });
  const openLatest = () => void sent.refetch().then((r) => {
    const first = r.data?.messages[0];
    if (first) pick(first.id);
    arrivals.top();
  });
  // How many the list holds in all (the list itself shows the newest 200).
  const count = to ? (recipients.find((r) => r.address.toLowerCase() === to.toLowerCase())?.count ?? rows?.length ?? 0) : total;
  const shared = { rows: recipients, total, searching: Boolean(q), to, pick: pickTo, counts: seen.counts };
  return (
    <section aria-label="Sent mail" className="grid gap-4" data-testid="reader">
      <div className="flex flex-wrap items-center gap-3">
        <label className="relative w-full max-w-[25rem] xl:max-w-[24rem]">
          <span className="sr-only">Search all mail</span>
          <SearchIcon aria-hidden className="pointer-events-none absolute top-1/2 left-3 size-4 -translate-y-1/2 text-muted-foreground" />
          <Input
            ref={box}
            type="search"
            value={typed}
            onChange={(e) => setTyped(e.target.value)}
            onKeyDown={(e) => e.key === "Escape" && (setTyped(""), box.current?.blur())}
            placeholder="Search all mail: subject, sender or recipient"
            className="h-10 bg-card pr-10 pl-9 [&::-webkit-search-cancel-button]:hidden"
            data-testid="mail-search"
          />
          <kbd aria-hidden className="absolute top-1/2 right-2.5 -translate-y-1/2 rounded border bg-card px-1.5 py-px font-mono text-[11px] text-muted-foreground">/</kbd>
        </label>
        <div className="ml-auto flex items-center gap-4">
          <span className="hidden items-center gap-2 text-[13px] text-muted-foreground sm:flex" data-testid="live-note">
            <span aria-hidden className="size-2 rounded-full bg-good" /> New mail shows within 3 seconds
          </span>
          <Forget filter={filter} count={count} narrowed={Boolean(q || to)} />
        </div>
      </div>
      <div className="grid h-[max(36rem,calc(100dvh-14rem))] min-h-0 grid-cols-[minmax(17rem,20rem)_minmax(0,1fr)] overflow-hidden rounded-[var(--radius-card)] border bg-card xl:grid-cols-[14.5rem_minmax(18rem,21.5rem)_minmax(0,1fr)]">
        <div className="hidden min-h-0 xl:flex">
          <RecipientColumn {...shared} />
        </div>
        <MessageList
          rows={rows}
          to={to}
          q={q}
          total={count}
          selected={selected}
          pick={pick}
          fresh={(m) => seen.fresh(m, list)}
          arrived={arrivals.arrived}
          above={arrivals.above}
          top={arrivals.top}
          scroller={arrivals.scroller}
          openLatest={openLatest}
          picker={<RecipientPicker {...shared} />}
        />
        <div className="min-h-0 overflow-y-auto border-l">
          <Pane id={rows?.some((r) => r.id === selected) || sent.isPlaceholderData ? selected : rows?.[0]?.id} q={q} />
        </div>
      </div>
    </section>
  );
}

function Forget({ filter, count, narrowed }: { filter: Filter; count: number; narrowed: boolean }) {
  const forget = useForgetSent();
  const [sure, setSure] = useState(false);
  const label = useMemo(() => (narrowed ? `Delete these ${count}` : "Delete all"), [narrowed, count]);
  if (sure) {
    return (
      <span className="flex items-center gap-2">
        <span className="text-[13px] text-muted-foreground">{narrowed ? `Delete the ${count} shown?` : "Delete every kept message?"}</span>
        <Button variant="destructive" size="sm" disabled={forget.isPending} onClick={() => forget.mutate(filter, { onSettled: () => setSure(false) })} data-testid="forget-confirm">Delete</Button>
        <Button variant="outline" size="sm" className="bg-card" onClick={() => setSure(false)}>Cancel</Button>
      </span>
    );
  }
  return (
    <Button variant="outline" size="sm" className="bg-card" disabled={count === 0} onClick={() => setSure(true)} data-testid="forget">
      <Trash2Icon /> {label}
    </Button>
  );
}
