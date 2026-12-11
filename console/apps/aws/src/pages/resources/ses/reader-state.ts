// The reader's state that is not the server's: what this browser has seen (the "new" counts, seen.ts), and which rows of the list
// just arrived (the gentle arrival: a slide and a tint, or the tint alone with reduced motion; a list scrolled down keeps its place
// and gets a chip instead).
import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { type Sent, recipients } from "./model";
import { EVERYONE, isNew, lookedAt, looking, opening, readSeen, type Seen, writeSeen } from "./seen";

const store = () => (typeof window === "undefined" ? undefined : window.localStorage);

/** This browser's seen note for list `list` now open: whether a message is new, how many are new in each list, and `open`. */
export function useSeen(list: string, everyone: readonly Sent[]) {
  const [seen, setSeen] = useState<Seen>(() => readSeen(store(), Date.now()));
  const seenRef = useRef(seen);
  const save = useCallback((next: Seen) => {
    seenRef.current = next;
    writeSeen(store(), next);
    setSeen(next);
  }, []);
  // The open list's look began when it was opened: until it is left, what arrives is new in it. Leaving it (another list, another
  // page, the tab closed) is the look that counts next time.
  const [base, setBase] = useState(() => lookedAt(seen, list));
  useEffect(() => {
    setBase(lookedAt(seenRef.current, list));
    const leave = () => save(looking(seenRef.current, list, Date.now()));
    window.addEventListener("pagehide", leave);
    return () => {
      window.removeEventListener("pagehide", leave);
      leave();
    };
  }, [list, save]);
  const opened = useMemo(() => new Set(seen.opened), [seen.opened]);
  const baseOf = useCallback((l: string) => (l === list ? base : lookedAt(seen, l)), [list, base, seen]);
  const fresh = useCallback((m: Sent, l: string) => isNew(m, baseOf(l), opened), [baseOf, opened]);
  const counts = useMemo(() => {
    const out = new Map<string, number>();
    for (const m of everyone) {
      if (fresh(m, EVERYONE)) out.set(EVERYONE, (out.get(EVERYONE) ?? 0) + 1);
      for (const a of recipients(m)) {
        const k = a.toLowerCase();
        if (fresh(m, k)) out.set(k, (out.get(k) ?? 0) + 1);
      }
    }
    return out;
  }, [everyone, fresh]);
  const open = useCallback((id: string) => save(opening(seenRef.current, id)), [save]);
  return { fresh, counts, open };
}

/** How long an arrived row keeps its tint (ms). */
const TINT_MS = 2000;

/** The rows of `list` that arrived since it was first shown, while they keep their tint; and, when the list was scrolled down as
 * they came, how many wait above (the chip), the scroll held where it was. `key` is the list's identity: a new list arrives whole. */
export function useArrivals(key: string, rows: readonly Sent[] | undefined) {
  const scroller = useRef<HTMLDivElement>(null);
  const known = useRef<{ key: string; ids: Set<string> } | null>(null);
  const [arrived, setArrived] = useState<ReadonlySet<string>>(new Set());
  const [above, setAbove] = useState(0);
  const height = useRef(0);
  useLayoutEffect(() => {
    const el = scroller.current;
    if (!rows) return;
    const ids = new Set(rows.map((r) => r.id));
    const was = known.current;
    known.current = { key, ids };
    if (!was || was.key !== key) {
      setAbove(0);
      height.current = el?.scrollHeight ?? 0;
      return;
    }
    const added = rows.filter((r) => !was.ids.has(r.id)).map((r) => r.id);
    if (added.length > 0) {
      setArrived((a) => new Set([...a, ...added]));
      setTimeout(() => setArrived((a) => new Set([...a].filter((id) => !added.includes(id)))), TINT_MS);
      if (el && el.scrollTop > 4) {
        // Scrolled down: what is on screen stays put, and the chip says what came in above.
        el.scrollTop += el.scrollHeight - height.current;
        setAbove((n) => n + added.length);
      }
    }
    height.current = el?.scrollHeight ?? 0;
  }, [key, rows]);
  const top = () => {
    scroller.current?.scrollTo({ top: 0, behavior: "smooth" });
    setAbove(0);
  };
  // Scrolled back to the top by hand: nothing waits above any more.
  useEffect(() => {
    const el = scroller.current;
    if (!el) return;
    const at = () => {
      if (el.scrollTop <= 4) setAbove(0);
    };
    el.addEventListener("scroll", at, { passive: true });
    return () => el.removeEventListener("scroll", at);
  }, []);
  return { scroller, arrived, above, top };
}
